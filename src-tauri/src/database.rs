//! SQLCipher passphrases live only in the active session. Drop every cached
//! connection before switching libraries. Never copy a live SQLite file.
use rusqlite::{ffi, Connection, OpenFlags};
use std::{
    collections::HashMap,
    fs,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};
use zeroize::Zeroizing;
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
struct Pool {
    key: Zeroizing<String>,
    idle: Mutex<Vec<Connection>>,
}
static SESSIONS: LazyLock<Mutex<HashMap<PathBuf, Arc<Pool>>>> = LazyLock::new(Default::default);
pub fn unlock(path: &Path, password: String) {
    SESSIONS.lock().unwrap().insert(
        path.into(),
        Arc::new(Pool {
            key: Zeroizing::new(password),
            idle: Mutex::default(),
        }),
    );
}
pub fn lock(path: &Path) {
    SESSIONS.lock().unwrap().remove(path);
}
pub fn encrypted(path: &Path) -> bool {
    SESSIONS
        .lock()
        .unwrap()
        .get(path)
        .is_some_and(|p| !p.key.is_empty())
}
fn password(path: &Path) -> Zeroizing<String> {
    SESSIONS
        .lock()
        .unwrap()
        .get(path)
        .map(|p| p.key.clone())
        .unwrap_or_default()
}
pub struct Pooled {
    con: Option<Connection>,
    pool: Weak<Pool>,
}
impl Deref for Pooled {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.con.as_ref().unwrap()
    }
}
impl DerefMut for Pooled {
    fn deref_mut(&mut self) -> &mut Connection {
        self.con.as_mut().unwrap()
    }
}
impl Drop for Pooled {
    fn drop(&mut self) {
        if std::thread::panicking() || !self.is_autocommit() {
            return;
        }
        if let Some(p) = self.pool.upgrade() {
            let mut idle = p.idle.lock().unwrap();
            if idle.len() < 4 {
                idle.push(self.con.take().unwrap());
            }
        }
    }
}
fn raw(path: &Path, key: &str) -> Result<Connection> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(err)?;
    if !key.is_empty() {
        // SQLCipher copies the input before returning. There is no password in SQL text.
        let rc = unsafe {
            ffi::sqlite3_key(
                c.handle(),
                key.as_ptr().cast(),
                key.len().try_into().map_err(err)?,
            )
        };
        if rc != ffi::SQLITE_OK {
            return Err("SQLCipher 初始化失败".into());
        }
    }
    c.execute_batch("PRAGMA temp_store=MEMORY; PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON;")
        .map_err(err)?;
    Ok(c)
}
pub fn connect(path: &Path) -> Result<Pooled> {
    let pool = SESSIONS.lock().unwrap().get(path).cloned();
    let c = if let Some(p) = &pool {
        let cached = p.idle.lock().unwrap().pop();
        match cached {
            Some(c) => c,
            None => raw(path, &p.key)?,
        }
    } else {
        raw(path, "")?
    };
    Ok(Pooled {
        con: Some(c),
        pool: pool.as_ref().map(Arc::downgrade).unwrap_or_default(),
    })
}
pub fn size(path: &Path) -> u64 {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    fs::metadata(path).map(|x| x.len()).unwrap_or(0)
        + fs::metadata(wal).map(|x| x.len()).unwrap_or(0)
}
fn room(dir: &Path, bytes: u64) -> Result<()> {
    if fs2::available_space(dir).map_err(err)? < bytes.saturating_add(bytes / 2) {
        return Err("剩余空间不足，请预留资料库体积的 1.5 倍".into());
    }
    Ok(())
}
pub fn compact(path: &Path) -> Result<u64> {
    let before = size(path);
    room(path.parent().ok_or("请检查目录")?, before)?;
    let c = connect(path)?;
    c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(err)?;
    Ok(before.saturating_sub(size(path)))
}
fn validate(c: &Connection) -> Result<(String, i64, i64, i64, i64)> {
    let version: i64 = c
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| "密码错误或文件损坏")?;
    if version != 4 {
        return Err("此资料库版本不兼容，请保留原件".into());
    }
    c.query_row("SELECT db_id,revision,(SELECT count(*) FROM rows),(SELECT count(*) FROM snapshots),(SELECT count(*) FROM preferences)
    FROM app_meta WHERE singleton=1 AND app_name='ExcelQuickSearch' AND schema_version=4",[],
    |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).map_err(|_|"资料库结构无效".into())
}
pub fn duplicate(source: &Path, target: &Path, new_password: Option<&str>) -> Result<()> {
    copy_verified(source, &password(source), target, new_password)
}
pub fn restore(source: &Path, target: &Path, key: &str) -> Result<()> {
    copy_verified(source, key, target, None)
}
fn copy_verified(source: &Path, key: &str, target: &Path, change: Option<&str>) -> Result<()> {
    let dir = target.parent().ok_or("目标目录不可用")?;
    fs::create_dir_all(dir).map_err(err)?;
    if target.try_exists().map_err(err)? {
        return Err("请选择新的文件名，原文件不会被覆盖".into());
    }
    room(dir, size(source))?;
    let tmp = tempfile::Builder::new()
        .prefix(".eqs-backup-")
        .tempfile_in(dir)
        .map_err(err)?
        .into_temp_path();
    let new = change.unwrap_or(key);
    let before = {
        let c = raw(source, key)?;
        let id = validate(&c)?;
        c.execute(
            "ATTACH DATABASE ?1 AS output KEY ?2",
            rusqlite::params![tmp.to_str().ok_or("路径无效")?, new],
        )
        .map_err(err)?;
        c.execute_batch("PRAGMA output.journal_mode=DELETE; BEGIN; SELECT sqlcipher_export('output'); PRAGMA output.user_version=4; COMMIT; DETACH DATABASE output;").map_err(err)?;
        id
    };
    {
        let dest = raw(&tmp, new)?;
        let check: String = dest
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(err)?;
        if check != "ok"
            || validate(&dest)? != before
            || dest
                .prepare("PRAGMA foreign_key_check")
                .map_err(err)?
                .exists([])
                .map_err(err)?
        {
            return Err("副本完整性校验失败，请检查原库".into());
        }
        dest.execute_batch("INSERT INTO rows_fts(rows_fts,rank) VALUES('integrity-check',1);")
            .map_err(err)?;
    }
    fs::OpenOptions::new()
        .write(true)
        .open(&tmp)
        .map_err(err)?
        .sync_all()
        .map_err(err)?;
    tmp.persist_noclobber(target).map_err(err)
}
pub fn follow_key(from: &Path, to: &Path) {
    unlock(to, password(from).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_backup_restore_and_change() {
        let t = tempfile::tempdir().unwrap();
        let source = t.path().join("资料库.db");
        let key = "测试'本地 🔑";
        fs::File::create_new(&source).unwrap();
        unlock(&source, key.into());
        let c = connect(&source).unwrap();
        c.execute_batch(include_str!("schema.sql")).unwrap();
        c.execute_batch("INSERT INTO preferences VALUES('favorite','one','\"客户合同样本\"',1);
        INSERT INTO workspaces(root_path,path_key) VALUES('a','a');
        INSERT INTO files(workspace_id,file_path,path_key,file_name) VALUES(1,'a/b','a/b','b');
        INSERT INTO file_versions(file_id,state,mtime_ns,size_bytes,built_ms) VALUES(1,'staging',0,9,1);
        INSERT INTO sheets(version_id,sheet_name,block_key,first_column_num,last_column_num,header_row_num,last_row_num,headers_json,schema_hash) VALUES(1,'清单','tab',1,1,1,2,'[\"合同\"]','s');
        INSERT INTO rows(sheet_id,excel_row_num,values_json,row_digest,tokens) VALUES(1,2,'[\"样本\"]','a','样本');
        UPDATE file_versions SET state='ready'; UPDATE files SET active_version_id=1;").unwrap();
        assert!(validate(&raw(&source, "").unwrap()).is_err());
        let backup = t.path().join("备份.db");
        duplicate(&source, &backup, None).unwrap();
        assert!(duplicate(&source, &backup, None).is_err());
        let restored = t.path().join("恢复.db");
        assert!(restore(&backup, &restored, "bad").is_err());
        assert!(!restored.exists());
        restore(&backup, &restored, key).unwrap();
        let normal = t.path().join("普通.db");
        duplicate(&source, &normal, Some("")).unwrap();
        let changed = t.path().join("改密.db");
        duplicate(&normal, &changed, Some("新口令")).unwrap();
        for (f, k) in [(&restored, key), (&normal, ""), (&changed, "新口令")] {
            let read = raw(f, k).unwrap();
            assert_eq!(validate(&read).unwrap(), validate(&c).unwrap());
            assert_eq!(
                read.query_row(
                    "SELECT count(*) FROM rows_fts WHERE rows_fts MATCH '样本'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
        }
        assert!(room(t.path(), u64::MAX).is_err());
        drop(c);
        lock(&source);
        assert!(validate(&connect(&source).unwrap()).is_err());
    }
}
