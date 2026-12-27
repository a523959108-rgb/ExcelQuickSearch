//! An independent, short-lived DuckDB worker. No Library handle, SQL or search
//! rows cross this boundary. Picking a database for lookup never mounts it.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::Mutex,
};

type Reply<T> = Result<T, String>;
const BUSY: &str = "拆分库正在处理其他任务，完成后请重试";
const DENIED: &str = "请在数据拆分工作台重新选择文件或目录";
const BAD_REPLY: &str = "拆分组件返回异常，请检查安装包是否完整";

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Default)]
pub(super) struct SplitState {
    session: Mutex<Session>,
    control: Mutex<Control>,
    source_control: Mutex<Control>,
}

#[derive(Default)]
struct Session {
    mounted: Option<PathBuf>,
    // Spreadsheet and migration selections never survive application restart.
    files: Vec<PathBuf>,
    migration: Option<PathBuf>,
    copy_target: Option<PathBuf>,
}

#[derive(Default)]
struct Control {
    cancelled: bool,
    input: Option<ChildStdin>,
    active: Option<String>,
    early: VecDeque<String>,
}

impl Control {
    // A stop IPC can overtake the background worker, including while it
    // validates the database pick. Only the matching task may consume it.
    fn begin(&mut self, id: Option<String>) {
        self.active = id;
        self.cancelled = false;
        if let Some(id) = &self.active {
            if let Some(i) = self.early.iter().position(|s| s == id) {
                self.early.remove(i);
                self.cancelled = true;
            }
        }
    }

    fn cancel_task(&mut self, id: String) {
        if self.active.as_ref() == Some(&id) {
            self.cancel();
        } else if !self.early.contains(&id) {
            // Keep late signals isolated, even when another task is running.
            if self.early.len() == 32 {
                self.early.pop_front();
            }
            self.early.push_back(id);
        }
    }

    fn cancel(&mut self) {
        if !self.cancelled {
            self.cancelled = true;
            if let Some(input) = &mut self.input {
                let _ = input.write_all(b"cancel\n");
            }
        }
    }

    // Seal the read under the same mutex used by cancel_task. A stop that
    // wins this race must leave the old snapshot intact. Once sealed, late
    // requests for this task cannot cancel a later snapshot.
    fn finish_source_read(&mut self) -> Reply<()> {
        self.active = None;
        if self.cancelled {
            return Err("已取消读取拆分库，原快照未变".into());
        }
        Ok(())
    }
}

// Persist only fingerprints of paths selected through the native splitter
// dialogs. A query-only pick is not a write grant, even after restarting.
struct Access {
    dir: PathBuf,
    picks: BTreeSet<String>,
}
fn fingerprint(kind: &str, path: &Path) -> String {
    let mut hash = Sha256::new();
    hash.update(kind);
    hash.update([0]);
    hash.update(path.to_string_lossy().as_bytes());
    format!("{:x}", hash.finalize())
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Reply<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or(DENIED)?).map_err(err)?;
    tmp.write_all(bytes).map_err(err)?;
    tmp.as_file().sync_all().map_err(err)?;
    tmp.persist(path).map_err(err)?;
    Ok(())
}

impl Access {
    fn load(dir: &Path) -> Reply<Self> {
        fs::create_dir_all(dir).map_err(err)?;
        let file = dir.join("access.json");
        let picks = if file.try_exists().map_err(err)? {
            serde_json::from_slice(&fs::read(file).map_err(err)?)
                .map_err(|_| "拆分路径记录损坏，请检查 access.json")?
        } else {
            BTreeSet::new()
        };
        Ok(Self {
            dir: dir.into(),
            picks,
        })
    }
    fn grant(&mut self, kind: &str, path: &Path) -> Reply<()> {
        if self.picks.insert(fingerprint(kind, path)) {
            atomic_write(
                &self.dir.join("access.json"),
                &serde_json::to_vec(&self.picks).map_err(err)?,
            )?;
        }
        Ok(())
    }
    fn allows(&self, kind: &str, path: &Path) -> bool {
        let default = match kind {
            "db" => path == self.dir.join("splitter.duckdb"),
            "json" => {
                path == self.dir.join("customer_config.json")
                    || path == self.dir.join("regions.json")
            }
            "directory" => path == self.dir.join("output"),
            "folder" => path == self.dir,
            _ => false,
        };
        default || self.picks.contains(&fingerprint(kind, path))
    }
    fn record_delivery(&mut self, args: &Value, result: &Value) -> Reply<()> {
        // Only grant the opener access to the completed, direct child of
        // the selected output. This never authorises a new export location.
        let root = field_path(args, "output")?;
        let folder = field_path(result, "output")?;
        let manifest = field_path(result, "manifest")?;
        if !self.allows("directory", root)
            || folder.parent() != Some(root)
            || !folder
                .file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("交付-"))
            || manifest.parent() != Some(folder)
            || !manifest.is_file()
            || !extension_in(manifest, &["csv"])
            || folder.canonicalize().map_err(err)?.parent()
                != Some(root.canonicalize().map_err(err)?.as_path())
        {
            return Err(BAD_REPLY.into());
        }
        self.grant("folder", folder)
    }
    fn defaults(&self, resources: &Path) -> Reply<Value> {
        for name in ["customer_config.json", "regions.json"] {
            let file = self.dir.join(name);
            if !file.try_exists().map_err(err)? {
                atomic_write(&file, &fs::read(resources.join(name)).map_err(err)?)?;
            }
        }
        let output = self.dir.join("output");
        fs::create_dir_all(&output).map_err(err)?;
        let db = self.dir.join("splitter.duckdb");
        Ok(json!({
            "db":db, "exists": db.try_exists().map_err(err)?,
            "customerConfig":self.dir.join("customer_config.json"),
            "regionConfig":self.dir.join("regions.json"), "output":output
        }))
    }
}

