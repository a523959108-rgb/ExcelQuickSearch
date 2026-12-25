#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

#[cfg(windows)]
mod desktop;

// Exercise the shared model, ranking and worker validation on non-Windows CI.
#[cfg(all(test, not(windows)))]
mod desktop {
    mod npu;
    mod split;
    mod update_lock;
    mod updater;
}

#[cfg(windows)]
fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--self-test")) {
        if eqs_core::self_test().is_err() {
            std::process::exit(1);
        }
        return;
    }
    desktop::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("ExcelQuickSearch 桌面界面仅支持 Windows x64。");
    std::process::exit(1);
}
