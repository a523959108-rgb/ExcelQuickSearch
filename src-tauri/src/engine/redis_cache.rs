//! Optional, session-only cache. The WebView cannot choose the host, port,
//! Redis command, key, or value. SQLite is always authoritative.
use super::*;
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::PathBuf,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_PAGE: usize = 1024 * 1024;
const CAPACITY: usize = 16;
const TTL: u64 = 120;
const LIMIT: Duration = Duration::from_millis(80);
const OFFLINE: &str =
    "无法使用本机 Redis，已改用 SQLite。请检查 127.0.0.1:6379 的服务、权限和响应时间。";
type Optional<T> = Result<T, ()>;

// Only bounded RESP2 replies are accepted. For GET the expected size is
// already known locally, so no part of a reply determines allocation size.
fn send(port: u16, parts: &[&[u8]], expected: usize) -> Optional<Vec<u8>> {
    let until = Instant::now() + LIMIT;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, LIMIT).map_err(|_| ())?;
    let mut req = format!("*{}\r\n", parts.len()).into_bytes();
    for p in parts {
        req.extend_from_slice(format!("${}\r\n", p.len()).as_bytes());
        req.extend_from_slice(p);
        req.extend_from_slice(b"\r\n");
    }
    let mut rest = &req[..];
    while !rest.is_empty() {
        stream
            .set_write_timeout(Some(until.saturating_duration_since(Instant::now())))
            .map_err(|_| ())?;
        let n = stream.write(rest).map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        rest = &rest[n..];
    }
    let mut bytes = Vec::with_capacity(expected + 32);
    let mut buf = [0u8; 8192];
    let header = format!("${expected}\r\n");
    loop {
        stream
            .set_read_timeout(Some(until.saturating_duration_since(Instant::now())))
            .map_err(|_| ())?;
        let n = stream.read(&mut buf).map_err(|_| ())?;
        if n == 0 {
            return Err(());
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > expected + 32 || bytes[0] == b'-' {
            return Err(());
        }
        if expected == 0 {
            if bytes.ends_with(b"\r\n") {
                return Ok(bytes);
            }
            continue;
        }
        if bytes == b"$-1\r\n" {
            return Ok(vec![]);
        }
        if bytes.len() >= header.len() + expected + 2 {
            return bytes
                .strip_prefix(header.as_bytes())
                .and_then(|b| b.strip_suffix(b"\r\n"))
                .filter(|b| b.len() == expected)
                .map(|b| b.to_vec())
                .ok_or(());
        }
    }
}