fn field_path<'a>(args: &'a Value, key: &str) -> Reply<&'a Path> {
    let p = Path::new(args[key].as_str().ok_or(DENIED)?);
    if !p.is_absolute() {
        return Err(DENIED.into());
    }
    Ok(p)
}
fn extension_in(path: &Path, allowed: &[&str]) -> bool {
    path.extension()
        .is_some_and(|s| allowed.iter().any(|ext| s.eq_ignore_ascii_case(ext)))
}

impl Session {
    fn picked(&mut self, access: &mut Access, kind: &str, picked: &[PathBuf]) -> Reply<()> {
        if kind == "copy" {
            self.copy_target = None;
        }
        let Some(path) = picked.first() else {
            return Ok(());
        };
        if picked.iter().any(|p| !p.is_absolute()) {
            return Err(DENIED.into());
        }
        match kind {
            "files"
                if picked
                    .iter()
                    .all(|p| extension_in(p, &["xlsx", "xlsm"]) && p.is_file()) =>
            {
                self.files = picked.to_vec()
            }
            "migrate" if extension_in(path, &["db", "sqlite", "sqlite3"]) && path.is_file() => {
                self.migration = Some(path.clone())
            }
            "copy" if extension_in(path, &["duckdb"]) => {
                if path.try_exists().map_err(err)? || self.mounted.as_deref() == Some(path) {
                    return Err("请选择新的副本文件名，已有文件不会被覆盖".into());
                }
                self.copy_target = Some(path.clone());
            }
            "new" | "open" | "lookup" if extension_in(path, &["duckdb"]) => {
                access.grant(if kind == "lookup" { "lookup" } else { "db" }, path)?;
                access.grant("folder", path.parent().ok_or(DENIED)?)?;
            }
            "json" if extension_in(path, &["json"]) && path.is_file() => {
                access.grant("json", path)?;
                access.grant("folder", path.parent().ok_or(DENIED)?)?;
            }
            "directory" if path.is_dir() => access.grant("directory", path)?,
            _ => return Err(DENIED.into()),
        }
        Ok(())
    }
    fn mounted(&mut self, path: &Path) {
        if self.mounted.as_deref() != Some(path) {
            self.files.clear();
            self.migration = None;
            self.copy_target = None;
            self.mounted = Some(path.to_owned());
        }
    }
    fn check(&self, access: &Access, op: &str, args: &Value) -> Reply<()> {
        let allowed: &[&str] = match op {
            "create" | "info" | "checkpoint" => &["db"],
            "import" | "import_preview" => &["db", "files"],
            "import_checked" => &["db", "files", "stamp"],
            "migrate" | "compact_copy" => &["db", "path"],
            "lookup" => &["db", "q", "field", "offset", "limit"],
            "config" => &["customerConfig", "regionConfig"],
            "preview" | "export" => &[
                "db",
                "selected",
                "customer",
                "region",
                "regionConfig",
                "start",
                "end",
                "names",
                "output",
                "separate",
                "fieldKeys",
                "stamp",
            ],
            _ => return Err("未知的拆分操作".into()),
        };
        if args
            .as_object()
            .ok_or(DENIED)?
            .keys()
            .any(|k| !allowed.contains(&k.as_str()))
        {
            return Err("拆分任务包含无关参数，请重新选择".into());
        }
        if matches!(op, "config" | "preview" | "export") {
            if !access.allows("json", field_path(args, "regionConfig")?) {
                return Err(DENIED.into());
            }
            if op == "config" {
                if !access.allows("json", field_path(args, "customerConfig")?) {
                    return Err(DENIED.into());
                }
                return Ok(());
            }
            if !access.allows("directory", field_path(args, "output")?) {
                return Err(DENIED.into());
            }
            if args.get("separate").is_some_and(|v| !v.is_boolean()) {
                return Err("请重新选择交付目录方式".into());
            }
            if args.get("fieldKeys").is_some_and(|v| !v.is_boolean()) {
                return Err("请重新确认拆分列".into());
            }
        }
        let db = field_path(args, "db")?;
        let lookup = op == "lookup" && access.allows("lookup", db);
        if !lookup && !access.allows("db", db) {
            return Err("请重新选择拆分库，临时查询无写入权限".into());
        }
        if !matches!(op, "create" | "info" | "lookup") && self.mounted.as_deref() != Some(db) {
            return Err("拆分库已切换，请重新打开目标库".into());
        }
        match op {
            "import" | "import_preview" | "import_checked" => {
                if op == "import_checked"
                    && !args["stamp"]
                        .as_str()
                        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    return Err("请重新预检后再导入".into());
                }
                let input: Vec<PathBuf> =
                    serde_json::from_value(args["files"].clone()).map_err(err)?;
                let mut seen = BTreeSet::new();
                if input.is_empty()
                    || !input.iter().all(|p| {
                        self.files.contains(p) && seen.insert(p.to_string_lossy().to_lowercase())
                    })
                {
                    return Err(
                        "请在拆分工作台重新选择本批 Excel，不能混入其他文件或重复导入".into(),
                    );
                }
            }
            "migrate" if self.migration.as_deref() != Some(field_path(args, "path")?) => {
                return Err("请重新选择旧版拆分数据库".into())
            }
            "compact_copy" => {
                let target = field_path(args, "path")?;
                if self.copy_target.as_deref() != Some(target)
                    || target == db
                    || target.try_exists().map_err(err)?
                {
                    return Err("请为低内存副本重新选择一个新文件".into());
                }
            }
            _ => {}
        }
        Ok(())
    }
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        // Also cover broken pipes, malformed frames and early returns.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn call(
    command: Command,
    control: &Mutex<Control>,
    op: &str,
    args: &Value,
    progress: impl Fn(&str),
) -> Reply<Value> {
    if control.lock().map_err(|_| BUSY)?.cancelled {
        return Err("任务已停止。尚未开始执行。".into());
    }
    let mut out = call_stream(command, control, op, args, progress, &mut |_| {
        Err(BAD_REPLY.into())
    })?;
    // A successful import reply means COMMIT succeeded. A late click must
    // not turn that success into a rollback message in the renderer.
    if matches!(op, "import" | "import_checked" | "migrate")
        && out.is_object()
        && control.lock().map_err(|_| BUSY)?.cancelled
    {
        out["lateCancel"] = true.into();
    }
    Ok(out)
}

