//! A version dialog owns one short-lived set of password-authorized workbooks.
//! The index remains untouched. Only Office receives a password, never this module.
use super::*;
use std::sync::Arc;
use zeroize::Zeroizing;

pub(super) type Rows = Arc<[(u32, Zeroizing<String>)]>;
struct Block {
    sheet: String,
    key: String,
    headers: Vec<String>,
    rows: Rows,
}
#[derive(PartialEq)]
struct File {
    id: i64,
    root: i64,
    name: String,
    path: String,
    size: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
}
struct Book {
    file: File,
    blocks: Vec<Block>,
    bytes: usize,
}
struct Session {
    token: String,
    library: (String, i64),
    books: Vec<Book>,
}
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static UNLOCK: Mutex<()> = Mutex::new(());
const CLOSED: &str = "临时读取已结束，请重新打开多版本对比";
const CHANGED: &str = "加密文件已变更，请重新打开多版本对比";
const PROTECTED: &str = "SELECT f.id,w.id,f.file_name,f.file_path FROM files f
    JOIN workspaces w ON w.id=f.workspace_id WHERE w.enabled=1 AND w.state='online'
    AND f.state='protected' AND lower(substr(f.file_name,-5))='.xlsx'";

impl File {
    fn load(r: &rusqlite::Row<'_>) -> Fallible<Self> {
        let path: String = r.get(3)?;
        let meta = fs::metadata(&path)?;
        if !meta.is_file()
            || !Path::new(&path)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("xlsx"))
        {
            return Err("原文件不是 XLSX".into());
        }
        Ok(Self {
            id: r.get(0)?,
            root: r.get(1)?,
            name: r.get(2)?,
            path,
            size: meta.len(),
            modified: meta.modified()?,
            created: meta.created().ok(),
        })
    }
    fn item(&self) -> Value {
        let ms = |t: SystemTime| {
            t.duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis() as i64)
        };
        json!({"fileId":self.id,"workspaceId":self.root,"file":self.name,"path":self.path,
            "createdMs":self.created.and_then(ms),"modifiedMs":ms(self.modified).unwrap_or_default(),
            "sheet":"","block":"","headers":[],"keyColumns":[],"rows":0,"locked":true})
    }
}

pub fn clear_private(token: Option<&str>) {
    let mut slot = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if token.is_none() || slot.as_ref().map(|s| s.token.as_str()) == token {
        *slot = None;
    }
}
pub(super) fn begin(c: &Connection, a: &Value, items: &mut Vec<Value>) -> Fallible<()> {
    let token = text(&a["session"]);
    if token.is_empty() {
        return Ok(());
    }
    let mut q = c.prepare(PROTECTED)?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        if let Ok(f) = File::load(row) {
            items.push(f.item());
        }
    }
    let session = Session {
        token: token.to_owned(),
        library: revision(c, a)?,
        books: vec![],
    };
    *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = Some(session);
    Ok(())
}

fn access<T>(
    c: &Connection,
    a: &Value,
    id: i64,
    f: impl FnOnce(&mut Session, File) -> Fallible<T>,
) -> Fallible<T> {
    let library = revision(c, a)?;
    let mut q = c.prepare(&format!("{PROTECTED} AND f.id=?1"))?;
    let mut rows = q.query([id])?;
    let file = File::load(rows.next()?.ok_or("请选择在线的加密 XLSX 文件")?)?;
    let mut slot = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    let session = slot
        .as_mut()
        .filter(|s| s.token == text(&a["session"]) && s.library == library)
        .ok_or(CLOSED)?;
    f(session, file)
}
pub fn unlock_private(
    db: &Path,
    a: &Value,
    read: impl FnOnce(&str) -> Res<Vec<(String, u32, u32, String)>>,
) -> Res<Value> {
    let _one = UNLOCK.try_lock().map_err(|_| "已有文件正在临时读取")?;
    let id = number(&a["id"]).map_err(err)?;
    let original = {
        let c = open(db).map_err(err)?;
        access(&c, a, id, |s, file| {
            if s.books.len() >= MAX_VERSIONS || s.books.iter().any(|b| b.file.id == id) {
                return Err("每次最多解锁 20 份文件，同一文件只需解锁一次".into());
            }
            Ok(file)
        })
        .map_err(err)?
    };
    // Never hold the database or session lock across the native modal prompt.
    let cells = read(&original.path)?;
    let mut bytes = 0;
    let mut blocks = vec![];
    let mut items = vec![];
    for b in parser::private_blocks(cells)? {
        let mut item = original.item();
        item["locked"] = false.into();
        item["memoryOnly"] = true.into();
        item["sheet"] = json!(b.sheet);
        item["block"] = json!(b.key);
        item["range"] = json!(block_range(
            b.first_col,
            b.header_row,
            b.first_col + b.headers.len() as u32 - 1,
            b.last_row
        ));
        item["headers"] = json!(b.headers);
        item["rows"] = json!(b.rows.len());
        bytes += item.to_string().len();
        let mut rows = Vec::with_capacity(b.rows.len());
        for (r, row) in b.rows {
            let raw = Zeroizing::new(serde_json::to_string(&row).map_err(err)?);
            bytes += raw.len() + std::mem::size_of_val(&raw) + 4;
            rows.push((r, raw));
        }
        blocks.push(Block {
            sheet: b.sheet,
            key: b.key,
            headers: b.headers,
            rows: rows.into(),
        });
        items.push(item);
    }
    let c = open(db).map_err(err)?;
    access(&c, a, id, |session, file| {
        if original != file {
            return Err(CHANGED.into());
        }
        if bytes + session.books.iter().map(|b| b.bytes).sum::<usize>() > 32 * 1024 * 1024 {
            return Err("本次临时读取数据超过 32 MiB，请重新打开并减少文件数量".into());
        }
        session.books.push(Book {
            file,
            blocks,
            bytes,
        });
        Ok(Value::Array(items))
    })
    .map_err(err)
}
pub(super) fn source(c: &Connection, a: &Value, spec: &Value) -> Fallible<(Rows, Vec<String>)> {
    access(c, a, number(&spec["fileId"])?, |s, file| {
        let book = s
            .books
            .iter()
            .find(|b| b.file.id == file.id)
            .ok_or(CLOSED)?;
        if file != book.file {
            return Err(CHANGED.into());
        }
        let b = book
            .blocks
            .iter()
            .find(|b| b.sheet == text(&spec["sheet"]) && b.key == text(&spec["block"]))
            .ok_or(CLOSED)?;
        Ok((b.rows.clone(), b.headers.clone()))
    })
}
pub(super) fn ensure_active(c: &Connection, a: &Value) -> Fallible<()> {
    let library = revision(c, a)?;
    let slot = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if !slot
        .as_ref()
        .is_some_and(|s| s.token == text(&a["session"]) && s.library == library)
    {
        return Err(CLOSED.into());
    }
    Ok(())
}
