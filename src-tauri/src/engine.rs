//! Local, read-only source indexing. A file is published by a single SQLite transaction.
mod query;
use crate::parser;
use query::Query;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use walkdir::{DirEntry, WalkDir};

pub type Res<T> = Result<T, String>;
type Fallible<T> = Result<T, Box<dyn std::error::Error>>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Root {
    pub id: i64,
    pub path: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub roots: Vec<Root>,
    pub files: usize,
    pub rows: usize,
    pub issues: Vec<String>,
    pub skipped: usize,
    pub updated: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub items: Vec<Hit>,
    pub has_more: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub id: i64,
    pub file: String,
    pub path: String,
    pub sheet: String,
    pub block: String,
    pub row: u32,
    pub first_col: u32,
    pub headers: Vec<String>,
    pub values: Vec<String>,
    pub pinned: bool,
    pub stale: bool,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn open(db: &Path) -> Fallible<Connection> {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let ok=c.query_row(
        "SELECT 1 FROM app_meta WHERE singleton=1 AND app_name='ExcelQuickSearch' AND schema_version=4",
        [], |_|Ok(())
    ).is_ok();
    if version != 4 || !ok {
        return Err("索引库格式或版本不兼容，请重新选择".into());
    }
    c.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL;
        PRAGMA synchronous=NORMAL; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-64000;",
    )?;
    Ok(c)
}

pub fn init(db: &Path) -> Res<()> {
    if db.try_exists().map_err(err)? {
        open(db).map_err(err)?;
    } else {
        if let Some(parent) = db.parent() {
            fs::create_dir_all(parent).map_err(err)?;
        }
        fs::File::create_new(db).map_err(err)?;
        let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(err)?;
        c.execute_batch(include_str!("schema.sql")).map_err(err)?;
    }
    Ok(())
}

fn roots(c: &Connection) -> rusqlite::Result<Vec<Root>> {
    let mut list = c.prepare("SELECT id,root_path FROM workspaces WHERE enabled=1 ORDER BY id")?;
    let items = list.query_map([], |r| {
        Ok(Root {
            id: r.get(0)?,
            path: r.get(1)?,
        })
    })?;
    items.collect()
}