fn call_stream(
    mut command: Command,
    control: &Mutex<Control>,
    op: &str,
    args: &Value,
    progress: impl Fn(&str),
    accept: &mut dyn FnMut(Value) -> Reply<()>,
) -> Reply<Value> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = ChildGuard(
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("无法启动拆分组件，请检查安装包是否完整。{e}"))?,
    );
    let mut input = child.0.stdin.take().ok_or(BAD_REPLY)?;
    let mut payload = serde_json::to_vec(&json!({"op":op,"args":args})).map_err(err)?;
    payload.push(b'\n');
    {
        let mut state = control.lock().map_err(|_| BUSY)?;
        if !matches!(op, "query_source") && state.cancelled {
            return Err("任务已停止。尚未开始执行。".into());
        }
        input.write_all(&payload).map_err(err)?;
        if state.cancelled {
            let _ = input.write_all(b"cancel\n");
        }
        state.input = Some(input);
    }
    let response = (|| {
        let output = child.0.stdout.take().ok_or(BAD_REPLY)?;
        let mut result = None;
        let mut reader = BufReader::new(output);
        let mut line = String::new();
        let mut rejected = None;
        let streaming = op == "query_source";
        loop {
            line.clear();
            // Bound the snapshot protocol but keep legacy lookup/export responses intact.
            let size = if streaming {
                (&mut reader).take(2 * 1024 * 1024 + 3).read_line(&mut line)
            } else {
                reader.read_line(&mut line)
            }
            .map_err(err)?;
            if size == 0 {
                break;
            }
            if streaming {
                if size > 2 * 1024 * 1024 + 2 {
                    return Err(BAD_REPLY.to_string());
                }
                // Let the read-only worker close and clean its scratch directory on
                // normal cancellation and on a rejected chunk (e.g. disk full).
                if control.lock().map_err(|_| BUSY)?.cancelled {
                    continue;
                }
            }
            let frame: Value = serde_json::from_str(&line).map_err(|_| BAD_REPLY)?;
            if result.is_some() || frame.as_object().is_none_or(|map| map.len() != 1) {
                return Err(BAD_REPLY.to_string());
            }
            if streaming && (frame.get("source").is_some() || frame.get("chunk").is_some()) {
                if let Err(e) = accept(frame) {
                    rejected = Some(e);
                    control.lock().map_err(|_| BUSY)?.cancel();
                }
            } else if let Some(text) = frame["progress"].as_str() {
                progress(text);
            } else if let Some(error) = frame["error"].as_str() {
                result = Some(Err(error.to_string()));
            } else if let Some(data) = frame.get("result") {
                result = Some(Ok(data.clone()));
            } else {
                return Err(BAD_REPLY.to_string());
            }
        }
        let status = child.0.wait().map_err(err)?;
        if let Some(e) = rejected {
            return Err(e);
        }
        if streaming && control.lock().map_err(|_| BUSY)?.cancelled {
            return Err("已取消读取拆分库，原快照未变".into());
        }
        match result {
            Some(Err(msg)) => Err(msg),
            Some(Ok(data)) if status.success() => Ok(data),
            _ => Err(format!("拆分组件已退出 ({status})，请检查安装包或运行库。")),
        }
    })();
    control.lock().map_err(|_| BUSY)?.input.take();
    response
}

// This command can only read a native pick or the default splitter database.
// It cannot mount it, convey a file list, execute SQL or grant write access.
fn check_source(access: &Access, db: &Path) -> Reply<()> {
    if !db.is_absolute()
        || !extension_in(db, &["duckdb"])
        || !(access.allows("lookup", db) || access.allows("db", db))
    {
        return Err("请在快速查询中重新选择要只读联查的拆分库".into());
    }
    if !db.is_file() {
        return Err("找不到拆分库，请检查文件位置。已有快照仍可查询".into());
    }
    Ok(())
}

fn read_query_source(
    command: Command,
    control: &Mutex<Control>,
    path: &Path,
    accept: &mut dyn FnMut(Value) -> Reply<()>,
) -> Reply<usize> {
    let result = call_stream(
        command,
        control,
        "query_source",
        &json!({"db":path}),
        |_| {},
        accept,
    )?;
    usize::try_from(result["rows"].as_u64().ok_or(BAD_REPLY)?).map_err(err)
}

#[cfg(windows)]
use tauri::{AppHandle, Emitter, Manager};
#[cfg(windows)]
use tauri_plugin_dialog::DialogExt;
#[cfg(windows)]
use tauri_plugin_opener::OpenerExt;

#[cfg(windows)]
fn data_dir(app: &AppHandle) -> Reply<PathBuf> {
    let exe = std::env::current_exe().map_err(err)?;
    let dir = exe.parent().ok_or(DENIED)?;
    Ok(if dir.join("portable.flag").is_file() {
        dir.join("data").join("splitter")
    } else {
        app.path()
            .app_local_data_dir()
            .map_err(err)?
            .join("splitter")
    })
}

