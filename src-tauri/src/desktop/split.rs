//! An independent, short-lived DuckDB worker. No Library handle, SQL or search
//! rows cross this boundary. Picking a database for lookup never mounts it.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader, Write},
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
}

#[derive(Default)]
struct Session {
    mounted: Option<PathBuf>,
    // Spreadsheet and migration selections never survive application restart.
    files: Vec<PathBuf>,
    migration: Option<PathBuf>,
}

#[derive(Default)]
struct Control {
    cancelled: bool,
    input: Option<ChildStdin>,
}

impl Control {
    fn cancel(&mut self) {
        if !self.cancelled {
            self.cancelled = true;
            if let Some(input) = &mut self.input {
                let _ = input.write_all(b"cancel\n");
            }
        }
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
            self.mounted = Some(path.to_owned());
        }
    }
    fn check(&self, access: &Access, op: &str, args: &Value) -> Reply<()> {
        let allowed: &[&str] = match op {
            "create" | "info" | "checkpoint" => &["db"],
            "import" => &["db", "files"],
            "migrate" => &["db", "path"],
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
            "import" => {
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
    mut command: Command,
    control: &Mutex<Control>,
    op: &str,
    args: &Value,
    progress: impl Fn(&str),
) -> Reply<Value> {
    *control.lock().map_err(|_| BUSY)? = Control::default();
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
    input.write_all(&payload).map_err(err)?;
    {
        let mut state = control.lock().map_err(|_| BUSY)?;
        if state.cancelled {
            let _ = input.write_all(b"cancel\n");
        }
        state.input = Some(input);
    }
    let response = (|| {
        let output = child.0.stdout.take().ok_or(BAD_REPLY)?;
        let mut result = None;
        for line in BufReader::new(output).lines() {
            let frame: Value = serde_json::from_str(&line.map_err(err)?).map_err(|_| BAD_REPLY)?;
            if result.is_some() || frame.as_object().is_none_or(|map| map.len() != 1) {
                return Err(BAD_REPLY.to_string());
            }
            if let Some(text) = frame["progress"].as_str() {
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
        match result {
            Some(Err(msg)) => Err(msg),
            Some(Ok(data)) if status.success() => Ok(data),
            _ => Err(format!("拆分组件已退出 ({status})，请检查安装包或运行库。")),
        }
    })();
    control.lock().map_err(|_| BUSY)?.input.take();
    response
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
                    "lookup" => ("临时只读查看拆分库", &["duckdb"]),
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
pub(super) async fn split_cancel(app: AppHandle) -> Reply<()> {
    let state = app.state::<SplitState>();
    state.control.lock().map_err(|_| BUSY)?.cancel();
    Ok(())
}

#[cfg(windows)]
#[tauri::command]
pub(super) async fn split_op(app: AppHandle, op: String, args: Value) -> Reply<Value> {
    super::worker(move || {
        let state = app.state::<SplitState>();
        let mut session = state.session.try_lock().map_err(|_| BUSY)?;
        let access = Access::load(&data_dir(&app)?)?;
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
        let mut command = Command::new(resources.join("eqs-split.exe"));
        command.current_dir(&resources);
        let out = call(command, &state.control, &op, &args, |message| {
            let _ = app.emit("split-progress", message);
        })?;
        match op.as_str() {
            "create" | "info" => session.mounted(field_path(&args, "db")?),
            "migrate" | "import" => {
                session.migration = None;
                session.files.clear();
            }
            _ => {}
        }
        Ok(out)
    })
    .await
}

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
        for db in [&custom, &other] {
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
        session.check(&access, "import", &ok).unwrap();
        for input in [
            json!({"db":custom,"files":[file, extra]}),
            json!({"db":custom,"files":[file, file]}),
            json!({"db":custom,"files":[file],"rows":[]}),
            json!({"db":other,"files":[file]}),
        ] {
            assert!(session.check(&access, "import", &input).is_err());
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
            let mut command = if cfg!(windows) {
                Command::new(resources.join("eqs-split.exe"))
            } else {
                let mut cmd = Command::new(std::env::var_os("EQS_SPLIT_PYTHON").unwrap());
                cmd.arg(resources.join("worker.py"));
                cmd
            };
            command.current_dir(&resources);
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
            let imported = run("import", json!({"db":path,"files":[xlsx]}));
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
        let delivered = run("export", plan);
        assert_eq!(delivered["rows"], 1);
        assert!(field_path(&delivered, "manifest").unwrap().is_file());
        use calamine::Reader;
        let mut workbook =
            calamine::open_workbook_auto(root.join("output/2026-01-02/未分区/同名客户.xlsx"))
                .unwrap();
        let rows = workbook.worksheet_range_at(0).unwrap().unwrap();
        assert_eq!(rows.height(), 2);
        assert_eq!(rows[(1, 1)].to_string(), "001");
    }
}
