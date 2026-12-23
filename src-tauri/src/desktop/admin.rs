use super::*;
use std::io::Read;
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Settings {
    pub(super) startup: bool,
    pub(super) watch: bool,
    pub(super) minutes: u64,
    pub(super) suite: String,
    pub(super) tray: bool,
    hotkey: bool,
    shortcut: String,
    pub(super) backup_days: u64,
    pub(super) backup_keep: usize,
    pub(super) backup_dir: Option<PathBuf>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            startup: true,
            watch: true,
            minutes: 5,
            suite: "auto".into(),
            tray: false,
            hotkey: false,
            shortcut: "Alt+Space".into(),
            backup_days: 1,
            backup_keep: 7,
            backup_dir: None,
        }
    }
}
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Config {
    db_path: PathBuf,
    settings: Settings,
}
fn portable() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_owned();
    dir.join("portable.flag").is_file().then_some(dir)
}
fn config_path(app: &AppHandle) -> Res<PathBuf> {
    Ok(portable()
        .unwrap_or(
            app.path()
                .config_dir()
                .map_err(err)?
                .join("ExcelQuickSearch Beta"),
        )
        .join("bootstrap.json"))
}
fn default_dir(app: &AppHandle) -> Res<PathBuf> {
    Ok(portable()
        .unwrap_or(
            app.path()
                .local_data_dir()
                .map_err(err)?
                .join("ExcelQuickSearch Beta"),
        )
        .join("data"))
}
fn config(app: &AppHandle) -> Res<Config> {
    let mut file = config_path(app)?;
    if !file.exists() && portable().is_none() {
        file = app
            .path()
            .app_local_data_dir()
            .map_err(err)?
            .join("bootstrap.json")
    }
    if !file.exists() {
        return Ok(Config::default());
    }
    let mut cfg: Config = serde_json::from_slice(&fs::read(&file).map_err(err)?)
        .map_err(|_| "启动配置损坏，请重新定位已有库")?;
    if cfg.db_path.is_relative() && !cfg.db_path.as_os_str().is_empty() {
        cfg.db_path = file.parent().ok_or("无效设置目录")?.join(cfg.db_path);
    }
    Ok(cfg)
}
fn persist(app: &AppHandle, db: &Path, settings: &Settings) -> Res<()> {
    let file = config_path(app)?;
    let dir = file.parent().ok_or("配置目录无效")?;
    fs::create_dir_all(dir).map_err(err)?;
    let path = if portable().is_some() {
        db.strip_prefix(dir).unwrap_or(db)
    } else {
        db
    };
    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|_| "配置目录不可写。便携版请先解压到可写文件夹")?;
    serde_json::to_writer_pretty(
        &mut tmp,
        &Config {
            db_path: path.into(),
            settings: settings.clone(),
        },
    )
    .map_err(err)?;
    tmp.flush().map_err(err)?;
    tmp.as_file().sync_all().map_err(err)?;
    tmp.persist(file).map_err(err)?;
    Ok(())
}
pub(super) fn check_local(path: &Path) -> Res<()> {
    let parent = path.parent().ok_or("资料库路径无效")?;
    let root = parent
        .canonicalize()
        .map_err(err)?
        .to_string_lossy()
        .to_lowercase();
    let bad = root.starts_with(r"\\?\unc\")
        || root.split('\\').any(|x| {
            x.starts_with("onedrive")
                || matches!(
                    x,
                    "dropbox"
                        | "icloudrive"
                        | "iclouddrive"
                        | "google drive"
                        | "百度网盘同步空间"
                        | "坚果云"
                )
        })
        || [
            "OneDrive",
            "OneDriveEnterprise",
            "OneDriveCommercial",
            "OneDriveConsumer",
        ]
        .iter()
        .filter_map(std::env::var_os)
        .any(|s| {
            let d = s.to_string_lossy().to_lowercase();
            !d.is_empty() && root.trim_start_matches(r"\\?\").starts_with(&d)
        });
    if bad || !path.is_absolute() || path.starts_with(r"\\") || !office::local(parent) {
        return Err("请将资料库置于本机硬盘，避开共享盘和自动同步目录".into());
    }
    Ok(())
}
fn picked(app: &AppHandle) -> Res<Option<PathBuf>> {
    app.dialog()
        .file()
        .add_filter("资料库", &["db"])
        .blocking_pick_file()
        .map(|p| select_path(p.into_path().map_err(err)?, "db"))
        .transpose()
}
fn is_protected(path: &Path) -> Res<bool> {
    let mut header = [0u8; 16];
    fs::File::open(path)
        .map_err(|_| "上次的库已移动或不可访问，请重新定位")?
        .read_exact(&mut header)
        .map_err(|_| "资料库为空或损坏，请重新选择")?;
    Ok(&header != b"SQLite format 3\0")
}
fn shortcut(app: &AppHandle, settings: &Settings) -> Res<()> {
    const KEYS: [&str; 4] = ["Alt+Space", "Ctrl+Shift+Space", "Ctrl+Alt+F", "Ctrl+Alt+Q"];
    let manager = app.global_shortcut();
    let next = settings.shortcut.as_str();
    if settings.hotkey {
        if !KEYS.contains(&next) {
            return Err("请选择支持的组合键".into());
        }
        if !manager.is_registered(next) {
            manager
                .register(next)
                .map_err(|_| format!("{next} 注册失败，请另选快捷键"))?;
        }
    }
    for key in KEYS {
        if (!settings.hotkey || key != next) && manager.is_registered(key) {
            manager.unregister(key).map_err(err)?;
        }
    }
    Ok(())
}
fn lease(path: &Path) -> Res<fs::File> {
    let mut name = path.as_os_str().to_owned();
    name.push(".eqs-lock");
    let f = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(name)
        .map_err(err)?;
    fs2::FileExt::try_lock_exclusive(&f).map_err(|_| "资料库已在另一实例中打开，请先关闭该实例")?;
    Ok(f)
}
fn replace(app: &AppHandle, op: &str, key: &str) -> Res<Value> {
    let lib = app.state::<Library>();
    let old = lib.path.read().unwrap().clone();
    let mut settings = lib.settings.lock().unwrap().clone();
    let mut from = None;
    let target = match op {
        "bootstrap" | "resume" => {
            let cfg = config(app)?;
            if cfg.db_path.as_os_str().is_empty() {
                return Ok(Value::Null);
            }
            settings = cfg.settings;
            cfg.db_path
        }
        "unlock" => lib
            .pending
            .lock()
            .unwrap()
            .clone()
            .ok_or("请重新选择已有库")?,
        "open" => {
            let Some(p) = picked(app)? else {
                return Ok(Value::Null);
            };
            p
        }
        "restore" => {
            let Some(src) = picked(app)? else {
                return Ok(Value::Null);
            };
            check_local(&src)?;
            if is_protected(&src)? && key.is_empty() {
                return Err("请先输入备份密码，再选择恢复".into());
            }
            from = Some(src);
            let Some(p) = save_as(app, "恢复的资料库.db", "db", None)? else {
                return Ok(Value::Null);
            };
            p
        }
        "new" | "migrate" | "rekey" => {
            let dir = default_dir(app)?;
            let initial = fs::create_dir_all(&dir).is_ok().then_some(dir.as_path());
            let Some(p) = save_as(
                app,
                if op == "new" {
                    "eqs_index.db"
                } else {
                    "eqs_new.db"
                },
                "db",
                initial,
            )?
            else {
                return Ok(Value::Null);
            };
            p
        }
        _ => return Err("无效操作".into()),
    };
    check_local(&target)?;
    if old.as_ref() == Some(&target) {
        return Ok(json!({"path":target}));
    }
    let existing = matches!(op, "bootstrap" | "resume" | "open" | "unlock");
    if existing && is_protected(&target)? && key.is_empty() {
        if old.is_none() {
            *lib.settings.lock().unwrap() = settings;
        }
        *lib.pending.lock().unwrap() = Some(target.clone());
        return Ok(
            json!({"protected":true,"name":target.file_name().unwrap_or_default().to_string_lossy()}),
        );
    }
    if existing && !is_protected(&target)? && !key.is_empty() {
        return Err("这是普通资料库，请清空密码再打开".into());
    }
    if matches!(op, "new" | "rekey") && !key.is_empty() && key.chars().count() < 8 {
        return Err("新密码至少需要 8 位".into());
    }
    engine::cancel_all();
    let _write = lib.writing.try_lock().map_err(|_| BUSY)?;
    let mut current = lib.path.write().map_err(|_| BUSY)?;
    if *current != old || lib.locking.load(SeqCst) {
        return Err("资料库状态已改变，请重试".into());
    }
    let guard = lease(&target)?;
    if op == "restore" {
        database::restore(from.as_ref().unwrap(), &target, key)?;
    } else if matches!(op, "migrate" | "rekey") {
        let src = old.as_ref().ok_or("请先打开一个资料库")?;
        background::backup(src, &settings, true)?;
        database::duplicate(src, &target, (op == "rekey").then_some(key))?;
    }
    if op == "migrate" {
        database::follow_key(old.as_ref().unwrap(), &target)
    } else {
        database::unlock(&target, key.into())
    }
    let mount = engine::init(&target)
        .map_err(|e| {
            if existing && !key.is_empty() {
                "无法解锁，请检查密码和资料库版本".into()
            } else {
                e
            }
        })
        .and_then(|_| persist(app, &target, &settings));
    if let Err(e) = mount {
        database::lock(&target);
        return Err(e);
    }
    if let Some(ref p) = old {
        database::lock(p)
    }
    engine::versions::clear_private(None);
    *current = Some(target.clone());
    *lib.lease.lock().unwrap() = Some(guard);
    lib.exports.lock().unwrap().clear();
    lib.pending.lock().unwrap().take();
    if let Err(e) = shortcut(app, &settings) {
        settings.hotkey = false;
        *lib.warning.lock().unwrap() = e;
    }
    lib.initial
        .store(settings.startup && op != "new" && op != "restore", SeqCst);
    lib.dirty.store(false, SeqCst);
    lib.generation.fetch_add(1, SeqCst);
    *lib.settings.lock().unwrap() = settings;
    lib.watches.fetch_add(1, SeqCst);
    Ok(json!({"path":target}))
}
pub(super) fn lock(app: &AppHandle) {
    let lib = app.state::<Library>();
    if lib.locking.swap(true, SeqCst) {
        return;
    }
    output::cancel_export();
    engine::versions::clear_private(None);
    engine::cancel_all();
    lib.generation.fetch_add(1, SeqCst);
    let _ = app.emit("library-locked", ());
    let _serial = lib.writing.lock().unwrap();
    let mut current = lib.path.write().unwrap();
    if let Some(p) = current.take() {
        database::lock(&p)
    }
    lib.lease.lock().unwrap().take();
    lib.exports.lock().unwrap().clear();
    lib.pending.lock().unwrap().take();
    lib.initial.store(false, SeqCst);
    lib.watches.fetch_add(1, SeqCst);
    lib.locking.store(false, SeqCst);
}
#[tauri::command]
pub(super) async fn admin(app: AppHandle, op: String, args: Option<Value>) -> Res<Value> {
    if op == "cancel" {
        engine::cancel_all();
        return Ok(Value::Null);
    }
    worker(move||{
        let lib=app.state::<Library>();
        let mut args=args.unwrap_or_default();
        let pass=Zeroizing::new(match args.get_mut("password").map(Value::take){Some(Value::String(s))=>s,_=>String::new()});
        diagnostics::measure(&op,&[],|| match op.as_str(){
            "diagnostics"|"clear_log"=>diagnostics::report(op=="clear_log").map(Value::String),
            "ui_event"=>{
                diagnostics::user_interface(args["failed"]==true,args["elapsed"].as_u64().unwrap_or(0),args["scope"].as_u64().unwrap_or(0));
                Ok(Value::Null)
            }
            "export_log"=>{
                let Some(dest)=save_as(&app,"ExcelQuickSearch-diagnostics.txt","txt",None)? else {return Ok(Value::Null)};
                check_local(&dest)?;
                let text=diagnostics::report(false)?;
                let mut f=fs::OpenOptions::new().create_new(true).write(true).open(dest).map_err(err)?;
                f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(err)?;
                Ok(Value::Bool(true))
            }
            "lock"=>{lock(&app);Ok(Value::Null)}
            "new"|"open"|"restore"|"bootstrap"|"resume"|"unlock"|"migrate"|"rekey"=>replace(&app,&op,&pass),
            "info"=>with_db(&app,false,|db|{
                let c=database::connect(db)?;
                let free:u64=c.query_row("SELECT freelist_count * page_size FROM pragma_freelist_count, pragma_page_size",[],|r|r.get(0)).map_err(err)?;
                Ok(json!({"compactIndex":database::compact_index(&c).map_err(err)?,"free":free,"main":fs::metadata(db).map_err(err)?.len(),"settings":*lib.settings.lock().unwrap(),"size":database::size(db),
                "encrypted":database::encrypted(db),"portable":portable().is_some(),"warning":*lib.warning.lock().unwrap()}))}),
            "options"|"backupDir"=>with_db(&app,true,|db|{
                let mut s=lib.settings.lock().unwrap().clone();
                if op=="backupDir"{
                    if args["reset"]==true{s.backup_dir=None}
                    else if let Some(dir)=folder(&app,"选择备份文件夹")?{check_local(&dir.join("eqs.db"))?;s.backup_dir=Some(dir)}
                }else{
                    let mut update:Settings=serde_json::from_value(args).map_err(err)?;
                    update.backup_dir=s.backup_dir;
                    update.backup_days=update.backup_days.min(365);update.minutes=update.minutes.clamp(1,1440);
                    update.backup_keep=update.backup_keep.clamp(1,100);
                    s=update;
                }
                shortcut(&app,&s)?;
                if let Err(e)=persist(&app,db,&s){
                    let _=shortcut(&app,&lib.settings.lock().unwrap());
                    return Err(e);
                }
                *lib.settings.lock().unwrap()=s.clone();lib.watches.fetch_add(1,SeqCst);
                Ok(json!(s))
            }),
            "backup"=>{let Some(dest)=save_as(&app,"资料库备份.db","db",None)?else{return Ok(Value::Null)};
                check_local(&dest)?;
                with_db(&app,true,|db|{database::duplicate(db,&dest,None)?;Ok(json!(dest))})}
            "compact"=>with_db(&app,true,|db|Ok(json!(database::compact(db)?))),
            "version_clear"=>{
                engine::versions::clear_private(Some(args["session"].as_str().ok_or("缺少临时会话")?));
                Ok(Value::Null)
            }
            "version_unlock"=>{
                let db=with_db(&app,false,|db|Ok(db.to_owned()))?;
                engine::versions::unlock_private(&db,&args,|path|office::version_cells(&app,path))
            }
            "private"=>with_db(&app,false,|db|office::private(&app,db,args["id"].as_i64().ok_or("请指定文件")?,&pass)),
            "convert"=>with_db(&app,false,|_|office::convert(&app)),
            "clear"=>{lib.warning.lock().unwrap().clear();Ok(Value::Null)}
            _=>Err("无法识别设置操作".into())
        })
    }).await
}
