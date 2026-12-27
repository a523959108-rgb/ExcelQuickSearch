#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

#[cfg(windows)]
mod desktop;

// Exercise the shared model, ranking and worker validation on non-Windows CI.
#[cfg(all(test, not(windows)))]
mod desktop {
    #[test]
    fn alignment_progress_is_available_to_the_desktop_binary() {
        let args = serde_json::json!({"comparisonId":"bridge-test"});
        assert_eq!(
            eqs_core::engine::alignment_control("align_progress", &args).unwrap(),
            serde_json::Value::Null
        );
    }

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
