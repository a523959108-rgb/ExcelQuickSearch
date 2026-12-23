//! Native capabilities stay in the desktop host. The WebView never supplies file-system paths.
use eqs_core::{
    engine::{self, Hit, Page, Res, Stats},
    output,
};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, RwLock},
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

#[derive(Default)]
struct Library {
    path: RwLock<Option<PathBuf>>,
    writing: Mutex<()>,
}

#[derive(Serialize, Deserialize)]
struct Config {
    db_path: PathBuf,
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
    tauri::async_runtime::spawn_blocking(action)
        .await
        .map_err(err)?
}

fn config_path(app: &AppHandle) -> Res<PathBuf> {
    Ok(app
        .path()
        .app_local_data_dir()
        .map_err(err)?
        .join("bootstrap.json"))
}

fn check_local(path: &Path) -> Res<()> {
    let text = path.to_str().ok_or("文件名无法表示")?;
    if !path.is_absolute()
        || text.starts_with(r"\\")
        || text.starts_with("//")
        || text.chars().skip(2).any(|c| c == ':')
    {
        return Err("预览版请使用本机磁盘路径".into());
    }
    Ok(())
}

fn with_db<T>(app: &AppHandle, write: bool, op: impl FnOnce(&Path) -> Res<T>) -> Res<T> {
    let lib = app.state::<Library>();
    let _write = if write {
        Some(lib.writing.try_lock().map_err(|_| BUSY)?)
    } else {
        None
    };
    let db = lib.path.read().map_err(|_| BUSY)?;
    let path = db.as_deref().ok_or("请选择索引库")?;
    if !path.is_file() {
        return Err("索引库不可用，请重新选择".into());
    }
    op(path)
}

