//! Progress and cooperative cancellation belong to one comparison request.
//! The WebView only sees counts; never share keys, sheet names, or paths.
use super::*;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Active {
    cancelled: AtomicBool,
    progress: Mutex<(&'static str, usize, usize)>,
}

#[derive(Default)]
struct Registry {
    jobs: HashMap<String, Arc<Active>>,
    // The stop command may overtake a queued worker. Retain a bounded number
    // of such tokens, never cancel a different operation on the same thread.
    stopped: VecDeque<String>,
}
fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: std::sync::OnceLock<Mutex<Registry>> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Active>>> = const { RefCell::new(None) };
}

pub(super) struct Guard(String);
impl Drop for Guard {
    fn drop(&mut self) {
        CURRENT.set(None);
        registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .jobs
            .remove(&self.0);
    }
}

fn id(args: &Value) -> Fallible<&str> {
    let s = text(&args["comparisonId"]);
    if s.is_empty() || s.len() > 80 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("比对任务标识无效".into());
    }
    Ok(s)
}

pub(super) fn enter(args: &Value) -> Fallible<Option<Guard>> {
    if args["comparisonId"].is_null() {
        return Ok(None);
    }
    let s = id(args)?;
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    if reg.stopped.iter().any(|other| other == s) {
        return Err("比对已停止".into());
    }
    if reg.jobs.contains_key(s) || CURRENT.with_borrow(|v| v.is_some()) {
        return Err("比对任务重复".into());
    }
    let active = Arc::new(Active::default());
    reg.jobs.insert(s.to_owned(), active.clone());
    CURRENT.set(Some(active));
    Ok(Some(Guard(s.to_owned())))
}

/// Inspect or stop one in-flight comparison without acquiring the library lock.
pub fn control(op: &str, args: &Value) -> Res<Value> {
    let s = id(args).map_err(err)?;
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    if op == "align_cancel" {
        if let Some(job) = reg.jobs.get(s) {
            job.cancelled.store(true, Ordering::Release);
        } else {
            if reg.stopped.len() >= 64 {
                reg.stopped.pop_front();
            }
            reg.stopped.push_back(s.to_owned());
        }
        return Ok(Value::Null);
    }
    if let Some(job) = reg.jobs.get(s) {
        let (stage, done, total) = *job.progress.lock().unwrap_or_else(|e| e.into_inner());
        return Ok(json!({"stage":stage,"done":done,"total":total}));
    }
    Ok(Value::Null)
}

#[inline]
pub(super) fn cancelled() -> bool {
    CURRENT.with_borrow(|v| {
        v.as_ref()
            .is_some_and(|j| j.cancelled.load(Ordering::Acquire))
    })
}

pub(super) fn report(stage: &'static str, done: usize, total: usize) -> Fallible<()> {
    CURRENT.with_borrow(|v| {
        if let Some(job) = v {
            if job.cancelled.load(Ordering::Acquire) {
                return Err("比对已停止".into());
            }
            *job.progress.lock().unwrap_or_else(|e| e.into_inner()) = (stage, done, total);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_progress_and_stop_do_not_interrupt_other_jobs() -> Fallible<()> {
        let a = json!({"comparisonId":"A-1"});
        let b = json!({"comparisonId":"B-2"});
        let task = ticket();
        let guard = enter(&a)?;
        report("source", 8192, 10_000_000)?;
        let (a2, b2) = (a.clone(), b.clone());
        std::thread::spawn(move || {
            let _guard = enter(&b2).unwrap();
            assert_eq!(
                control("align_progress", &a2).unwrap(),
                json!({"stage":"source","done":8192,"total":10_000_000})
            );
            control("align_cancel", &a2).unwrap();
            assert!(!cancelled());
        })
        .join()
        .unwrap();
        assert!(cancelled());
        assert!(check(task).is_err());
        assert!(report("match", 1, 1).is_err());
        drop(guard);
        assert!(!cancelled());
        assert_eq!(control("align_progress", &a)?, Value::Null);
        control("align_cancel", &b)?;
        assert!(enter(&b).is_err());
        Ok(())
    }
}