fn summary(c: &Connection) -> Fallible<Stats> {
    let files = c.query_row(
        "SELECT COUNT(*) FROM files WHERE state!='missing'",
        [],
        |r| r.get(0),
    )?;
    let rows = c.query_row("SELECT COUNT(*) FROM active_rows", [], |r| r.get(0))?;
    let mut q=c.prepare("SELECT root_path,error_msg FROM workspaces WHERE error_msg IS NOT NULL
         UNION ALL SELECT file_path,error_msg FROM files WHERE error_msg IS NOT NULL AND state!='missing'")?;
    let issues = q
        .query_map([], |r| {
            Ok(format!(
                "{} · {}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Stats {
        roots: roots(c)?,
        files,
        rows,
        issues,
        ..Stats::default()
    })
}

pub fn stats(db: &Path) -> Res<Stats> {
    summary(&open(db).map_err(err)?).map_err(err)
}

pub fn remove(db: &Path, id: i64) -> Res<Stats> {
    let mut c = open(db).map_err(err)?;
    let tx = c.transaction().map_err(err)?;
    tx.execute("DELETE FROM workspaces WHERE id=?1", [id])
        .map_err(err)?;
    tx.execute("UPDATE app_meta SET revision=revision+1", [])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    summary(&c).map_err(err)
}

fn key(s: &str) -> String {
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}

fn register(c: &Connection, root: &Path) -> Fallible<()> {
    let canonical = root.canonicalize()?;
    let raw = canonical.to_str().ok_or("目录名称无法表示")?;
    #[cfg(windows)]
    let normalized = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(raw).to_owned()
    };
    #[cfg(windows)]
    let raw = normalized.as_str();
    if !Path::new(raw).is_dir() {
        return Err("请选择本机存在的文件夹".into());
    }
    let k = key(raw);
    for other in roots(c)? {
        let existing = key(&other.path);
        if existing == k {
            return Ok(());
        }
        if Path::new(&k).starts_with(&existing) || Path::new(&existing).starts_with(&k) {
            return Err("已添加上级或下级目录，请先移除重叠的工作区".into());
        }
    }
    c.execute(
        "INSERT INTO workspaces(root_path,path_key) VALUES(?1,?2)",
        params![raw, k],
    )?;
    Ok(())
}

fn visible(e: &DirEntry) -> bool {
    if e.depth() == 0 {
        return true;
    }
    let name = e.file_name().to_string_lossy();
    if name.starts_with('.') || name.starts_with("~$") || e.file_type().is_symlink() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if let Ok(info) = e.metadata() {
            if info.file_attributes() & 6 != 0 {
                return false;
            }
        }
    }
    true
}

fn signature(path: &Path) -> Fallible<(i64, i64)> {
    let meta = fs::metadata(path)?;
    Ok((
        meta.modified()?.duration_since(UNIX_EPOCH)?.as_nanos() as i64,
        meta.len() as i64,
    ))
}

fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

fn ingest(c: &mut Connection, id: i64, path: &Path) -> Fallible<bool> {
    let (mtime, size) = signature(path)?;
    let same: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM files f JOIN file_versions v ON f.active_version_id=v.id
      WHERE f.id=?1 AND f.state='ok' AND v.mtime_ns=?2 AND v.size_bytes=?3)",
        params![id, mtime, size],
        |r| r.get(0),
    )?;
    if same {
        return Ok(false);
    }
    let blocks = std::panic::catch_unwind(|| parser::parse(path))
        .map_err(|_| "解析器无法处理此文件，已保留原索引")??;
    let tx = c.transaction()?;
    tx.execute("UPDATE files SET state='pending' WHERE id=?1", [id])?;
    tx.execute("INSERT INTO file_versions(file_id,state,mtime_ns,size_bytes,built_ms) VALUES(?1,'staging',?2,?3,?4)",
        params![id,mtime,size,now()])?;
    let v = tx.last_insert_rowid();
    for b in blocks {
        if b.headers.is_empty() || b.rows.is_empty() {
            continue;
        }
        let last = b.rows.iter().map(|(r, _)| *r).max().unwrap();
        let headers = serde_json::to_string(&b.headers)?;
        tx.execute(
            "INSERT INTO sheets(version_id,sheet_name,block_key,first_column_num,last_column_num,
            header_row_num,header_depth,last_row_num,headers_json,schema_hash)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                v,
                b.sheet,
                b.key,
                b.first_col,
                b.first_col + b.headers.len() as u32 - 1,
                b.header_row,
                b.depth,
                last,
                headers,
                hash(&headers)
            ],
        )?;
        let sheet = tx.last_insert_rowid();
        let mut insert = tx.prepare(
            "INSERT INTO rows(sheet_id,excel_row_num,values_json,row_digest,tokens)
            VALUES(?1,?2,?3,?4,?5)",
        )?;
        for (row, values) in b.rows {
            let data = serde_json::to_string(&values)?;
            insert.execute(params![
                sheet,
                row,
                data,
                hash(&data),
                query::tokens(&values)
            ])?;
        }
    }
    if signature(path)? != (mtime, size) {
        return Err("同步期间文件发生变动，请重试".into());
    }
    tx.execute("UPDATE file_versions SET state='ready' WHERE id=?1", [v])?;
    tx.execute("UPDATE files SET active_version_id=?1,state='ok',error_msg=NULL,missing_since_ms=NULL,last_attempt_ms=?2 WHERE id=?3",
        params![v,now(),id])?;
    tx.execute(
        "DELETE FROM file_versions WHERE file_id=?1 AND id!=?2",
        params![id, v],
    )?;
    tx.execute("UPDATE app_meta SET revision=revision+1", [])?;
    tx.commit()?;
    Ok(true)
}