struct Entry {
    name: String,
    nonce: [u8; 12],
    size: usize,
    valid_until: Instant,
}
struct Session {
    db: PathBuf,
    secret: Zeroizing<[u8; 32]>,
    salt: Zeroizing<[u8; 32]>,
    port: u16,
    entries: VecDeque<Entry>,
    hits: u64,
    writes: u64,
    skipped: u64,
}
impl Session {
    fn new(db: &Path, port: u16) -> Optional<Self> {
        if send(port, &[b"PING"], 0)? != b"+PONG\r\n" {
            return Err(());
        }
        let mut secret = Zeroizing::new([0; 32]);
        let mut salt = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *secret).map_err(|_| ())?;
        getrandom::fill(&mut *salt).map_err(|_| ())?;
        Ok(Self {
            db: db.to_owned(),
            secret,
            salt,
            port,
            entries: VecDeque::new(),
            hits: 0,
            writes: 0,
            skipped: 0,
        })
    }
    fn cipher(&self) -> Aes256Gcm {
        Aes256Gcm::new((&*self.secret).into())
    }
    fn name(&self, id: &str, rev: i64, a: &Value) -> String {
        let mut canonical = a.clone();
        if let Some(obj) = canonical.as_object_mut() {
            for k in ["screenId", "dbId", "revision", "quick"] {
                obj.remove(k);
            }
        }
        let mut digest = Sha256::new();
        digest.update(self.salt.as_slice());
        digest.update(serde_json::to_vec(&(id, rev, &canonical)).expect("JSON search"));
        format!("eqs:beta:{:x}", digest.finalize())
    }
    fn delete(&self, entries: &[&Entry]) -> Optional<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let mut cmd = vec![&b"DEL"[..]];
        cmd.extend(entries.iter().map(|e| e.name.as_bytes()));
        let response = send(self.port, &cmd, 0)?;
        if response.first() != Some(&b':') {
            return Err(());
        }
        Ok(())
    }
    fn read(&mut self, name: &str) -> Optional<Option<Value>> {
        self.entries.retain(|e| e.valid_until > Instant::now());
        let Some(i) = self.entries.iter().position(|e| e.name == name) else {
            return Ok(None);
        };
        let e = &self.entries[i];
        let raw = send(self.port, &[b"GET", name.as_bytes()], e.size)?;
        if raw.is_empty() {
            self.entries.remove(i);
            return Ok(None);
        }
        let page = Zeroizing::new(
            self.cipher()
                .decrypt(
                    Nonce::from_slice(&e.nonce),
                    Payload {
                        msg: &raw,
                        aad: name.as_bytes(),
                    },
                )
                .map_err(|_| ())?,
        );
        let value = serde_json::from_slice(&page).map_err(|_| ())?;
        self.hits += 1;
        Ok(Some(value))
    }
    fn write(&mut self, name: String, page: &Value) -> Optional<bool> {
        // Bound serialization even when the displayed page contains long notes.
        let mut out = Zeroizing::new(Vec::new());
        if serde_json::to_writer(Capped(&mut out), page).is_err() {
            self.skipped += 1;
            return Ok(false);
        }
        let mut nonce = [0; 12];
        getrandom::fill(&mut nonce).map_err(|_| ())?;
        let bytes = self
            .cipher()
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &out,
                    aad: name.as_bytes(),
                },
            )
            .map_err(|_| ())?;
        self.entries
            .retain(|e| e.name != name && e.valid_until > Instant::now());
        if self.entries.len() >= CAPACITY {
            self.delete(&[&self.entries[0]])?;
            self.entries.pop_front();
        }
        if send(
            self.port,
            &[
                b"SET",
                name.as_bytes(),
                &bytes,
                b"EX",
                TTL.to_string().as_bytes(),
            ],
            0,
        )? != b"+OK\r\n"
        {
            return Err(());
        }
        self.entries.push_back(Entry {
            name,
            nonce,
            size: bytes.len(),
            valid_until: Instant::now() + Duration::from_secs(TTL),
        });
        self.writes += 1;
        Ok(true)
    }
}
struct Capped<'a>(&'a mut Vec<u8>);
impl Write for Capped<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if b.len() > MAX_PAGE - self.0.len() {
            return Err(std::io::Error::other("page too large"));
        }
        self.0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct Cache {
    session: Option<Session>,
    generation: u64,
    message: &'static str,
}
impl Cache {
    fn purge(&mut self, close: bool) {
        self.generation += 1;
        if let Some(s) = self.session.as_mut() {
            if s.delete(&s.entries.iter().collect::<Vec<_>>()).is_err() {
                self.message = "清理未确认，已丢弃会话密钥，残留缓存键将在 120 秒内过期。";
                self.session = None;
                return;
            }
            s.entries.clear();
        }
        if close {
            self.session = None;
        }
    }
    fn failed(&mut self) {
        self.generation += 1;
        self.session = None;
        self.message = OFFLINE;
    }
    fn report(&mut self, db: &Path) -> Value {
        let s = self.session.as_mut().filter(|s| s.db == db);
        let Some(s) = s else {
            return json!({"enabled":false,"message":self.message,"hits":0,"writes":0,"entries":0,"skipped":0});
        };
        s.entries.retain(|e| e.valid_until > Instant::now());
        json!({"enabled":true,"message":self.message,"hits":s.hits,"writes":s.writes,"entries":s.entries.len(),"skipped":s.skipped})
    }
}
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);
pub(crate) fn close(db: &Path) {
    let Ok(mut c) = CACHE.lock() else { return };
    if c.session.as_ref().is_some_and(|s| s.db == db) {
        c.purge(true);
    }
    if c.session.is_none() {
        c.message = "";
    }
}
pub(super) fn invalidate(db: &Path) {
    let Ok(mut c) = CACHE.lock() else { return };
    if c.session.as_ref().is_some_and(|s| s.db == db) {
        c.purge(false);
    }
}
pub(super) fn control(db: &Path, a: &Value) -> Fallible<Value> {
    let action = text(&a["action"]);
    if crate::database::encrypted(db) && matches!(action, "enable" | "probe") {
        return Err("加密库不使用外部缓存".into());
    }
    let mut c = CACHE.lock().map_err(|_| "缓存不可用")?;
    if action != "status" {
        c.message = "";
    }
    match action {
        "enable" => {
            c.purge(true);
            if let Ok(s) = Session::new(db, 6379) {
                c.session = Some(s);
                c.message = "已开启，仅当前资料库会话有效。";
            } else {
                c.failed()
            }
        }
        "probe" => {
            if send(6379, &[b"PING"], 0).is_ok_and(|r| r == b"+PONG\r\n") {
                c.message = "本机 Redis 响应正常。";
            } else {
                c.failed()
            }
        }
        "clear" => {
            c.message = "已清理本次会话的缓存。";
            c.purge(false)
        }
        "disable" => c.purge(true),
        "status" => (),
        _ => return Err("未知缓存操作".into()),
    }
    Ok(c.report(db))
}
static NEXT: AtomicU64 = AtomicU64::new(1);
pub(super) fn generation(db: &Path, a: &Value) -> Option<u64> {
    if yes(&a["quick"])
        || !a["entries"].is_null()
        || !a["linkedCell"].is_null()
        || !a["readSessionIds"].is_null()
        || yes(&a["memoryOnly"])
        || crate::database::encrypted(db)
    {
        return None;
    }
    let c = CACHE.try_lock().ok()?;
    c.session
        .as_ref()
        .filter(|s| s.db == db)
        .map(|_| c.generation)
}
pub(super) fn search(
    tx: &Connection,
    a: &Value,
    generation: u64,
    coverage: Option<&coverage::Cache>,
) -> Fallible<Value> {
    let started = Instant::now();
    let task = ticket();
    let screen = a["screenId"].as_u64().unwrap_or(0);
    let check_screen = || -> Fallible<()> {
        if screen != 0 && STOPPED[screen as usize % STOPPED.len()].load(Ordering::Acquire) == screen
        {
            return Err("查询已取消".into());
        }
        check(task)
    };
    check_screen()?;
    let (db, rev) = revision(tx, a)?;
    let mut pending = None;
    let mut status = "busy";
    if let Ok(mut c) = CACHE.try_lock() {
        if c.generation == generation {
            if let Some(s) = c.session.as_mut() {
                let name = s.name(&db, rev, a);
                match s.read(&name) {
                    Ok(Some(mut page)) => {
                        check_screen()?;
                        page["cache"] = json!("hit");
                        page["queryId"] = json!(format!(
                            "{db}-{rev}-redis-{}",
                            NEXT.fetch_add(1, Ordering::Relaxed)
                        ));
                        page["tookMs"] = json!(started.elapsed().as_millis());
                        return Ok(page);
                    }
                    Ok(None) => pending = Some(name),
                    Err(()) => {
                        c.failed();
                        status = "offline"
                    }
                }
            }
        }
    }
    let mut page = result::run_with(tx, a, "search", None, coverage)?.0;
    if let Some(name) = pending {
        if let Ok(mut c) = CACHE.try_lock() {
            if c.generation == generation {
                if let Some(s) = c.session.as_mut() {
                    status = match s.write(name, &page) {
                        Ok(true) => "stored",
                        Ok(false) => "large",
                        Err(()) => {
                            c.failed();
                            "offline"
                        }
                    };
                }
            }
        }
    }
    check_screen()?;
    page["cache"] = json!(status);
    page["tookMs"] = json!(started.elapsed().as_millis());
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn local() -> Session {
        Session {
            db: PathBuf::from("test"),
            secret: Zeroizing::new([11; 32]),
            salt: Zeroizing::new([71; 32]),
            entries: VecDeque::new(),
            port: 0,
            hits: 0,
            writes: 0,
            skipped: 0,
        }
    }
    #[test]
    fn bindings_and_size_limit() {
        let mut s = local();
        let query =
            json!({"query":"片区:北区","screenId":42,"revision":3,"dbId":"business","quick":false});
        let name = s.name("business", 3, &query);
        assert_eq!(
            name,
            s.name("business", 3, &json!({"query":"片区:北区","screenId":55}))
        );
        assert_ne!(name, s.name("business", 4, &query));
        assert_ne!(name, s.name("other", 3, &query));
        assert_ne!(
            name,
            s.name("business", 3, &json!({"query":"片区:北区","offset":100}))
        );
        assert!(!name.contains("北区"));
        assert!(!s
            .write(name, &json!({"test":"A".repeat(MAX_PAGE)}))
            .unwrap());
        assert_eq!(s.skipped, 1);
    }
    #[test]
    fn rejected_encrypted_and_invalid_responses() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("encrypted.db");
        crate::database::unlock(&db, "test-only".to_owned());
        assert!(control(&db, &json!({"action":"enable"})).is_err());
        crate::database::lock(&db);
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for reply in [
                &b"+PONG\r\n"[..],
                b"+OK\r\n",
                b"$17\r\n00000000000000000\r\n",
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut buf = [0; 512];
                let n = socket.read(&mut buf).unwrap();
                assert!(n > 0);
                socket.write_all(reply).unwrap();
            }
        });
        let mut s = Session::new(&db, port).unwrap();
        s.write("test".to_string(), &json!(0)).unwrap();
        assert!(s.read("test").is_err());
        server.join().unwrap();
    }
    // Run in its own process against an isolated, ephemeral Redis service.
    #[test]
    #[ignore = "requires local Redis on loopback port 6379"]
    fn redis_live() -> Res<()> {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        init(&db)?;
        let root = dir.path().join("files");
        fs::create_dir(&root).map_err(err)?;
        let file = root.join("app.csv");
        fs::write(&file, "客户,区域\n天蓝测试,北区\n乙,南区\n").map_err(err)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let cmd = |action: &str| command(&db, "redis", json!({"action":action}));
        let query = |id: u64| command(&db, "search", json!({"query":"北区","screenId":id}));
        assert_eq!(cmd("status")?["enabled"], false);
        assert!(query(1)?["cache"].is_null());
        assert_eq!(cmd("probe")?["enabled"], false);
        assert_eq!(cmd("enable")?["enabled"], true);
        assert!(command(&db, "search", json!({"quick":true,"query":"北区"}))?["cache"].is_null());
        let first = query(2)?;
        assert_eq!(first["cache"], "stored");
        let second = query(3)?;
        assert_eq!(second["cache"], "hit");
        assert_eq!(first["total"], 1);
        assert_ne!(first["queryId"], second["queryId"]);
        assert_eq!(first["items"], second["items"]);
        cancel_screen(&json!({"screenId":4}));
        assert!(query(4).is_err());
        let (name, len) = {
            let c = CACHE.lock().unwrap();
            let s = c.session.as_ref().unwrap();
            let e = &s.entries[0];
            (e.name.clone(), e.size)
        };
        let bytes = send(6379, &[b"GET", name.as_bytes()], len).unwrap();
        assert_eq!(bytes.len(), len);
        assert!(!String::from_utf8_lossy(&bytes).contains("天蓝测试"));
        let ttl = send(6379, &[b"TTL", name.as_bytes()], 0).unwrap();
        assert!((1..=TTL).contains(
            &std::str::from_utf8(&ttl[1..])
                .unwrap()
                .trim()
                .parse::<u64>()
                .unwrap()
        ));
        pin(&db, first["items"][0]["id"].as_i64().unwrap())?;
        assert!(send(6379, &[b"GET", name.as_bytes()], len)
            .unwrap()
            .is_empty());
        let after_pin = query(5)?;
        assert_eq!(after_pin["cache"], "stored");
        assert_eq!(after_pin["items"][0]["pinned"], true);
        fs::write(&file, "客户,区域\n天蓝测试,北区\n乙,南区\n丙,北区\n").map_err(err)?;
        sync(&db, None, |_, _, _| {})?;
        assert_eq!(query(6)?["total"], 2);
        let stale = json!({"query":"北区","revision":first["revision"]});
        assert!(command(&db, "search", stale).is_err());
        assert_eq!(cmd("clear")?["entries"], 0);
        for i in 0..20 {
            let p = command(&db, "search", json!({"query":format!("北区{i}")}))?;
            assert_eq!(p["cache"], "stored");
        }
        assert_eq!(cmd("status")?["entries"], CAPACITY);
        assert_eq!(cmd("disable")?["enabled"], false);
        assert_eq!(cmd("enable")?["entries"], 0);
        assert_eq!(query(7)?["cache"], "stored");
        crate::database::lock(&db);
        assert_eq!(cmd("status")?["enabled"], false);
        Ok(())
    }
}
