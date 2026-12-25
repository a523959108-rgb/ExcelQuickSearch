//! A shared guard spans each desktop job, including dialogs, child processes
//! and final writes. Only the install handoff needs exclusive access.
use std::sync::{RwLock, RwLockReadGuard};

#[cfg(windows)]
pub(super) static TASKS: TaskGate = TaskGate(RwLock::new(false));
pub(super) struct TaskGate(RwLock<bool>);

const UPDATING: &str = "正在安装更新，请等待应用重启";

impl TaskGate {
    pub(super) fn enter(&self) -> Result<RwLockReadGuard<'_, bool>, String> {
        let guard = self.0.try_read().map_err(|_| UPDATING)?;
        if *guard {
            return Err(UPDATING.into());
        }
        Ok(guard)
    }

    pub(super) fn install<T>(
        &self,
        action: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let mut launched = self
            .0
            .try_write()
            .map_err(|_| "仍有任务正在进行，请等待查询、索引、拆分或导出完成后再安装更新")?;
        if *launched {
            return Err(UPDATING.into());
        }
        let result = action()?;
        // app.exit() queues an event. Do not let new jobs start before exit.
        *launched = true;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_and_background_tasks_exclude_install() {
        let gate = TaskGate(RwLock::new(false));
        let foreground = gate.enter().unwrap();
        let background = gate.enter().unwrap();
        assert!(gate.install::<()>(|| panic!("busy")).is_err());
        drop(foreground);
        assert!(gate.install::<()>(|| panic!("busy")).is_err());
        drop(background);
        gate.install(|| {
            assert!(gate.enter().is_err());
            Ok(())
        })
        .unwrap();
        assert!(gate.enter().is_err());
        assert!(gate.install::<()>(|| panic!("double launch")).is_err());
    }

    #[test]
    fn failed_launch_allows_more_work_and_retry() {
        let gate = TaskGate(RwLock::new(false));
        assert_eq!(
            gate.install::<()>(|| Err("失败".into())).unwrap_err(),
            "失败"
        );
        drop(gate.enter().unwrap());
        gate.install(|| Ok(())).unwrap();
    }
}