fn scan(db: &Path, add: Option<&Path>, progress: impl Fn(usize, usize, &str)) -> Fallible<Stats> {
    let mut c = open(db)?;
    if let Some(path) = add {
        register(&c, path)?
    }
    let mut files = Vec::new();
    for w in roots(&c)? {
        let mut seen = HashSet::new();
        let mut failure = None;
        let root = Path::new(&w.path);
        if !root.is_dir() {
            failure = Some("目录离线或不可用，显示上次索引".to_string())
        } else {
            for entry in WalkDir::new(root)
                .follow_links(false)
                .into_iter()
                .filter_entry(visible)
            {
                let e = match entry {
                    Ok(e) => e,
                    Err(e) => {
                        failure = Some(e.to_string());
                        continue;
                    }
                };
                if !e.file_type().is_file() {
                    continue;
                }
                let p = e.path();
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !matches!(
                    ext.as_str(),
                    "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "csv"
                ) {
                    continue;
                }
                let Some(full) = p.to_str() else {
                    failure = Some("有文件路径无法表示".into());
                    continue;
                };
                let k = key(full);
                seen.insert(k);
                files.push((w.id, e.into_path()));
            }
        }
        let tx = c.transaction()?;
        if failure.is_none() {
            let mut q = tx.prepare(
                "SELECT id,path_key FROM files WHERE workspace_id=?1 AND state!='missing'",
            )?;
            let known = q
                .query_map([w.id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, k) in known {
                if !seen.contains(&k) {
                    tx.execute(
                        "UPDATE files SET state='missing',missing_since_ms=?1 WHERE id=?2",
                        params![now(), id],
                    )?;
                    tx.execute("UPDATE app_meta SET revision=revision+1", [])?;
                }
            }
        }
        tx.execute(
            "UPDATE workspaces SET state=?1,error_msg=?2,last_scan_ms=?3 WHERE id=?4",
            params![
                if failure.is_some() {
                    "offline"
                } else {
                    "online"
                },
                failure,
                now(),
                w.id
            ],
        )?;
        tx.commit()?;
    }
    files.sort();
    let (mut updated, mut skipped) = (0, 0);
    for (idx, (wid, path)) in files.iter().enumerate() {
        let name = path.file_name().unwrap().to_string_lossy();
        progress(idx, files.len(), &name);
        let display = path.to_string_lossy();
        let k = key(&display);
        let id: i64 = match c
            .query_row("SELECT id FROM files WHERE path_key=?1", [&k], |r| r.get(0))
            .optional()?
        {
            Some(id) => id,
            None => {
                c.execute("INSERT INTO files(workspace_id,file_path,path_key,file_name) VALUES(?1,?2,?3,?4)",params![wid,display,k,name])?;
                c.last_insert_rowid()
            }
        };
        match ingest(&mut c, id, path) {
            Ok(true) => updated += 1,
            Ok(false) => skipped += 1,
            Err(e) => {
                let message = e.to_string();
                let protected = message.starts_with("加密或需要打开密码");
                let tx = c.transaction()?;
                tx.execute("UPDATE files SET state=?1,error_msg=?2,last_attempt_ms=?3,
                   active_version_id=CASE WHEN ?1='protected' THEN NULL ELSE active_version_id END WHERE id=?4",
                   params![if protected{"protected"}else{"error"},message,now(),id])?;
                tx.execute("UPDATE app_meta SET revision=revision+1", [])?;
                tx.commit()?;
            }
        }
    }
    progress(files.len(), files.len(), "");
    Ok(Stats {
        updated,
        skipped,
        ..summary(&c)?
    })
}

pub fn sync(db: &Path, add: Option<&Path>, progress: impl Fn(usize, usize, &str)) -> Res<Stats> {
    scan(db, add, progress).map_err(err)
}

fn hit(r: &rusqlite::Row<'_>) -> Fallible<Hit> {
    let path: String = r.get(1)?;
    let file = Path::new(&path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    Ok(Hit {
        id: r.get(0)?,
        file,
        path,
        sheet: r.get(2)?,
        block: r.get(3)?,
        row: r.get(4)?,
        first_col: r.get(5)?,
        headers: serde_json::from_str(&r.get::<_, String>(6)?)?,
        values: serde_json::from_str(&r.get::<_, String>(7)?)?,
        pinned: r.get(8)?,
        stale: r.get(9)?,
    })
}

const RECORD_MATCH:&str="p.kind='pin' AND p.path_key=a.path_key AND p.sheet_name=a.sheet_name AND
 p.block_key=a.block_key AND p.excel_row_num=a.excel_row_num AND p.row_digest=a.row_digest AND p.schema_hash=a.schema_hash";

fn find(db: &Path, text: &str, offset: usize, limit: usize) -> Fallible<Page> {
    let filter = Query::parse(text)?;
    let limit = limit.clamp(1, 1000);
    let c = open(db)?;
    let grams = filter.fts();
    let sql = format!(
        "SELECT a.row_id,a.file_path,a.sheet_name,a.block_key,a.excel_row_num,a.first_column_num,
        a.headers_json,a.values_json,EXISTS(SELECT 1 FROM snapshots p WHERE {RECORD_MATCH}),
        (a.file_state!='ok' OR a.workspace_state!='online') FROM active_rows a {}",
        if grams.is_some() {
            "JOIN rows_fts ON rows_fts.rowid=a.row_id WHERE rows_fts MATCH ?1 ORDER BY rows_fts.rowid"
        } else {
            "ORDER BY a.row_id"
        }
    );
    let mut q = c.prepare(&sql)?;
    let mut rows = q.query(rusqlite::params_from_iter(grams.as_ref()))?;
    let mut items = vec![];
    let mut skip = offset;
    while let Some(r) = rows.next()? {
        let row = hit(r)?;
        if !filter.accepts(&row) {
            continue;
        }
        if skip > 0 {
            skip -= 1;
            continue;
        }
        if items.len() == limit {
            return Ok(Page {
                items,
                has_more: true,
            });
        }
        items.push(row);
    }
    Ok(Page {
        items,
        has_more: false,
    })
}

pub fn search(db: &Path, query: &str, offset: usize, limit: usize) -> Res<Page> {
    find(db, query, offset, limit).map_err(err)
}

pub fn pins(db: &Path) -> Res<Vec<Hit>> {
    let c = open(db).map_err(err)?;
    let mut q = c
        .prepare(&format!(
            "SELECT p.id,p.file_path,p.sheet_name,p.block_key,p.excel_row_num,p.first_column_num,
       p.headers_json,p.values_json,1, NOT EXISTS(SELECT 1 FROM active_rows a WHERE {RECORD_MATCH}
       AND a.file_state='ok' AND a.workspace_state='online')
       FROM snapshots p WHERE p.kind='pin' ORDER BY p.id DESC"
        ))
        .map_err(err)?;
    let mut rows = q.query([]).map_err(err)?;
    let mut result = vec![];
    while let Some(r) = rows.next().map_err(err)? {
        result.push(hit(r).map_err(err)?)
    }
    Ok(result)
}

pub fn pin(db: &Path, row_id: i64) -> Res<()> {
    let c = open(db).map_err(err)?;
    let n=c.execute("INSERT INTO snapshots(kind,group_name,dedup_key,path_key,file_path,sheet_name,block_key,excel_row_num,
        first_column_num,row_digest,schema_hash,headers_json,values_json,cell_meta_json,captured_ms,updated_ms)
        SELECT 'pin','默认对照',excel_row_num||':'||row_digest||':'||schema_hash,path_key,file_path,sheet_name,block_key,
        excel_row_num,first_column_num,row_digest,schema_hash,headers_json,values_json,cell_meta_json,?2,?2
        FROM active_rows WHERE row_id=?1 ON CONFLICT DO NOTHING",
        params![row_id,now()]).map_err(err)?;
    if n == 0
        && !c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM active_rows WHERE row_id=?1)",
                [row_id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(err)?
    {
        return Err("原行已更新，请重新查询".into());
    }
    Ok(())
}

pub fn unpin(db: &Path, pin_id: i64) -> Res<()> {
    open(db)
        .map_err(err)?
        .execute("DELETE FROM snapshots WHERE kind='pin' AND id=?1", [pin_id])
        .map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn noop(_: usize, _: usize, _: &str) {}
    fn sample(s: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../samples")
            .join(s)
    }
    #[test]
    fn search_and_snapshot_lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("local.db");
        let root = tmp.path().join("source");
        fs::create_dir(&root).unwrap();
        let csv = root.join("成绩.csv");
        fs::write(&csv,"姓名,公司名称,合同编号,地址,备注\n李云,岚州,AC80122,华东 大区,停用\n王涛,云岚,AC8012,华东 大区,启用\n张力,城西,BC8091,华北,启用\n").unwrap();
        init(&db).unwrap();
        assert_eq!(sync(&db, Some(&root), noop).unwrap().rows, 3);
        init(&db).unwrap();
        assert_eq!(sync(&db, None, noop).unwrap().skipped, 1);
        for (term, n) in [
            ("云岚", 1),
            ("云 岚", 2),
            ("云 -停用", 1),
            ("客户:云岚", 1),
            ("合同号:=ac8012", 1),
            ("file:成绩 \"华东 大区\"", 2),
            ("李|张", 2),
            ("12|张", 3),
            ("１２", 2),
            ("C80", 3),
            ("(华东 OR 华北) AND NOT 停用", 2),
            ("张力|停用 启用", 1),
            ("-华东", 1),
            ("华东|未知", 2),
        ] {
            assert_eq!(search(&db, term, 0, 200).unwrap().items.len(), n, "{term}")
        }
        assert!(search(&db, "a |", 0, 200).is_err());
        let first = search(&db, "", 0, 2).unwrap();
        assert!(first.has_more);
        let id = first.items[0].id;
        pin(&db, id).unwrap();
        pin(&db, id).unwrap();
        assert_eq!(pins(&db).unwrap().len(), 1);
        assert!(search(&db, "", 0, 2).unwrap().items[0].pinned);
        assert_eq!(search(&db, "", 2, 2).unwrap().items.len(), 1);
        fs::write(&csv, "姓名,公司名称\n王城,青禾\n").unwrap();
        assert_eq!(sync(&db, None, noop).unwrap().rows, 1);
        assert!(search(&db, "云岚", 0, 2).unwrap().items.is_empty());
        assert!(pin(&db, id).is_err());
        assert!(pins(&db).unwrap()[0].stale);
        fs::remove_file(csv).unwrap();
        assert_eq!(sync(&db, None, noop).unwrap().rows, 0);
        let s = pins(&db).unwrap();
        assert_eq!(s[0].values[0], "李云");
        unpin(&db, s[0].id).unwrap();
        assert!(pins(&db).unwrap().is_empty());
    }

    #[test]
    fn bundled_double_table() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("local.db");
        init(&db).unwrap();
        let stats = sync(&db, Some(&sample("04_同页双表")), noop).unwrap();
        assert_eq!(stats.rows, 7, "{:?}", stats.issues);
        assert_eq!(search(&db, "DD-301", 0, 20).unwrap().items.len(), 2);
        assert!(search(&db, "DD-301 唐棠", 0, 20).unwrap().items.is_empty());
        let row = search(&db, "唐棠", 0, 20).unwrap().items[0].clone();
        assert_eq!((row.first_col, row.row), (10, 4));
        pin(&db, row.id).unwrap();
        assert_eq!(remove(&db, stats.roots[0].id).unwrap().rows, 0);
        assert!(pins(&db).unwrap()[0].stale);
    }

    #[test]
    fn baseline_files_and_paging() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("local.db");
        init(&db).unwrap();
        let s = sync(&db, Some(&sample("01_索引源")), noop).unwrap();
        assert_eq!(s.files, 6, "{:?}", s.issues);
        assert_eq!(s.rows, 269, "{:?}", s.issues);
        assert_eq!(sync(&db, None, noop).unwrap().skipped, 6);
        for (q, n) in [
            ("客户:云岚", 5),
            ("服务器 -停用", 1),
            ("辰风雪凇", 0),
            ("辰风 雪凇", 1),
            ("Z9QEND", 1),
            ("蓝桥仓", 2),
            ("批次青禾 地区:=华东", 49),
        ] {
            assert_eq!(search(&db, q, 0, 200).unwrap().items.len(), n, "{q}");
        }
        let first = search(&db, "批次青禾", 0, 200).unwrap();
        let second = search(&db, "批次青禾", 200, 200).unwrap();
        assert!(first.has_more && !second.has_more);
        assert_eq!((first.items.len(), second.items.len()), (200, 45));
        let ids: HashSet<i64> = first
            .items
            .iter()
            .chain(&second.items)
            .map(|r| r.id)
            .collect();
        assert_eq!(ids.len(), 245);
    }

    #[test]
    fn offline_read_error_and_protection_are_distinct() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("local.db");
        let root = tmp.path().join("source");
        let away = tmp.path().join("offline");
        fs::create_dir(&root).unwrap();
        let src = root.join("sample.xlsx");
        let sample = sample("04_同页双表/同页双表.xlsx");
        fs::copy(&sample, &src).unwrap();
        fs::write(root.join("~$temp.xlsx"), "temp").unwrap();
        fs::write(root.join(".hidden.csv"), "note").unwrap();
        init(&db).unwrap();
        let s = sync(&db, Some(&root), noop).unwrap();
        assert_eq!((s.files, s.rows), (1, 7));
        let id = search(&db, "DD-301", 0, 1).unwrap().items[0].id;
        pin(&db, id).unwrap();
        fs::rename(&root, &away).unwrap();
        let offline = sync(&db, None, noop).unwrap();
        assert_eq!((offline.rows, offline.issues.len()), (7, 1));
        assert!(search(&db, "DD-301", 0, 1).unwrap().items[0].stale);
        fs::rename(&away, &root).unwrap();
        fs::write(&src, b"not a workbook").unwrap();
        let broken = sync(&db, None, noop).unwrap();
        assert_eq!((broken.rows, broken.issues.len()), (7, 1));
        assert!(pins(&db).unwrap()[0].stale);
        // Simulate the encrypted OOXML envelope by its header only.
        fs::write(&src, [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]).unwrap();
        let protected = sync(&db, None, noop).unwrap();
        assert_eq!((protected.rows, protected.issues.len()), (0, 1));
        assert_eq!(
            open(&db)
                .unwrap()
                .query_row("SELECT COUNT(*) FROM rows_fts", [], |r| r
                    .get::<_, usize>(0))
                .unwrap(),
            0
        );
        assert!(pins(&db).unwrap()[0].stale);
        fs::copy(&sample, &src).unwrap();
        assert_eq!(sync(&db, None, noop).unwrap().rows, 7);
        assert!(!pins(&db).unwrap()[0].stale);
    }
}
