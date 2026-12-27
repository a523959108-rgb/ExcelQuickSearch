//! Local, read-only source indexing. A file is published by a single SQLite transaction.
mod align_progress;
mod batch;
pub(crate) mod coverage;
mod manage;
mod query;
pub(crate) mod redis_cache;
mod result;
mod snapshot;
mod split_source;
pub mod versions;
use crate::parser;
pub use align_progress::control as alignment_control;
pub use manage::{exclude, load_rules, save_rules};
use query::Query;
pub(crate) use result::accelerated::invalidate_alignment;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
pub use split_source::index_split_source;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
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
    #[serde(default)]
    pub split_source: bool,
    #[serde(default)]
    pub last_scan_ms: i64,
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

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(default, rename_all = "camelCase")]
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
    pub pin_id: Option<i64>,
    pub stale: bool,
    pub group: String,
    pub schema: String,
    pub file_id: i64,
    pub workspace_id: i64,
    pub types: Vec<String>,
    pub meta: Value,
    pub matched_keywords: Vec<String>,
    pub reasons: Vec<String>,
    pub matched_columns: Vec<String>,
    pub input_row: Option<usize>,
    pub note: String,
    pub group_name: String,
    pub projection: Vec<String>,
    pub state: String,
    pub key_columns: Vec<String>,
    pub captured_ms: i64,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn open(db: &Path) -> Fallible<crate::database::Pooled> {
    let c = crate::database::connect(db)?;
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
        let c = open(db).map_err(err)?;
        split_source::recover(&c).map_err(err)?;
    } else {
        if let Some(parent) = db.parent() {
            fs::create_dir_all(parent).map_err(err)?;
        }
        fs::File::create_new(db).map_err(err)?;
        let c = crate::database::connect(db).map_err(err)?;
        c.execute_batch(include_str!("schema.sql")).map_err(err)?;
    }
    Ok(())
}

fn roots(c: &Connection) -> rusqlite::Result<Vec<Root>> {
    let mut list = c.prepare(
        "SELECT id,root_path,path_key GLOB 'eqs:split:*',ifnull(last_scan_ms,0)
         FROM workspaces WHERE enabled=1 ORDER BY id",
    )?;
    let items = list.query_map([], |r| {
        Ok(Root {
            id: r.get(0)?,
            path: r.get(1)?,
            split_source: r.get(2)?,
            last_scan_ms: r.get(3)?,
        })
    })?;
    items.collect()
}

fn summary(c: &Connection) -> Fallible<Stats> {
    let files = c.query_row(
        "SELECT COUNT(*) FROM files f JOIN workspaces w ON w.id=f.workspace_id WHERE f.state!='missing' AND w.enabled=1",
        [],
        |r| r.get(0),
    )?;
    let rows = c.query_row("SELECT COALESCE(sum(CASE WHEN w.path_key GLOB 'eqs:split:*'
        THEN s.last_row_num ELSE (SELECT count(*) FROM rows r WHERE r.sheet_id=s.id) END),0)
        FROM workspaces w JOIN files f ON w.id=f.workspace_id JOIN sheets s ON s.version_id=f.active_version_id
        WHERE w.enabled=1 AND f.state NOT IN('missing','protected')", [], |r| r.get(0))?;
    let mut q = c.prepare(
        "SELECT root_path,error_msg FROM workspaces WHERE error_msg IS NOT NULL
         UNION ALL SELECT file_path,error_msg FROM files WHERE error_msg IS NOT NULL
         AND (state!='missing' OR last_attempt_ms>=missing_since_ms)",
    )?;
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
    summary(&*open(db).map_err(err)?).map_err(err)
}

pub fn remove(db: &Path, id: i64) -> Res<Stats> {
    let mut c = open(db).map_err(err)?;
    let tx = c.transaction().map_err(err)?;
    tx.execute("DELETE FROM sheet_rules WHERE path_key IN (SELECT path_key FROM files WHERE workspace_id=?1)",[id]).map_err(err)?;
    let retired = split_source::detach(&tx, id).map_err(err)?;
    if retired.is_empty() {
        tx.execute("DELETE FROM workspaces WHERE id=?1", [id])
            .map_err(err)?;
    }
    tx.execute("UPDATE app_meta SET revision=revision+1", [])
        .map_err(err)?;
    tx.commit().map_err(err)?;
    invalidate_alignment(db);
    redis_cache::invalidate(db);
    for version in retired {
        // Already detached. An interrupted drain will be retried at startup.
        let _ = split_source::discard(&c, version);
    }
    summary(&c).map_err(err)
}

