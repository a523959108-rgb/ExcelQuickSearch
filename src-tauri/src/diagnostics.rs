//! Bounded, local flight recorder. Never stringify IPC payloads, paths, or errors into a log.
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    time::Instant,
};

const MAX: u64 = 512 * 1024;
const ACTIVE: &str = "activity.log";
const LAST: &str = "previous.log";
static DIR: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());
static SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(windows)]
fn memory() -> String {
    // PROCESS_MEMORY_COUNTERS, from psapi.h. This measures the host, excluding WebView2.
    #[repr(C)]
    struct Counters {
        size: u32,
        faults: u32,
        peak: usize,
        current: usize,
        other: [usize; 6],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            handle: *mut std::ffi::c_void,
            p: *mut Counters,
            size: u32,
        ) -> i32;
    }
    let size = std::mem::size_of::<Counters>() as u32;
    let mut m = Counters {
        size,
        faults: 0,
        peak: 0,
        current: 0,
        other: [0; 6],
    };
    // SAFETY: temporary pseudo-handle, writable buffer of the exact declared size.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size) } != 0 {
        return format!(" hostMiB={} peakMiB={}", m.current >> 20, m.peak >> 20);
    }
    String::new()
}
#[cfg(not(windows))]
fn memory() -> String {
    String::new()
}

fn append(dir: &Path, line: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let file = dir.join(ACTIVE);
    if fs::metadata(&file).map(|v| v.len()).unwrap_or(0) + line.len() as u64 > MAX {
        fs::rename(&file, dir.join(LAST))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(line.as_bytes())
}
fn record(message: String) {
    if let Some(dir) = DIR.get() {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let line = format!(
            "{} pid={} {}{}\r\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            std::process::id(),
            message,
            memory()
        );
        let _ = append(dir, &line);
    }
}
pub fn init(dir: PathBuf) {
    if DIR.set(dir).is_ok() {
        record(format!(
            "START ExcelQuickSearch {} {} {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
        let old = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            record("PANIC".into());
            old(info)
        }));
    }
}
fn logs(dir: &Path, clear: bool) -> io::Result<String> {
    let mut text = String::new();
    for name in [LAST, ACTIVE] {
        let path = dir.join(name);
        let res = if clear {
            fs::remove_file(path)
        } else {
            fs::File::open(path).and_then(|f| f.take(MAX).read_to_string(&mut text).map(|_| ()))
        };
        match res {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
    }
    Ok(text)
}
pub fn report(clear: bool) -> Result<String, String> {
    let dir = DIR.get().ok_or("日志目录不可用")?;
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let body = logs(dir, clear).map_err(|_| "无法读写诊断日志，请检查目录权限")?;
    Ok(format!(
        "ExcelQuickSearch {} · {} {} · Local time · Host only{}\r\n{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        memory(),
        body
    ))
}
fn category(s: &str) -> &'static str {
    for (words, code) in [
        (&["取消", "cancel"][..], "cancelled"),
        (&["密码", "加密"], "protected"),
        (&["过大", "上限", "超出", "过多", "超过", "内存"], "limit"),
        (&["占用", "locked", "busy"], "busy"),
        (&["失效", "重试", "已更新", "刷新"], "changed"),
        (&["空间", "disk"], "storage"),
        (&["权限", "拒绝", "permission"], "permission"),
        (&["解析", "格式", "读取", "损坏"], "parse"),
    ] {
        if words.iter().any(|w| s.contains(w)) {
            return code;
        }
    }
    "other"
}
fn allowed(op: &str) -> bool {
    matches!(
        op,
        "scan"
            | "import"
            | "search"
            | "batch"
            | "align"
            | "align_prepare"
            | "align_page"
            | "redis"
            | "field_advice"
            | "lookup_values"
            | "profile_values"
            | "catalog"
            | "versions"
            | "version_catalog"
            | "version_unlock"
            | "compact"
            | "rebuild"
            | "retry"
            | "preview"
            | "review"
            | "rules"
            | "select"
            | "summarize"
            | "ids"
            | "open"
            | "bootstrap"
            | "migrate"
            | "restore"
            | "export"
            | "copy"
    )
}

pub fn user_interface(failed: bool, elapsed: u64, scope: u64) {
    record(format!(
        "{} ms={elapsed} scope={scope}",
        if failed { "UI_ERROR" } else { "UI_FRAME" }
    ))
}
pub fn measure<T, E: std::fmt::Display>(
    op: &str,
    fields: &[(&'static str, u64)],
    job: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    if DIR.get().is_none() || !allowed(op) {
        return job();
    }
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut msg = format!("#{id} {op} BEGIN");
    for (k, v) in fields {
        msg.push_str(&format!(" {k}={v}"))
    }
    record(msg);
    let now = Instant::now();
    let out = job();
    let status = match &out {
        Ok(_) => "OK".to_owned(),
        Err(e) => format!("ERROR code={}", category(&e.to_string())),
    };
    record(format!(
        "#{id} {op} {status} ms={}",
        now.elapsed().as_millis()
    ));
    out
}
pub(crate) fn progress(file: i64, rows: usize) {
    if DIR.get().is_some() {
        record(format!("import PROGRESS file={file} rows={rows}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn privacy_rotation_and_clear() {
        assert!(!allowed("search 密码123"));
        assert_eq!(category("C:/客户/abc.xlsx 无法读取"), "parse");
        assert_eq!(category("订单 123456"), "other");
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        append(d, &"x".repeat(MAX as usize)).unwrap();
        append(d, &"y".repeat(MAX as usize)).unwrap();
        append(d, "最近一次\n").unwrap();
        let data = logs(d, false).unwrap();
        assert!(!data.contains('x') && data.starts_with('y') && data.ends_with("最近一次\n"));
        logs(d, true).unwrap();
        assert!(logs(d, false).unwrap().is_empty());
    }
}