#[cfg(windows)]
#[tauri::command]
pub(super) async fn split_pick(app: AppHandle, kind: String) -> Reply<Vec<PathBuf>> {
    super::worker(move || {
        let state = app.state::<SplitState>();
        let mut session = state.session.try_lock().map_err(|_| BUSY)?;
        let mut access = Access::load(&data_dir(&app)?)?;
        let picked = match kind.as_str() {
            "new" => super::save_as(&app, "splitter.duckdb", "duckdb", Some(&access.dir))?
                .into_iter()
                .collect(),
            "copy" => super::save_as(&app, "splitter-lowmem.duckdb", "duckdb", Some(&access.dir))?
                .into_iter()
                .collect(),
            "directory" => super::folder(&app, "选择客户拆分输出目录")?
                .into_iter()
                .collect(),
            "files" => app
                .dialog()
                .file()
                .set_title("选择本批正式导入的 Excel，同日数据请一次选齐")
                .add_filter("Excel 工作簿", &["xlsx", "xlsm"])
                .blocking_pick_files()
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.into_path().map_err(err))
                .collect::<Reply<Vec<_>>>()?,
            _ => {
                let (title, extensions): (&str, &[&str]) = match kind.as_str() {
                    "open" => ("打开正式拆分库", &["duckdb"]),
                    "lookup" => ("选择只读拆分库", &["duckdb"]),
                    "json" => ("选择客户或分区配置", &["json"]),
                    "migrate" => ("选择旧版拆分 SQLite 库", &["sqlite3", "sqlite", "db"]),
                    _ => return Err(DENIED.into()),
                };
                app.dialog()
                    .file()
                    .set_title(title)
                    .add_filter("文件", extensions)
                    .blocking_pick_file()
                    .map(|p| p.into_path().map_err(err))
                    .transpose()?
                    .into_iter()
                    .collect()
            }
        };
        session.picked(&mut access, &kind, &picked)?;
        Ok(picked)
    })
    .await
}

#[cfg(windows)]
#[tauri::command]
pub(super) async fn split_cancel(app: AppHandle, task_id: String) -> Reply<()> {
    let state = app.state::<SplitState>();
    if task_id.is_empty() || task_id.len() > 64 {
        return Err("停止请求未指定有效任务".into());
    }
    state.control.lock().map_err(|_| BUSY)?.cancel_task(task_id);
    Ok(())
}

#[cfg(windows)]
#[tauri::command]
pub(super) async fn cancel_split_source(app: AppHandle, task_id: String) -> Reply<()> {
    let state = app.state::<SplitState>();
    if task_id.is_empty() || task_id.len() > 64 {
        return Err("停止请求未指定有效任务".into());
    }
    state
        .source_control
        .lock()
        .map_err(|_| BUSY)?
        .cancel_task(task_id);
    Ok(())
}

#[cfg(windows)]
#[tauri::command]
pub(super) async fn index_split_source(
    app: AppHandle,
    db: PathBuf,
    db_id: String,
    task_id: String,
) -> Reply<eqs_core::engine::Stats> {
    super::worker(move || {
        let state = app.state::<SplitState>();
        let _session = state.session.try_lock().map_err(|_| BUSY)?;
        if task_id.is_empty() || task_id.len() > 64 {
            return Err("请重新开始快照任务".into());
        }
        {
            let mut control = state.source_control.lock().map_err(|_| BUSY)?;
            control.begin(Some(task_id.clone()));
            if control.cancelled {
                return Err("已取消读取拆分库，原快照未变".into());
            }
        }
        check_source(&Access::load(&data_dir(&app)?)?, &db)?;
        let resources = app.path().resource_dir().map_err(err)?.join("splitter");
        let mut command = Command::new(resources.join("eqs-split.exe"));
        command.current_dir(&resources);
        super::with_db(&app, true, |library| {
            let last = std::cell::Cell::new(std::time::Instant::now());
            eqs_core::engine::index_split_source(
                library,
                &db_id,
                &db,
                |accept| {
                    let total = read_query_source(command, &state.source_control, &db, accept)?;
                    state
                        .source_control
                        .lock()
                        .map_err(|_| BUSY)?
                        .finish_source_read()?;
                    let _ = app.emit(
                        "split-source-progress",
                        json!({"taskId":task_id,"done":total,"total":total,"finishing":true}),
                    );
                    Ok(total)
                },
                |done, total| {
                    if done == 0 || done == total || last.get().elapsed().as_millis() >= 200 {
                        last.set(std::time::Instant::now());
                        let _ = app.emit(
                            "split-source-progress",
                            json!({"taskId":task_id,"done":done,"total":total}),
                        );
                    }
                },
            )
        })
    })
    .await
}

#[cfg(windows)]
#[tauri::command]
pub(super) async fn split_op(
    app: AppHandle,
    op: String,
    args: Value,
    task_id: Option<String>,
) -> Reply<Value> {
    super::worker(move || {
        let state = app.state::<SplitState>();
        let mut session = state.session.try_lock().map_err(|_| BUSY)?;
        let mut access = Access::load(&data_dir(&app)?)?;
        let resources = app.path().resource_dir().map_err(err)?.join("splitter");
        if op == "defaults" {
            return access.defaults(&resources);
        }
        if op == "folder" {
            let path = field_path(&args, "path")?;
            if !path.is_dir()
                || !(access.allows("directory", path) || access.allows("folder", path))
            {
                return Err("请先选择有效的拆分目录".into());
            }
            app.opener()
                .open_path(path.to_string_lossy(), None::<&str>)
                .map_err(err)?;
            return Ok(Value::Null);
        }
        session.check(&access, &op, &args)?;
        state.control.lock().map_err(|_| BUSY)?.begin(task_id);
        if op == "compact_copy" {
            session.copy_target = None;
        }
        let mut command = Command::new(resources.join("eqs-split.exe"));
        command.current_dir(&resources);
        let mut out = call(command, &state.control, &op, &args, |message| {
            let _ = app.emit("split-progress", message);
        })?;
        match op.as_str() {
            "create" | "info" => session.mounted(field_path(&args, "db")?),
            "compact_copy" => {
                let path = field_path(&args, "path")?;
                session
                    .picked(&mut access, "open", &[path.to_owned()])
                    .map_err(|e| {
                        format!("副本已保存，未能记住路径。请从「打开库」选择副本。{e}")
                    })?;
            }
            "migrate" | "import" | "import_checked" => {
                session.migration = None;
                session.files.clear();
            }
            "export" if args["separate"] == true => {
                if let Err(reason) = access.record_delivery(&args, &out) {
                    // Publication already succeeded. Keep the manifest and
                    // history entry even if saving opener permissions failed.
                    out["folderWarning"] = json!(format!(
                        "已导出，但无法记录目录权限。请按清单路径手动打开。{reason}"
                    ));
                }
            }
            _ => {}
        }
        Ok(out)
    })
    .await
}

