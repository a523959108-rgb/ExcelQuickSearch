//! Native capabilities stay in the desktop host. Paths for new files and
//! folders are always resolved by a native dialog, not by the WebView.
mod admin;
mod background;
mod npu;
mod office;
mod split;
mod update_lock;
mod updater;
use admin::Settings;
use eqs_core::{
    database, diagnostics,
    engine::{self, Res, Stats},
    output, parser,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        Mutex, RwLock,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_opener::OpenerExt;

#[derive(Default)]
struct Library {
    path: RwLock<Option<PathBuf>>,
    lease: Mutex<Option<fs::File>>,
    writing: Mutex<()>,
    settings: Mutex<Settings>,
    exports: Mutex<Vec<PathBuf>>,
    pending: Mutex<Option<PathBuf>>,
    generation: AtomicU64,
    watches: AtomicU64,
    dirty: AtomicBool,
    initial: AtomicBool,
    locking: AtomicBool,
    warning: Mutex<String>,
}
#[derive(Clone, Serialize)]
struct Progress<'a> {
    done: usize,
    total: usize,
    file: &'a str,
}
const BUSY: &str = "资料库正在执行操作，请稍后再试";
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
async fn worker<T: Send + 'static>(action: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(move || {
        let _task = update_lock::TASKS.enter()?;
        action()
    })
    .await
    .map_err(err)?
}
pub(super) fn with_update_lock<T>(app: &AppHandle, action: impl FnOnce() -> Res<T>) -> Res<T> {
    update_lock::TASKS.install(|| {
        if app.state::<Library>().locking.load(SeqCst) {
            return Err("资料库正在锁定，请稍后再安装更新".into());
        }
        action()
    })
}
fn with_db<T>(app: &AppHandle, write: bool, op: impl FnOnce(&Path) -> Res<T>) -> Res<T> {
    // Watcher sync and scheduled backup run outside worker().
    let _task = update_lock::TASKS.enter()?;
    let lib = app.state::<Library>();
    let _write = if write {
        Some(lib.writing.try_lock().map_err(|_| BUSY)?)
    } else {
        None
    };
    let db = lib.path.read().map_err(|_| BUSY)?;
    let path = db.as_deref().ok_or("请解锁资料库")?;
    if lib.locking.load(SeqCst) || !path.is_file() {
        return Err("资料库已锁定或不可用".into());
    }
    let result = op(path);
    if result.is_ok() && write {
        lib.dirty.store(true, SeqCst);
    }
    if lib.locking.load(SeqCst) {
        return Err("资料库已锁定".into());
    }
    result
}
fn select_path(mut path: PathBuf, ext: &str) -> Res<PathBuf> {
    if !path.is_absolute() || path.to_string_lossy().chars().skip(2).any(|c| c == ':') {
        return Err("请选择有效本地路径".into());
    }
    if path.extension().is_none() {
        path.set_extension(ext);
    }
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case(ext))
    {
        return Err(format!("请选择 .{ext} 文件"));
    }
    Ok(path)
}
fn save_as(app: &AppHandle, name: &str, ext: &str, dir: Option<&Path>) -> Res<Option<PathBuf>> {
    let safe = name.replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_");
    let mut d = app
        .dialog()
        .file()
        .set_title("保存新文件")
        .set_file_name(safe)
        .add_filter("文件", &[ext]);
    if let Some(folder) = dir {
        d = d.set_directory(folder);
    }
    let Some(f) = d.blocking_save_file() else {
        return Ok(None);
    };
    let p = select_path(f.into_path().map_err(err)?, ext)?;
    if p.try_exists().map_err(err)? {
        return Err("文件已存在，请另选新文件名。原件未覆盖".into());
    }
    Ok(Some(p))
}
fn folder(app: &AppHandle, title: &str) -> Res<Option<PathBuf>> {
    app.dialog()
        .file()
        .set_title(title)
        .blocking_pick_folder()
        .map(|f| f.into_path().map_err(err))
        .transpose()
}
fn progress(app: &AppHandle) -> impl Fn(usize, usize, &str) + '_ {
    move |done, total, file| {
        let _ = app.emit("scan-progress", Progress { done, total, file });
    }
}
#[tauri::command]
async fn scan(app: AppHandle, add: bool) -> Res<Option<Stats>> {
    worker(move || {
        let dir = if add {
            let Some(d) = folder(&app, "选择表格文件夹")? else {
                return Ok(None);
            };
            Some(d)
        } else {
            None
        };
        let out = with_db(&app, true, |db| {
            engine::sync(db, dir.as_deref(), progress(&app))
        })?;
        if add {
            app.state::<Library>().watches.fetch_add(1, SeqCst);
        }
        Ok(Some(out))
    })
    .await
}
#[tauri::command]
async fn stats(app: AppHandle) -> Res<Stats> {
    worker(move || with_db(&app, false, engine::stats)).await
}
#[tauri::command]
async fn remove_root(app: AppHandle, id: i64) -> Res<Stats> {
    worker(move || {
        let info = with_db(&app, true, |db| engine::remove(db, id))?;
        app.state::<Library>().watches.fetch_add(1, SeqCst);
        Ok(info)
    })
    .await
}
#[tauri::command]
async fn engine_cmd(app: AppHandle, op: String, mut args: Value) -> Res<Value> {
    if matches!(&*op, "align_progress" | "align_cancel") {
        return engine::align_progress::control(&op, &args);
    }
    if op == "cancel_screen" {
        engine::cancel_screen(&args);
        return Ok(Value::Null);
    }
    if op == "cancel" {
        engine::cancel_all();
        return Ok(Value::Null);
    }
    worker(move || {
        let lib = app.state::<Library>();
        let ver = lib.generation.load(SeqCst);
        if op == "relocate" {
            let Some(p) = folder(&app, "指定来源迁移后的根目录")? else {
                return Ok(Value::Null);
            };
            args["path"] = json!(p);
        }
        let serial = matches!(
            &*op,
            "retry" | "rebuild" | "relocate" | "toggle" | "keys" | "rules"
        );
        let out = with_db(&app, serial, |db| {
            if lib.generation.load(SeqCst) != ver {
                return Err("资料库已切换".into());
            }
            if op == "rebuild" {
                return Ok(json!(engine::rebuild(db, progress(&app))?));
            }
            engine::command(db, &op, args)
        })?;
        if matches!(&*op, "toggle" | "relocate") {
            lib.watches.fetch_add(1, SeqCst);
        }
        if matches!(
            &*op,
            "set" | "add" | "edit" | "reorder" | "delete" | "refresh"
        ) {
            lib.dirty.store(true, SeqCst);
        }
        Ok(out)
    })
    .await
}
#[tauri::command]
async fn parser_cmd(app: AppHandle, op: String, args: Value) -> Res<Value> {
    worker(move || with_db(&app, op == "save", |db| parser::command(db, &op, args))).await
}
#[tauri::command]
async fn open_source(
    app: AppHandle,
    id: i64,
    snapshot: bool,
    suite: Option<String>,
) -> Res<String> {
    worker(move || {
        with_db(&app, false, |db| {
            office::locate(&app, db, id, snapshot, suite)
        })
    })
    .await
}
#[tauri::command]
async fn export_book(app: AppHandle, request: Value) -> Res<Value> {
    worker(move || {
        let lib = app.state::<Library>();
        let ver = lib.generation.load(SeqCst);
        let ticket = output::export_ticket();
        let ext = match request["format"].as_str() {
            Some("csv") => "csv",
            Some("xlsx") => "xlsx",
            _ => return Err("请选择 XLSX 或 CSV".into()),
        };
        let default = format!("查询结果.{ext}");
        let name = request["fileName"].as_str().unwrap_or(&default);
        let Some(path) = save_as(&app, name, ext, None)? else {
            return Ok(Value::Null);
        };
        let parent = path.to_string_lossy().to_lowercase();
        let roots = with_db(&app, false, background::roots)?;
        let watched = roots.iter().any(|root| {
            parent.starts_with(&format!(
                "{}\\",
                root.to_string_lossy().trim_end_matches('\\').to_lowercase()
            ))
        });
        if watched
            && !app
                .dialog()
                .message("目标在监听范围内。继续导出会将此路径排除在自动索引之外。")
                .buttons(tauri_plugin_dialog::MessageDialogButtons::OkCancel)
                .blocking_show()
        {
            return Ok(Value::Null);
        }
        with_db(&app, true, |db| {
            if ver != lib.generation.load(SeqCst)
                || ticket != output::export_ticket()
                || background::roots(db)? != roots
            {
                return Err("资料库或工作区已变更，导出已取消".into());
            }
            if watched {
                engine::exclude(db, &path)?;
            }
            let n = diagnostics::measure("export", &[], || {
                output::export_with_ticket(db, &path, request, ticket)
            })?;
            let mut saved = lib.exports.lock().unwrap();
            saved.push(path.clone());
            if saved.len() > 24 {
                saved.remove(0);
            }
            Ok(json!({"path":path,"count":n}))
        })
    })
    .await
}
#[tauri::command]
async fn open_export(app: AppHandle, path: PathBuf, reveal: bool) -> Res<()> {
    worker(move || {
        if !app
            .state::<Library>()
            .exports
            .lock()
            .unwrap()
            .contains(&path)
            || !path.is_file()
        {
            return Err("导出文件不存在或已切换资料库".into());
        }
        if reveal {
            app.opener().reveal_item_in_dir(path).map_err(err)
        } else {
            app.opener()
                .open_path(path.to_string_lossy(), None::<&str>)
                .map_err(err)
        }
    })
    .await
}
#[tauri::command]
async fn copy_rows(
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    mode: String,
    include_header: bool,
) -> Res<()> {
    worker(move || {
        use clipboard_win::{raw, Clipboard};
        let (text, html) = output::clipboard(&headers, &rows, &mode, include_header)?;
        let _lock = (0..10)
            .find_map(|i| {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Clipboard::new().ok()
            })
            .ok_or("剪贴板被占用，请重试")?;
        raw::set_string(&text).map_err(|_| "无法写入剪贴板")?;
        if let Some(table) = html {
            let fmt = raw::register_format("HTML Format").ok_or("剪贴板仅写入纯文本")?;
            raw::set_html(fmt.get(), &table).map_err(|_| "剪贴板仅写入纯文本")?;
        }
        Ok(())
    })
    .await
}
fn show(app: &AppHandle, toggle: bool) {
    if let Some(w) = app.get_webview_window("main") {
        if toggle && w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) {
            let _ = w.hide();
        } else {
            let _ = w.unminimize();
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
}
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, event| {
                    if event.state() == ShortcutState::Pressed {
                        show(app, true)
                    }
                })
                .build(),
        )
        .manage(Library::default())
        .manage(split::SplitState::default())
        .setup(|app| {
            if let Ok(dir) = app.path().app_local_data_dir() {
                diagnostics::init(dir.join("diagnostics"));
            }
            use tauri::{
                menu::MenuBuilder,
                tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
            };
            let menu = MenuBuilder::new(app)
                .text("show", "显示工作台")
                .text("lock", "锁定资料库")
                .separator()
                .text("quit", "退出")
                .build()?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("ExcelQuickSearch Beta")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show(app, false),
                    "quit" => app.exit(0),
                    "lock" => {
                        let app = app.clone();
                        std::thread::spawn(move || admin::lock(&app));
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        }
                    ) {
                        show(tray.app_handle(), false)
                    }
                })
                .build(app)?;
            background::start(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.state::<Library>().settings.lock().unwrap().tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            admin::admin,
            npu::field_advice,
            updater::beta_update,
            split::split_op,
            split::split_pick,
            split::split_cancel,
            split::index_split_source,
            split::cancel_split_source,
            stats,
            scan,
            remove_root,
            engine_cmd,
            parser_cmd,
            open_source,
            export_book,
            open_export,
            copy_rows
        ])
        .run(tauri::generate_context!())
        .expect("Windows 桌面运行时无法启动");
}