fn key(s: &str) -> String {
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}

fn canonical_path(root: &Path) -> Fallible<String> {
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
    Ok(raw.to_owned())
}
fn register(c: &Connection, root: &Path) -> Fallible<()> {
    let raw = canonical_path(root)?;
    let raw = raw.as_str();
    if !Path::new(raw).is_dir() {
        return Err("请选择本机存在的文件夹".into());
    }
    let k = key(raw);
    let mut q =
        c.prepare("SELECT root_path FROM workspaces WHERE path_key NOT GLOB 'eqs:split:*'")?;
    for path in q.query_map([], |r| r.get::<_, String>(0))? {
        let existing = key(&path?);
        if existing == k {
            if c.execute(
                "UPDATE workspaces SET enabled=1 WHERE path_key=?1 AND enabled=0",
                [&k],
            )? > 0
            {
                bump(c)?;
            }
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
    bump(c)?;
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

// Only invalidate that screen's search, including late requests for its groups.
// A bounded set avoids retaining historical UI state. Exports and sync use separate tickets.
static STOPPED: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
pub fn cancel_screen(args: &Value) {
    if let Some(id) = args["screenId"].as_u64().filter(|id| *id != 0) {
        STOPPED[id as usize % STOPPED.len()].store(id, Ordering::Release);
    }
}
static CANCEL: AtomicU64 = AtomicU64::new(0);
pub fn cancel_all() {
    CANCEL.fetch_add(1, Ordering::SeqCst);
}
fn ticket() -> u64 {
    CANCEL.load(Ordering::SeqCst)
}
fn check(t: u64) -> Fallible<()> {
    if align_progress::cancelled() {
        return Err("比对已停止".into());
    }
    if ticket() != t {
        Err("任务已取消".into())
    } else {
        Ok(())
    }
}
fn bump(c: &Connection) -> rusqlite::Result<usize> {
    c.execute(
        "UPDATE app_meta SET revision=revision+1 WHERE singleton=1",
        [],
    )
}
fn revision(c: &Connection, args: &Value) -> Fallible<(String, i64)> {
    let (db_id, rev): (String, i64) = c.query_row(
        "SELECT db_id,revision FROM app_meta WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if args["dbId"].as_str().is_some_and(|v| v != db_id)
        || args["revision"].as_i64().is_some_and(|v| v != rev)
    {
        return Err("资料库或索引已更新，请刷新后重新选择".into());
    }
    Ok((db_id, rev))
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn strings(v: &Value) -> Vec<String> {
    list(v)
        .iter()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn yes(v: &Value) -> bool {
    v.as_bool() == Some(true)
}
fn number(v: &Value) -> Fallible<i64> {
    v.as_i64().ok_or_else(|| "参数缺少编号".into())
}

fn ingest(
    c: &mut Connection,
    id: i64,
    path: &Path,
    force: bool,
    rules: Option<&Value>,
    task: u64,
) -> Fallible<bool> {
    let (mtime, size) = signature(path)?;
    let (old,k,same):(Option<i64>,String,bool)=c.query_row(
        "SELECT active_version_id,path_key,COALESCE(f.state='ok' AND v.mtime_ns=?2 AND v.size_bytes=?3 AND v.rules_revision>=2,0)
         FROM files f LEFT JOIN file_versions v ON f.active_version_id=v.id WHERE f.id=?1",
        params![id,mtime,size],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if same && !force && rules.is_none() {
        return Ok(false);
    }
    crate::diagnostics::measure(
        "import",
        &[("file", id as u64), ("bytes", size as u64)],
        || {
            if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("et"))
            {
                return Err("请先通过 WPS 将 .et 文件转换为独立的 XLSX 副本".into());
            }
            let saved = load_rules(c, &k)?;
            let config = rules.unwrap_or(&saved);
            check(task)?;
            let tx = c.transaction()?;
            tx.execute(
                "DELETE FROM file_versions WHERE file_id=?1 AND state='staging'",
                [id],
            )?;
            // A deleted file may retain its old version for history. Keep it
            // out of active_rows until a replacement is published successfully.
            tx.execute(
                "UPDATE files SET state='pending' WHERE id=?1 AND state!='missing'",
                [id],
            )?;
            tx.execute("INSERT INTO file_versions(file_id,state,mtime_ns,size_bytes,rules_revision,built_ms) VALUES(?1,'staging',?2,?3,?5,?4)",params![id,mtime,size,now(),query::INDEX_RULES])?;
            let v = tx.last_insert_rowid();
            bump(&tx)?;
            tx.commit()?;
            let mut written = 0usize;
            let mut last_log = 0usize;
            let mut sheet = 0;
            let mut key_indices = Vec::new();
            let mut receive = |mut b: parser::Block, initial: bool| -> Fallible<()> {
                check(task)?;
                if b.headers.is_empty() {
                    return Ok(());
                }
                if initial {
                    let headers = serde_json::to_string(&b.headers)?;
                    let last = b.last_row.max(b.header_row + b.depth.saturating_sub(1));
                    let keys = serde_json::to_string(&b.key_columns)?;
                    key_indices = manage::key_indices(&b.headers, &b.key_columns)?;
                    c.execute("INSERT INTO sheets(version_id,sheet_name,block_key,first_column_num,last_column_num,
             header_row_num,header_depth,last_row_num,headers_json,schema_hash,key_columns_json,meta_json)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
             params![v,b.sheet,b.key,b.first_col,b.first_col+b.headers.len() as u32-1,b.header_row,b.depth,last,
             headers,hash(&headers),keys,serde_json::to_string(&b.meta)?])?;
                    sheet = c.last_insert_rowid();
                }
                let mut buffer = Vec::with_capacity(b.rows.len());
                for (row, values) in b.rows {
                    let mut meta = b.row_meta.remove(&row).unwrap_or_else(|| json!({}));
                    if yes(&b.meta["hiddenSheet"]) {
                        meta["hiddenSheet"] = true.into()
                    }
                    if b.meta["hiddenCols"].is_array() && meta["hiddenCols"].is_null() {
                        meta["hiddenCols"] = b.meta["hiddenCols"].clone();
                    }
                    buffer.push((row, values, meta));
                }
                written += write_chunk(c, sheet, &key_indices, &mut buffer, task, None)?;
                if initial || written - last_log >= 10000 {
                    crate::diagnostics::progress(id, written);
                    last_log = written;
                }
                Ok(())
            };
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                parser::stream(path, config, |b, initial| receive(b, initial).map_err(err))
            }))
            .map_err(|_| "解析器无法处理此文件，已保留原索引")??;
            check(task)?;
            let tx = c.transaction()?;
            let count:usize=tx.query_row("SELECT coalesce(sum((SELECT count(*) FROM rows WHERE sheet_id=s.id)),0) FROM sheets s WHERE version_id=?1",[v],|r|r.get(0))?;
            if written != count || signature(path)? != (mtime, size) {
                return Err("同步期间文件发生变动，请重试".into());
            }
            publish_version(&tx, id, old, v, now())?;
            if let Some(config) = rules {
                manage::persist_rules(&tx, &k, config)?;
            }
            bump(&tx)?;
            tx.commit()?;
            c.execute(
                "DELETE FROM file_versions WHERE file_id=?1 AND state='retired'",
                [id],
            )?;
            Ok(true)
        },
    )
}

fn publish_version(
    tx: &rusqlite::Transaction<'_>,
    file: i64,
    old: Option<i64>,
    version: i64,
    built: i64,
) -> Fallible<()> {
    if tx.execute(
        "UPDATE file_versions SET state='ready',built_ms=?2 WHERE id=?1 AND state='staging'",
        params![version, built],
    )? != 1
        || tx.execute(
            "UPDATE files SET active_version_id=?1,state='ok',error_msg=NULL,missing_since_ms=NULL,last_attempt_ms=?2
             WHERE id=?3 AND active_version_id IS ?4",
            params![version, built, file, old],
        )? != 1
    {
        return Err("来源已更新，请重试".into());
    }
    if let Some(prev) = old {
        if tx.execute(
            "UPDATE file_versions SET state='retired' WHERE id=?1 AND state='ready'",
            [prev],
        )? != 1
        {
            return Err("原版本已失效".into());
        }
    }
    Ok(())
}

fn write_chunk(
    c: &Connection,
    sheet: i64,
    keys: &[usize],
    buffer: &mut Vec<(u32, Vec<String>, Value)>,
    task: u64,
    replacement: Option<&str>,
) -> Fallible<usize> {
    if buffer.is_empty() {
        return Ok(0);
    }
    check(task)?;
    let len = buffer.len();
    use rayon::prelude::*;
    static PREP: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    let pool = PREP.get_or_init(|| {
        let n = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(4);
        rayon::ThreadPoolBuilder::new().num_threads(n).build().ok()
    });
    let encode = |(row, values, meta): (u32, Vec<String>, Value)| {
        let data = serde_json::to_string(&values)?;
        let digest = hash(&data);
        Ok::<_, serde_json::Error>((
            row,
            data,
            serde_json::to_string(&meta)?,
            digest,
            query::tokens(&values, &meta),
            manage::business_key(&values, keys),
        ))
    };
    let ready = match pool {
        Some(p) if len >= 256 => p.install(|| {
            std::mem::take(buffer)
                .into_par_iter()
                .map(encode)
                .collect::<Result<Vec<_>, _>>()
        })?,
        _ => buffer
            .drain(..)
            .map(encode)
            .collect::<Result<Vec<_>, _>>()?,
    };
    check(task)?;
    // Workbooks commit independent chunks. A split snapshot groups several
    // chunks into one bounded transaction covering both rows and FTS entries.
    let tx = c
        .is_autocommit()
        .then(|| c.unchecked_transaction())
        .transpose()?;
    {
        let mut insert=c.prepare("INSERT INTO rows(sheet_id,excel_row_num,values_json,cell_meta_json,row_digest,tokens,business_key) VALUES(?1,?2,?3,?4,?5,?6,?7)")?;
        // Legacy libraries let rows_ai index the stored token string. In the
        // compact format insert it only into FTS, in this same transaction.
        let mut fts = if let Some(table) = replacement {
            // Generated only from the numeric staging version, never a path
            // or a name supplied by the workbook.
            Some(c.prepare(&format!("INSERT INTO {table}(rowid,tokens) VALUES(?1,?2)"))?)
        } else if crate::database::compact_index(c)? {
            Some(c.prepare("INSERT INTO rows_fts(rowid,tokens) VALUES(?1,?2)")?)
        } else {
            None
        };
        if let Some(fts) = &mut fts {
            // A rows INSERT with constraints can request a SQLite statement
            // savepoint. Interleaving it with FTS writes flushes partial
            // posting lists. Keep both phases inside the same transaction.
            let mut docs = Vec::with_capacity(len);
            for (row, data, meta, digest, tokens, key) in ready {
                let id = insert.insert(params![sheet, row, data, meta, digest, "", key])?;
                docs.push((id, tokens));
            }
            check(task)?;
            for (id, tokens) in docs {
                fts.execute(params![id, tokens])?;
            }
        } else {
            for (row, data, meta, digest, tokens, key) in ready {
                insert.execute(params![sheet, row, data, meta, digest, tokens, key])?;
            }
        }
    }
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(len)
}

fn fail(c: &mut Connection, id: i64, message: &str) -> Fallible<()> {
    let tx = c.transaction()?;
    let state = if message.starts_with("加密或需要打开密码") {
        "protected"
    } else {
        "error"
    };
    let staged = tx.execute(
        "DELETE FROM file_versions WHERE file_id=?1 AND state='staging'",
        [id],
    )? > 0;
    // A failed stat on an absent file is not a new header problem. A staged
    // replacement reached the parser and can be repaired in the header editor.
    tx.execute(
        "UPDATE files SET state=CASE WHEN state='missing' AND ?1='error' THEN 'missing' ELSE ?1 END,
         error_msg=CASE WHEN state='missing' AND ?1='error' AND NOT ?5 THEN NULL ELSE ?2 END,
         last_attempt_ms=?3,
         active_version_id=CASE WHEN ?1='protected' THEN NULL ELSE active_version_id END WHERE id=?4",
        params![state, message, now(), id, staged],
    )?;
    bump(&tx)?;
    tx.commit()?;
    Ok(())
}

fn scan(
    db: &Path,
    add: Option<&Path>,
    force: bool,
    events: &[std::path::PathBuf],
    progress: impl Fn(usize, usize, &str),
) -> Fallible<Stats> {
    crate::diagnostics::measure(
        "scan",
        &[
            ("add", add.is_some() as u64),
            ("force", force as u64),
            ("events", events.len() as u64),
        ],
        || scan_inner(db, add, force, events, progress),
    )
}
fn scan_inner(
    db: &Path,
    add: Option<&Path>,
    force: bool,
    events: &[std::path::PathBuf],
    progress: impl Fn(usize, usize, &str),
) -> Fallible<Stats> {
    let mut c = open(db)?;
    let task = ticket();
    let changed: HashSet<String> = events
        .iter()
        .map(|p| key(&canonical_path(p).unwrap_or_else(|_| p.to_string_lossy().into_owned())))
        .collect();
    let pref = manage::prefs(&c)?;
    let excluded: HashSet<String> = manage::excluded(&c)?;
    if let Some(path) = add {
        register(&c, path)?
    }
    let mut files = Vec::new();
    for w in roots(&c)? {
        if w.split_source {
            continue;
        }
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
                check(task)?;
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
                    "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "csv" | "et"
                ) {
                    continue;
                }
                let Some(full) = p.to_str() else {
                    failure = Some("有文件路径无法表示".into());
                    continue;
                };
                let k = key(full);
                if excluded.contains(&k) {
                    continue;
                }
                seen.insert(k);
                files.push((w.id, e.into_path()));
            }
        }
        let tx = c.transaction()?;
        if failure.is_none() {
            let mut q = tx.prepare(
                "SELECT id,path_key,state='missing' FROM files WHERE workspace_id=?1
                 AND (state!='missing' OR (error_msg IS NOT NULL AND last_attempt_ms>=missing_since_ms))",
            )?;
            let known = q
                .query_map([w.id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, k, missing) in known {
                if !seen.contains(&k) {
                    if missing {
                        // Only the failed replacement disappeared. Preserve the
                        // original history and its original deletion date.
                        tx.execute("UPDATE files SET error_msg=NULL WHERE id=?1", [id])?;
                        bump(&tx)?;
                        continue;
                    }
                    tx.execute(
                        "UPDATE files SET state='missing',missing_since_ms=?1,error_msg=NULL WHERE id=?2",
                        params![now(), id],
                    )?;
                    if !yes(&pref["keepHistory"]) {
                        tx.execute("UPDATE files SET active_version_id=NULL WHERE id=?1", [id])?;
                        tx.execute("DELETE FROM file_versions WHERE file_id=?1", [id])?;
                    }
                    bump(&tx)?;
                }
            }
        }
        let target = if failure.is_some() {
            "offline"
        } else {
            "online"
        };
        if tx.query_row(
            "SELECT state!=?2 FROM workspaces WHERE id=?1",
            params![w.id, target],
            |r| r.get::<_, bool>(0),
        )? {
            bump(&tx)?;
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
        check(task)?;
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
        match ingest(&mut c, id, path, force || changed.contains(&k), None, task) {
            Ok(true) => updated += 1,
            Ok(false) => skipped += 1,
            Err(e) => {
                fail(&mut c, id, &e.to_string())?;
                check(task)?;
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

pub fn rebuild(db: &Path, progress: impl Fn(usize, usize, &str)) -> Res<Stats> {
    scan(db, None, true, &[], progress).map_err(err)
}
pub fn sync_changed(
    db: &Path,
    changed: &[std::path::PathBuf],
    progress: impl Fn(usize, usize, &str),
) -> Res<Stats> {
    scan(db, None, false, changed, progress).map_err(err)
}

pub fn sync(db: &Path, add: Option<&Path>, progress: impl Fn(usize, usize, &str)) -> Res<Stats> {
    scan(db, add, false, &[], progress).map_err(err)
}

pub fn search(db: &Path, query: &str, offset: usize, limit: usize) -> Res<Page> {
    let v = command(
        db,
        "search",
        json!({"query":query,"offset":offset,"limit":limit,"quick":true}),
    )?;
    serde_json::from_value(v).map_err(err)
}
pub fn pins(db: &Path) -> Res<Vec<Hit>> {
    serde_json::from_value(command(db, "snapshots", json!({"kind":"pin"}))?).map_err(err)
}
pub fn pin(db: &Path, row_id: i64) -> Res<()> {
    command(
        db,
        "add",
        json!({"kind":"pin","selection":{"ids":[row_id]}}),
    )
    .map(|_| ())
}
pub fn unpin(db: &Path, pin_id: i64) -> Res<()> {
    command(db, "delete", json!({"kind":"pin","ids":[pin_id]})).map(|_| ())
}
pub(crate) fn visit_alignment(
    db: &Path,
    args: &Value,
    limit: usize,
    visit: &mut dyn FnMut(Hit) -> Res<()>,
) -> Res<usize> {
    let mut c = open(db).map_err(err)?;
    let tx = c.transaction().map_err(err)?;
    result::visit_alignment(&tx, args, limit, visit).map_err(err)
}
pub fn visit_selected(
    db: &Path,
    args: &Value,
    visit: &mut dyn FnMut(Hit) -> Result<(), String>,
) -> Res<()> {
    if let Some(a) = args.get("alignment") {
        return visit_alignment(db, a, usize::MAX, visit).map(|_| ());
    }
    let mut c = open(db).map_err(err)?;
    let saved = if !yes(&args["memoryOnly"]) && list(&args["readSessionIds"]).is_empty() {
        c.coverage()
    } else {
        None
    };
    let local = coverage::Cache::default();
    let tx = c.transaction().map_err(err)?;
    let (_, hits) = result::run_with(
        &tx,
        args,
        "select",
        Some(visit),
        Some(saved.as_deref().unwrap_or(&local)),
    )
    .map_err(err)?;
    for hit in hits {
        visit(hit)?;
    }
    Ok(())
}

pub fn selected(db: &Path, args: Value) -> Res<Vec<Hit>> {
    let mut c = open(db).map_err(err)?;
    let tx = c.transaction().map_err(err)?;
    result::run(&tx, &args, "select").map(|v| v.1).map_err(err)
}
pub fn command(db: &Path, op: &str, args: Value) -> Res<Value> {
    crate::diagnostics::measure(
        op,
        &[
            ("scope", list(&args["sheetScope"]).len() as u64),
            ("quick", yes(&args["quick"]) as u64),
            ("offset", args["offset"].as_u64().unwrap_or(0)),
            ("limit", args["limit"].as_u64().unwrap_or(0)),
        ],
        || exec(db, op, &args).map_err(err),
    )
}
fn exec(db: &Path, op: &str, args: &Value) -> Fallible<Value> {
    if matches!(op, "align_progress" | "align_cancel") {
        return Ok(align_progress::control(op, args)?);
    }
    let _compare = if matches!(op, "align" | "align_prepare" | "align_page") {
        align_progress::enter(args)?
    } else {
        None
    };
    if op == "cancel_screen" {
        cancel_screen(args);
        return Ok(Value::Null);
    }
    if op == "cancel" {
        cancel_all();
        return Ok(Value::Null);
    }
    if op == "linked_preview" {
        return Ok(result::linked_preview(args));
    }
    if op == "linked_targets" {
        return Ok(json!(result::linked_targets(
            text(&args["column"]),
            &strings(&args["names"])
        )));
    }
    if op == "rebuild" {
        return Ok(json!(scan(db, None, true, &[], |_, _, _| {})?));
    }
    let mut c = open(db)?;
    revision(&c, args)?;
    match op {
        "align_prepare" | "align_page" | "align_drop" => {
            let tx = c.transaction()?;
            result::accelerated::dispatch(db, &tx, op, args)
        }
        "align_preview" => {
            let tx = c.transaction()?;
            result::align_preview(&tx, args)
        }
        "align" => {
            let tx = c.transaction()?;
            result::align(&tx, args)
        }
        "version_catalog" | "versions" => {
            let tx = c.transaction()?;
            versions::dispatch(&tx, op, args)
        }
        "relocate" => {
            manage::dispatch(&mut c, op, args)?;
            drop(c);
            Ok(json!(scan(db, None, false, &[], |_, _, _| {})?))
        }
        "get" | "set" | "workspaces" | "catalog" | "retry" | "toggle" | "rules" | "keys"
        | "preview" | "review" => manage::dispatch(&mut c, op, args),
        "redis" => redis_cache::control(db, args),
        "search" | "lookup_values" | "profile_values" | "batch" | "ids" | "select"
        | "summarize" => {
            // Snapshot the generation before opening the read transaction, so an
            // in-flight search cannot repopulate a cache cleared by a pin edit.
            let generation = (op == "search")
                .then(|| redis_cache::generation(db, args))
                .flatten();
            let coverage = if matches!(
                op,
                "search" | "lookup_values" | "profile_values" | "summarize"
            ) && !yes(&args["memoryOnly"])
                && list(&args["readSessionIds"]).is_empty()
            {
                c.coverage()
            } else {
                None
            };
            let tx = c.transaction()?;
            if let Some(token) = generation {
                return redis_cache::search(&tx, args, token, coverage.as_deref());
            }
            let (reply, hits) = result::run_with(&tx, args, op, None, coverage.as_deref())?;
            if op == "select" {
                Ok(json!(hits))
            } else {
                Ok(reply)
            }
        }
        "snapshots"
        | "snapshot_candidates"
        | "add"
        | "edit"
        | "reorder"
        | "delete"
        | "check"
        | "refresh" => {
            let response = snapshot::dispatch(&mut c, op, args)?;
            if matches!(op, "add" | "edit" | "delete" | "refresh") {
                redis_cache::invalidate(db);
            }
            Ok(response)
        }
        _ => Err("未知操作".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn noop(_: usize, _: usize, _: &str) {}
    #[test]
    fn postings_follow_the_rows_of_the_same_chunk_or_rollback_together() -> Fallible<()> {
        // A test double for the replacement index lets us fail the second
        // posting, and detect even an otherwise-correct row-by-row flush.
        let c = Connection::open_in_memory()?;
        c.execute_batch(
            "CREATE TABLE rows(id INTEGER PRIMARY KEY, sheet_id,excel_row_num,values_json,
                cell_meta_json,row_digest,tokens,business_key);
             CREATE TABLE postings(rowid INTEGER PRIMARY KEY,tokens);
             CREATE TRIGGER all_rows_first BEFORE INSERT ON postings
             WHEN (SELECT count(*) FROM rows)!=3 BEGIN SELECT RAISE(ABORT,'early flush'); END;
             CREATE TRIGGER reject_posting BEFORE INSERT ON postings
             WHEN NEW.rowid=2 BEGIN SELECT RAISE(ABORT,'rejected'); END;",
        )?;
        let send = || {
            let mut rows = (1..=3)
                .map(|i| (i, vec![format!("记录{i}")], json!({})))
                .collect();
            write_chunk(&c, 1, &[], &mut rows, ticket(), Some("postings"))
        };
        assert!(send().unwrap_err().to_string().contains("rejected"));
        let sizes = || {
            c.query_row(
                "SELECT (SELECT count(*) FROM rows), (SELECT count(*) FROM postings)",
                [],
                |r| Ok((r.get::<_, usize>(0)?, r.get::<_, usize>(1)?)),
            )
        };
        assert_eq!(sizes()?, (0, 0));
        c.execute_batch("DROP TRIGGER reject_posting")?;
        assert_eq!(send()?, 3);
        assert_eq!(sizes()?, (3, 3));
        for i in 1..=3 {
            let terms: String =
                c.query_row("SELECT tokens FROM postings WHERE rowid=?1", [i], |r| {
                    r.get(0)
                })?;
            assert_eq!(terms, query::tokens(&[format!("记录{i}")], &json!({})));
        }
        Ok(())
    }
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

#[cfg(test)]
mod validation;