#[cfg(test)]
mod scale;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_picks_never_grant_import_or_change_split_db() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let custom = root.join("正式业务库.duckdb");
        let other = root.join("只看.duckdb");
        let file = root.join("本批.xlsx");
        let extra = root.join("临时查询.xlsx");
        let mut access = Access::load(root).unwrap();
        let state = SplitState::default();
        let mut session = state.session.lock().unwrap();
        assert!(state.session.try_lock().is_err());
        assert!(state.control.try_lock().is_ok());
        assert!(state.source_control.try_lock().is_ok());
        for path in [&custom, &other, &file, &extra] {
            fs::write(path, []).unwrap();
        }
        session
            .picked(&mut access, "open", std::slice::from_ref(&custom))
            .unwrap();
        session.mounted(&custom);
        session
            .picked(&mut access, "files", std::slice::from_ref(&file))
            .unwrap();
        session.picked(&mut access, "files", &[]).unwrap();
        session
            .picked(&mut access, "lookup", std::slice::from_ref(&other))
            .unwrap();
        let access = Access::load(root).unwrap();
        assert!(check_source(&access, &file).is_err());
        assert!(check_source(&access, &root.join("未选.duckdb")).is_err());
        for db in [&custom, &other] {
            check_source(&access, db).unwrap();
            assert!(session
                .check(&access, "query_source", &json!({"db":db}))
                .is_err());
            session
                .check(
                    &access,
                    "lookup",
                    &json!({"db":db,"field":"","q":"同名客户","offset":0,"limit":20}),
                )
                .unwrap();
        }
        assert!(session
            .check(&access, "info", &json!({"db":other}))
            .is_err());
        let ok = json!({"db":custom,"files":[file]});
        let stamp = "a".repeat(64);
        let checked = json!({"db":custom,"files":[file],"stamp":stamp});
        session.check(&access, "import", &ok).unwrap();
        session.check(&access, "import_preview", &ok).unwrap();
        session.check(&access, "import_checked", &checked).unwrap();
        assert!(session.check(&access, "import_checked", &ok).is_err());
        assert!(session.check(&access, "import_preview", &checked).is_err());
        for input in [
            json!({"db":custom,"files":[file, extra]}),
            json!({"db":custom,"files":[file, file]}),
            json!({"db":custom,"files":[file],"rows":[]}),
            json!({"db":other,"files":[file]}),
        ] {
            assert!(session.check(&access, "import", &input).is_err());
            assert!(session.check(&access, "import_preview", &input).is_err());
            let mut input = input;
            input["stamp"] = json!(stamp);
            assert!(session.check(&access, "import_checked", &input).is_err());
        }
        assert!(session
            .check(
                &access,
                "export",
                &json!({
                    "db":custom, "files":[extra], "regionConfig":root.join("regions.json"),
                    "output":root.join("output"),
                })
            )
            .is_err());
        session.mounted(&root.join("splitter.duckdb"));
        session.mounted(&custom);
        assert!(session.check(&access, "import", &ok).is_err());
        assert!(session.check(&access, "import_preview", &ok).is_err());
        assert!(session.check(&access, "import_checked", &checked).is_err());
    }

    #[test]
    fn compact_copy_requires_the_mounted_library_and_a_fresh_explicit_target() -> Reply<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let root = tmp.path();
        let mut access = Access::load(root)?;
        let mut session = Session::default();
        let source = root.join("原库.duckdb");
        let lookup = root.join("仅查询.duckdb");
        let other = root.join("未选择.duckdb");
        let target = root.join("副本.duckdb");
        let args = json!({"db":source,"path":target});
        let test = |s: &Session, a: &Access, arg: &Value| s.check(a, "compact_copy", arg);
        fs::write(&source, []).map_err(err)?;
        fs::write(&lookup, []).map_err(err)?;
        session.picked(&mut access, "open", std::slice::from_ref(&source))?;
        session.picked(&mut access, "lookup", std::slice::from_ref(&lookup))?;
        session.mounted(&source);
        assert!(test(&session, &access, &args).is_err());
        assert!(session
            .picked(&mut access, "copy", std::slice::from_ref(&source))
            .is_err());
        session.picked(&mut access, "copy", std::slice::from_ref(&target))?;
        test(&session, &access, &args)?;
        assert!(!access.allows("db", &target));
        assert!(test(&session, &access, &json!({"db":lookup,"path":target})).is_err());
        assert!(test(&session, &access, &json!({"db":source,"path":other})).is_err());
        session.picked(&mut access, "copy", &[])?;
        assert!(test(&session, &access, &args).is_err());
        session.picked(&mut access, "copy", std::slice::from_ref(&target))?;
        session.mounted(&root.join("splitter.duckdb"));
        session.mounted(&source);
        assert!(test(&session, &access, &args).is_err());
        session.picked(&mut access, "copy", std::slice::from_ref(&target))?;
        fs::write(&target, b"occupied").map_err(err)?;
        assert!(test(&session, &access, &args).is_err());
        Ok(())
    }

    #[test]
    fn completed_delivery_only_grants_exact_child_open_permission() -> Reply<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let root = tmp.path();
        let mut access = Access::load(root)?;
        let db = root.join("splitter.duckdb");
        let mut session = Session::default();
        session.mounted(&db);
        let output = root.join("output");
        let args = json!({"db":db,"regionConfig":root.join("regions.json"),
            "output":output,"separate":true});
        session.check(&access, "preview", &args)?;
        session.check(&access, "export", &args)?;
        let mut bad = args.clone();
        bad["separate"] = json!("other");
        assert!(session.check(&access, "export", &bad).is_err());
        let folder = output.join("交付-20261220-123456-abcd0123");
        let manifest = folder.join("导出清单.csv");
        fs::create_dir_all(&folder).map_err(err)?;
        let good = json!({"output":folder,"manifest":manifest});
        assert!(access.record_delivery(&args, &good).is_err());
        fs::write(&manifest, []).map_err(err)?;
        for other in [
            root.join("交付-其他"),
            output.join("无关目录"),
            folder.join("交付-嵌套"),
        ] {
            fs::create_dir_all(&other).map_err(err)?;
            let csv = other.join("导出清单.csv");
            fs::write(&csv, []).map_err(err)?;
            assert!(access
                .record_delivery(&args, &json!({"output":other,"manifest":csv}))
                .is_err());
            assert!(!access.allows("folder", &other));
        }
        access.record_delivery(&args, &good)?;
        let saved = Access::load(root)?;
        assert!(saved.allows("folder", &folder));
        assert!(!saved.allows("directory", &folder));
        Ok(())
    }

    #[test]
    fn first_use_never_overwrites_existing_files() {
        let root = tempfile::tempdir().unwrap();
        let access = Access::load(root.path()).unwrap();
        let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../splitter");
        let defaults = access.defaults(&resources).unwrap();
        assert_eq!(defaults["exists"], false);
        let config = field_path(&defaults, "regionConfig").unwrap();
        let db = field_path(&defaults, "db").unwrap();
        fs::write(config, b"custom").unwrap();
        fs::write(db, b"existing").unwrap();
        assert_eq!(access.defaults(&resources).unwrap()["exists"], true);
        assert_eq!(fs::read(config).unwrap(), b"custom");
        assert_eq!(fs::read(db).unwrap(), b"existing");
    }

    #[test]
    fn worker_ndjson_handles_utf8_and_cancellation() {
        fn mock(source: &str) -> Command {
            let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
            command.args(["-X", "utf8", "-c", source]);
            command
        }
        let control = Mutex::new(Control::default());
        let out = call(
            mock(
                r#"
import json, sys
data = json.loads(sys.stdin.buffer.readline())
assert data["args"]["q"] == "机会点"
print('{"progress":"正在读取"}',flush=True)
if sys.stdin.buffer.readline() == b'cancel\n':
    print('{"result":"已停止"}',flush=True)
"#,
            ),
            &control,
            "lookup",
            &json!({"q":"机会点"}),
            |msg| {
                assert_eq!(msg, "正在读取");
                control.lock().unwrap().cancel();
            },
        )
        .unwrap();
        assert_eq!(out, "已停止");
        assert!(control.lock().unwrap().input.is_none());
        control.lock().unwrap().begin(None);
        assert_eq!(
            call(
                mock(r#"print('{"error":"读取失败"}')"#),
                &control,
                "info",
                &json!({}),
                |_| {}
            )
            .unwrap_err(),
            "读取失败"
        );
        assert!(call(
            mock(r#"print('{"result":1}\n{"result":2}')"#),
            &control,
            "info",
            &json!({}),
            |_| {}
        )
        .is_err());
    }

    pub(super) fn worker_command(resources: &Path) -> Command {
        let mut command = if cfg!(windows) {
            Command::new(resources.join("eqs-split.exe"))
        } else {
            let mut cmd = Command::new(std::env::var_os("EQS_SPLIT_PYTHON").unwrap());
            cmd.arg(resources.join("worker.py"));
            cmd
        };
        command.current_dir(resources);
        command
    }

    #[test]
    fn snapshot_cancellation_is_scoped_from_start_through_the_final_read() {
        let mut state = Control::default();
        state.cancel_task("early".into());
        state.begin(Some("early".into()));
        assert!(state.cancelled);
        assert!(state.finish_source_read().is_err());
        state.begin(Some("in-flight".into()));
        state.cancel_task("in-flight".into());
        assert!(state.finish_source_read().is_err());
        state.begin(Some("sealed".into()));
        state.finish_source_read().unwrap();
        state.cancel_task("sealed".into());
        state.begin(Some("next".into()));
        state.cancel_task("sealed".into());
        state.finish_source_read().unwrap();
    }

    #[test]
    fn s08_an_early_or_stale_stop_only_affects_its_own_job() {
        let control = Mutex::new(Control::default());
        for (early, id) in [(true, "early"), (false, "starting")] {
            {
                let mut state = control.lock().unwrap();
                if early {
                    state.cancel_task(id.to_owned());
                }
                state.begin(Some(id.to_owned()));
                if !early {
                    state.cancel_task(id.to_owned());
                }
            }
            let result = call(
                Command::new("must-not-spawn"),
                &control,
                "import_checked",
                &json!({}),
                |_| {},
            );
            assert!(result.unwrap_err().contains("尚未开始"));
        }
        let mut state = control.lock().unwrap();
        state.begin(Some("next".into()));
        state.cancel_task("starting".into());
        assert!(!state.cancelled);
        state.cancel_task("next".into());
        assert!(state.cancelled);
    }

    #[test]
    #[cfg_attr(
        not(windows),
        ignore = "set EQS_SPLIT_PYTHON to the interpreter with splitter dependencies"
    )]
    fn s08_s09_worker_stop_matches_reopened_same_day_batch() -> Reply<()> {
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let resources = project.join(if cfg!(windows) {
            "splitter-runtime"
        } else {
            "../splitter"
        });
        let tmp = tempfile::tempdir().map_err(err)?;
        let book = |name: &str, rows: u32| -> Reply<PathBuf> {
            let path = tmp.path().join(name);
            let mut wb = rust_xlsxwriter::Workbook::new();
            let sheet = wb.add_worksheet();
            sheet
                .write_row(0, 0, ["年", "月", "日", "客户名称", "合同号", "金额"])
                .map_err(err)?;
            for i in 1..=rows {
                sheet
                    .write_row(i, 0, ["2026", "01", "01", "甲", &format!("单-{i}"), "100"])
                    .map_err(err)?;
            }
            wb.save(&path).map_err(err)?;
            Ok(path)
        };
        let old = book("旧.xlsx", 1)?;
        let new = book("新.xlsx", 2500)?;
        let db = tmp.path().join("正式库.duckdb");
        let control = Mutex::new(Control::default());
        let run = |op: &str, args: Value| {
            control.lock().unwrap().begin(None);
            call(worker_command(&resources), &control, op, &args, |_| {})
        };
        run("create", json!({"db":db}))?;
        for timing in ["before", "during", "after", "none"] {
            assert_eq!(run("import", json!({"db":db,"files":[old]}))?["rows"], 1);
            let mut payload = json!({"db":db,"files":[new]});
            let pre = run("import_preview", payload.clone())?;
            payload["stamp"] = pre["stamp"].clone();
            let cancel = || control.lock().unwrap().cancel_task(timing.to_string());
            if timing == "before" {
                cancel();
            }
            control.lock().unwrap().begin(Some(timing.into()));
            let result = call(
                worker_command(&resources),
                &control,
                "import_checked",
                &payload,
                |msg| {
                    if timing == "during" || timing == "after" && msg.contains("本批无有效日期")
                    {
                        cancel();
                    }
                },
            );
            let reopened = run("info", json!({"db":db}))?;
            if matches!(timing, "before" | "during") {
                assert!(result.unwrap_err().contains("停止"), "{timing}");
                assert_eq!(reopened["rows"], 1, "{timing}");
            } else {
                let data = result?;
                assert_eq!(data["lateCancel"] == true, timing == "after", "{timing}");
                assert_eq!(reopened["rows"], 2500, "{timing}");
                assert_eq!(data["batches"], reopened["batches"]);
            }
        }
        Ok(())
    }

    #[test]
    #[cfg_attr(
        not(windows),
        ignore = "set EQS_SPLIT_PYTHON to the interpreter with splitter dependencies"
    )]
    fn query_source_links_both_directions_without_mutating_splitter() -> Reply<()> {
        use eqs_core::{engine, parser};
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let resources = project.join(if cfg!(windows) {
            "splitter-runtime"
        } else {
            "../splitter"
        });
        let samples = project
            .join("../samples/09_双工作台隔离")
            .canonicalize()
            .map_err(err)?;
        let tmp = tempfile::tempdir().map_err(err)?;
        let db = tmp.path().join("查询.db");
        let source = tmp.path().join("正式 业务.duckdb");
        let state = SplitState::default();
        let worker = |op: &str, args: Value| {
            call(
                worker_command(&resources),
                &state.control,
                op,
                &args,
                |_| {},
            )
        };
        worker("create", json!({"db":source}))?;
        let formal = samples.join("正式拆分/正式拆分.xlsx");
        let import = |file: &Path| worker("import", json!({"db":source,"files":[file]}));
        assert_eq!(import(&formal)?["rows"], 2);
        let before = fs::read(&source).map_err(err)?;
        let stamp = || fs::metadata(&source).and_then(|v| v.modified()).unwrap();
        let before_stamp = stamp();
        engine::init(&db)?;
        assert_eq!(
            engine::sync(&db, Some(&samples.join("仅查询")), |_, _, _| {})?.rows,
            1
        );
        let db_id = engine::command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let refresh = |stop: bool| {
            *state.source_control.lock().unwrap() = Control::default();
            engine::index_split_source(
                &db,
                &db_id,
                &source,
                |accept| {
                    read_query_source(
                        worker_command(&resources),
                        &state.source_control,
                        &source,
                        accept,
                    )
                },
                |done, _| {
                    if stop && done > 0 {
                        state.source_control.lock().unwrap().cancel()
                    }
                },
            )
        };
        let result = refresh(false)?;
        assert_eq!(result.rows, 3);
        let split_id = result.roots.iter().find(|s| s.split_source).unwrap().id;
        let catalog = engine::command(&db, "catalog", json!({}))?;
        assert_eq!(catalog.as_array().unwrap().len(), 2);
        assert_eq!(catalog[1]["splitSource"], true);
        let editor = parser::command(&db, "files", json!({}))?;
        assert_eq!(editor.as_array().unwrap().len(), 1);
        assert!(parser::command(&db, "preview", json!({"path":catalog[1]["path"]})).is_err());
        for (left, right) in [(&catalog[0], &catalog[1]), (&catalog[1], &catalog[0])] {
            let found = engine::command(
                &db,
                "search",
                json!({"linkedCell":{"source":left,
                "column":"客户名称","value":"示例青禾科技","matchMode":"exact"}}),
            )?;
            assert_eq!(found["total"], 1);
            assert_eq!(found["items"][0]["fileId"], right["fileId"]);
            let mut args = json!({"source":left,"target":right});
            args["source"]["column"] = "客户名称".into();
            args["target"]["column"] = "客户名称".into();
            let compared = engine::command(&db, "align", args)?;
            assert_eq!(compared["one"], 1);
            assert_eq!(
                compared["items"].as_array().unwrap().len() as u64,
                left["rows"].as_u64().unwrap()
            );
        }
        let search = |q: &str| engine::search(&db, q, 0, 20).unwrap().items;
        assert_eq!(search("示例青禾科技").len(), 2);
        assert_eq!(search("TEMP-999").len(), 1);
        assert_eq!(
            worker(
                "lookup",
                json!({"db":source,"q":"TEMP-999","field":"","offset":0,"limit":10})
            )?["total"],
            0
        );
        assert_eq!(stamp(), before_stamp);
        assert_eq!(fs::read(&source).unwrap(), before);
        // Only an explicit formal import can change the source. Never follow
        // it automatically, even on relaunch, ordinary sync or failed refresh.
        let edited = tmp.path().join("正式新版.xlsx");
        let mut wb = rust_xlsxwriter::Workbook::new();
        let sheet = wb.add_worksheet();
        sheet
            .write_row(
                0,
                0,
                ["年", "月", "日", "客户名称", "分区", "合同编号", "金额"],
            )
            .unwrap();
        sheet
            .write_row(
                1,
                0,
                [
                    "2026",
                    "2",
                    "10",
                    "示例新客户",
                    "华东区",
                    "UPDATE-001",
                    "36",
                ],
            )
            .unwrap();
        wb.save(&edited).unwrap();
        assert_eq!(import(&edited)?["rows"], 1);
        let after = fs::read(&source).unwrap();
        engine::init(&db)?;
        engine::sync(&db, None, |_, _, _| {})?;
        assert!(refresh(true).is_err());
        assert_eq!(search("FORMAL-001").len(), 1);
        assert!(search("UPDATE-001").is_empty());
        assert_eq!(refresh(false)?.rows, 2);
        assert_eq!(search("UPDATE-001").len(), 1);
        assert!(search("FORMAL-001").is_empty());
        assert_eq!(engine::remove(&db, split_id)?.rows, 1);
        assert_eq!(search("TEMP-999").len(), 1);
        assert_eq!(fs::read(&source).unwrap(), after);
        assert!(!source.with_extension("duckdb.wal").exists());
        Ok(())
    }

    // Each bridge call starts a fresh worker just like the release build. This
    // exercises UTF-8 filenames and verifies the preview stamp across processes.
    #[test]
    #[cfg_attr(
        not(windows),
        ignore = "set EQS_SPLIT_PYTHON to the interpreter with splitter dependencies"
    )]
    fn worker_roundtrip_independent_lookups_and_exports() {
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let resources = if cfg!(windows) {
            project.join("splitter-runtime")
        } else {
            project.join("../splitter")
        };
        let control = Mutex::new(Control::default());
        let run = |op: &str, args: Value| {
            let command = worker_command(&resources);
            call(command, &control, op, &args, |_| {}).unwrap()
        };
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("业务 部门");
        let defaults = Access::load(&root).unwrap().defaults(&resources).unwrap();
        let a = root.join("正式.duckdb");
        let b = root.join("临时.duckdb");
        let fields = ["客户", "合同号", "年", "月", "日"];
        for (path, code) in [(&a, "001"), (&b, "002")] {
            let xlsx = path.with_extension("xlsx");
            let mut wb = rust_xlsxwriter::Workbook::new();
            let sheet = wb.add_worksheet();
            sheet.write_row(0, 0, fields).unwrap();
            sheet
                .write_row(1, 0, ["同名客户", code, "2026", "1", "2"])
                .unwrap();
            wb.save(&xlsx).unwrap();
            run("create", json!({"db":path}));
            let mut batch = json!({"db":path,"files":[xlsx]});
            let preview = run("import_preview", batch.clone());
            assert_eq!(preview["rows"], 1);
            assert_eq!(preview["overlapDays"], 0);
            batch["stamp"] = preview["stamp"].clone();
            let imported = run("import_checked", batch);
            assert_eq!(imported["rows"], 1);
        }
        let mut plan = json!({"db":a,"customer":"客户","selected":fields,"region":"",
            "regionConfig":defaults["regionConfig"],"names":[],"start":"","end":"",
            "output":defaults["output"]});
        let preview = run("preview", plan.clone());
        assert_eq!(preview["files"], 1);
        let before = fs::read(&b).unwrap();
        let lookup = run(
            "lookup",
            json!({"db":b,"q":"同名客户","field":"客户","offset":0,"limit":100}),
        );
        assert_eq!(lookup["rows"][0][1], "002");
        assert_eq!(fs::read(&b).unwrap(), before);
        plan["stamp"] = preview["stamp"].clone();
        let delivered = run("export", plan.clone());
        assert_eq!(delivered["rows"], 1);
        assert!(field_path(&delivered, "manifest").unwrap().is_file());
        use calamine::Reader;
        let mut workbook =
            calamine::open_workbook_auto(root.join("output/2026-01-02/未分区/同名客户.xlsx"))
                .unwrap();
        let rows = workbook.worksheet_range_at(0).unwrap().unwrap();
        assert_eq!(rows.height(), 2);
        assert_eq!(rows[(1, 1)].to_string(), "001");
        plan.as_object_mut().unwrap().remove("stamp");
        plan["separate"] = json!(true);
        let checked = run("preview", plan.clone());
        plan["stamp"] = checked["stamp"].clone();
        let batch = run("export", plan.clone());
        let folder = field_path(&batch, "output").unwrap();
        assert!(folder.join("2026-01-02/未分区/同名客户.xlsx").is_file());
        Access::load(&root)
            .unwrap()
            .record_delivery(&plan, &batch)
            .unwrap();
        assert!(Access::load(&root).unwrap().allows("folder", folder));
    }
}