fn select_path(mut path: PathBuf, ext: &str) -> Res<PathBuf> {
    check_local(&path)?;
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

#[tauri::command]
async fn bootstrap(app: AppHandle) -> Res<Option<String>> {
    worker(move || {
        let cfg = config_path(&app)?;
        if !cfg.exists() {
            return Ok(None);
        }
        let Config { db_path } = serde_json::from_slice(&fs::read(cfg).map_err(err)?)
            .map_err(|_| "配置不可读，请重新选择索引库")?;
        check_local(&db_path)?;
        if !db_path.is_file() {
            return Err("上次的索引库已移动或暂不可用，请重新选择文件".into());
        }
        let lib = app.state::<Library>();
        let _write = lib.writing.try_lock().map_err(|_| BUSY)?;
        engine::init(&db_path)?;
        let name = db_path.display().to_string();
        *lib.path.write().map_err(|_| BUSY)? = Some(db_path);
        Ok(Some(name))
    })
    .await
}

#[tauri::command]
async fn choose_library(app: AppHandle, existing: bool) -> Res<Option<String>> {
    worker(move || {
        let dialog = app
            .dialog()
            .file()
            .add_filter("ExcelQuickSearch 索引库", &["db"]);
        let choice = if existing {
            dialog.set_title("打开已有索引库").blocking_pick_file()
        } else {
            dialog
                .set_title("新建本地索引库（未加密）")
                .set_file_name("eqs_index.db")
                .blocking_save_file()
        };
        let Some(file) = choice else { return Ok(None) };
        let path = select_path(file.into_path().map_err(err)?, "db")?;
        if existing && !path.is_file() {
            return Err("未找到所选索引库".into());
        }
        if !existing && path.try_exists().map_err(err)? {
            return Err("文件已存在，请改名新建，或选择“打开已有库”".into());
        }
        let lib = app.state::<Library>();
        let _write = lib.writing.try_lock().map_err(|_| BUSY)?;
        let mut current = lib.path.write().map_err(|_| BUSY)?;
        let cfg = config_path(&app)?;
        let dir = cfg.parent().ok_or("配置位置不可用")?;
        fs::create_dir_all(dir).map_err(err)?;
        engine::init(&path)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
        tmp.write_all(
            &serde_json::to_vec(&Config {
                db_path: path.clone(),
            })
            .map_err(err)?,
        )
        .map_err(err)?;
        tmp.as_file().sync_all().map_err(err)?;
        tmp.persist(&cfg).map_err(err)?;
        let name = path.display().to_string();
        *current = Some(path);
        Ok(Some(name))
    })
    .await
}

#[tauri::command]
async fn scan(app: AppHandle, add: bool) -> Res<Option<Stats>> {
    worker(move || {
        let dir = if add {
            let Some(file) = app
                .dialog()
                .file()
                .set_title("选择本机表格文件夹")
                .blocking_pick_folder()
            else {
                return Ok(None);
            };
            let path = file.into_path().map_err(err)?;
            check_local(&path)?;
            Some(path)
        } else {
            None
        };
        with_db(&app, true, |db| {
            engine::sync(db, dir.as_deref(), |done, total, file| {
                let _ = app.emit("scan-progress", Progress { done, total, file });
            })
            .map(Some)
        })
    })
    .await
}

#[tauri::command]
async fn stats(app: AppHandle) -> Res<Stats> {
    worker(move || with_db(&app, false, engine::stats)).await
}
#[tauri::command]
async fn remove_root(app: AppHandle, id: i64) -> Res<Stats> {
    worker(move || with_db(&app, true, |db| engine::remove(db, id))).await
}
#[tauri::command]
async fn search(app: AppHandle, query: String, offset: usize, limit: usize) -> Res<Page> {
    worker(move || {
        with_db(&app, false, |db| {
            engine::search(db, &query, offset, limit.clamp(1, 200))
        })
    })
    .await
}
#[tauri::command]
async fn pins(app: AppHandle) -> Res<Vec<Hit>> {
    worker(move || with_db(&app, false, engine::pins)).await
}
#[tauri::command]
async fn pin(app: AppHandle, row_ids: Vec<i64>) -> Res<()> {
    worker(move || {
        with_db(&app, true, |db| {
            for id in row_ids {
                engine::pin(db, id)?
            }
            Ok(())
        })
    })
    .await
}
#[tauri::command]
async fn unpin(app: AppHandle, pin_id: i64) -> Res<()> {
    worker(move || with_db(&app, true, |db| engine::unpin(db, pin_id))).await
}

#[tauri::command]
async fn open_source(app: AppHandle, id: i64, snapshot: bool) -> Res<()> {
    worker(move || {
        with_db(&app, false, |db| {
            let conn =
                Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(err)?;
            let sql = if snapshot {
                "SELECT file_path FROM snapshots WHERE kind='pin' AND id=?1"
            } else {
                "SELECT file_path FROM active_rows WHERE row_id=?1"
            };
            let file: String = conn
                .query_row(sql, [id], |r| r.get(0))
                .map_err(|_| "原记录已变更，请刷新查询")?;
            let path = Path::new(&file);
            check_local(path)?;
            let ext = path
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_lowercase();
            if !matches!(
                ext.as_str(),
                "xlsx" | "xls" | "xlsm" | "xlsb" | "ods" | "csv"
            ) || !path.is_file()
            {
                return Err("原表不可用或格式不受支持".into());
            }
            app.opener().open_path(file, None::<&str>).map_err(err)
        })
    })
    .await
}

#[tauri::command]
async fn export_rows(
    app: AppHandle,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    format: String,
) -> Res<Option<String>> {
    worker(move || {
        if !matches!(format.as_str(), "xlsx" | "csv") {
            return Err("不支持的导出格式".into());
        }
        let file = app
            .dialog()
            .file()
            .set_title("保存为新表格")
            .add_filter("表格", &[format.as_str()])
            .set_file_name(format!("查询结果.{format}"))
            .blocking_save_file();
        let Some(f) = file else { return Ok(None) };
        let path = select_path(f.into_path().map_err(err)?, &format)?;
        output::export(&path, &headers, &rows, &format)?;
        Ok(Some(path.display().to_string()))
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
        let _lock = Clipboard::new_attempts(10).map_err(|_| "剪贴板被占用，请重试")?;
        raw::set_string(&text).map_err(|_| "无法写入剪贴板")?;
        if let Some(table) = html {
            let fmt = raw::register_format("HTML Format").ok_or("剪贴板仅写入纯文本")?;
            raw::set_html(fmt.get(), &table).map_err(|_| "剪贴板仅写入纯文本")?;
        }
        Ok(())
    })
    .await
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Library::default())
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            choose_library,
            stats,
            scan,
            remove_root,
            search,
            pins,
            pin,
            unpin,
            open_source,
            export_rows,
            copy_rows
        ])
        .run(tauri::generate_context!())
        .expect("Windows 桌面运行时无法启动");
}
