use super::*;
use notify::{EventKind, RecursiveMode, Watcher};
use std::sync::mpsc;

pub(super) fn roots(db: &Path) -> Res<Vec<PathBuf>> {
    let c = database::connect(db)?;
    let mut q = c
        .prepare("SELECT root_path FROM workspaces WHERE enabled=1 AND path_key NOT GLOB 'eqs:split:*' ORDER BY id")
        .map_err(err)?;
    let paths = q
        .query_map([], |r| r.get::<_, String>(0).map(PathBuf::from))
        .map_err(err)?;
    paths.collect::<Result<Vec<_>, _>>().map_err(err)
}
fn notify_error(app: &AppHandle, msg: &str) {
    let lib = app.state::<Library>();
    let mut w = lib.warning.lock().unwrap();
    if w.as_str() != msg {
        *w = msg.into();
        let _ = app.emit("index-warning", msg);
    }
}
pub(super) fn backup(db: &Path, s: &Settings, extra: bool) -> Res<()> {
    if !extra && s.backup_days == 0 {
        return Ok(());
    }
    let dir = s
        .backup_dir
        .clone()
        .unwrap_or_else(|| db.parent().unwrap().join("EQS-Backups"));
    let conn = database::connect(db)?;
    let id: String = conn
        .query_row("SELECT db_id FROM app_meta", [], |r| r.get(0))
        .map_err(err)?;
    if id.len() != 32 || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("资料库标识异常".into());
    }
    fs::create_dir_all(&dir).map_err(err)?;
    let prefix = format!("eqs-{id}-{}-", if extra { "migration" } else { "auto" });
    let mut copies: Vec<_> = fs::read_dir(&dir)
        .map_err(err)?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            name.strip_prefix(&prefix)?
                .strip_suffix(".db")?
                .parse::<u64>()
                .ok()?;
            Some(e.path())
        })
        .collect();
    copies.sort();
    let today = chrono::Local::now();
    if !extra
        && copies
            .last()
            .and_then(|p| p.metadata().ok()?.modified().ok())
            .is_some_and(|t| {
                today
                    .date_naive()
                    .signed_duration_since(chrono::DateTime::<chrono::Local>::from(t).date_naive())
                    .num_days()
                    < s.backup_days as i64
            })
    {
        return Ok(());
    }
    let dest = dir.join(format!("{prefix}{}.db", today.timestamp_millis()));
    admin::check_local(&dest)?;
    database::duplicate(db, &dest, None)?;
    if !extra {
        for old in copies
            .iter()
            .take((copies.len() + 1).saturating_sub(s.backup_keep.max(1)))
        {
            if old != db && old.canonicalize().ok() != db.canonicalize().ok() {
                fs::remove_file(old).map_err(err)?
            }
        }
    }
    Ok(())
}
fn relevant(event: &notify::Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.paths.iter().any(|p| {
        let file = p.file_name().unwrap_or_default().to_string_lossy();
        if file.starts_with('.') || file.starts_with("~$") {
            return false;
        }
        match p.extension().map(|s| s.to_string_lossy().to_lowercase()) {
            None => true,
            Some(ext) => {
                matches!(
                    ext.as_str(),
                    "xlsx" | "xls" | "xlsb" | "xlsm" | "csv" | "ods"
                ) || p.is_dir()
            }
        }
    })
}
pub(super) fn start(app: AppHandle) {
    let monitor = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(750));
        let lib = monitor.state::<Library>();
        if office::inactive() && lib.path.try_read().ok().is_some_and(|p| p.is_some()) {
            // Also clear temporary protected-file sessions in an ordinary library.
            if lib
                .path
                .try_read()
                .ok()
                .is_some_and(|p| p.as_ref().is_some_and(|d| database::encrypted(d)))
            {
                admin::lock(&monitor)
            } else {
                engine::versions::clear_private(None);
                let _ = monitor.emit("private-closed", ());
            }
        }
    });
    std::thread::spawn(move || {
        let lib = app.state::<Library>();
        let (tx, rx) = mpsc::channel();
        let mut watcher = None;
        let mut last = u64::MAX;
        let mut due = None;
        let mut changed = std::collections::HashSet::<PathBuf>::new();
        let mut checked = Instant::now();
        let mut saved = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(350));
            let generation = lib.watches.load(SeqCst);
            let settings = lib.settings.lock().unwrap().clone();
            if generation != last {
                watcher.take();
                changed.clear();
                due = None;
                last = generation;
                checked = Instant::now();
                if lib.path.read().unwrap().is_none() {
                    continue;
                }
                if lib.initial.swap(false, SeqCst) {
                    due = Some(Instant::now())
                }
                if settings.watch {
                    let send = tx.clone();
                    let make =
                        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                            if event.as_ref().map(relevant).unwrap_or(true) {
                                let _ = send.send((
                                    generation,
                                    event.is_err(),
                                    event.map(|e| e.paths).unwrap_or_default(),
                                ));
                            }
                        });
                    if let Ok(mut w) = make {
                        for d in with_db(&app, false, roots).unwrap_or_default() {
                            if w.watch(&d, RecursiveMode::Recursive).is_err() {
                                notify_error(&app, "部分目录无法监听，已启用定期比对")
                            }
                        }
                        watcher = Some(w);
                    } else {
                        notify_error(&app, "监听不可用，已启用定期比对")
                    }
                }
            }
            while let Ok((g, failed, paths)) = rx.try_recv() {
                if g != last {
                    continue;
                }
                changed.extend(paths);
                if failed {
                    notify_error(&app, "目录监听中断，将定期比对文件")
                }
                due = Some(Instant::now() + Duration::from_secs(2));
            }
            if lib.path.read().unwrap().is_none() {
                continue;
            }
            if due.is_some_and(|t| t <= Instant::now())
                || settings.watch
                    && checked.elapsed().as_secs() >= settings.minutes.clamp(1, 1440) * 60
            {
                let res = with_db(&app, true, |db| {
                    if last != lib.watches.load(SeqCst) {
                        return Err(BUSY.into());
                    }
                    engine::sync_changed(
                        db,
                        &changed.iter().cloned().collect::<Vec<_>>(),
                        progress(&app),
                    )
                });
                if matches!(&res,Err(e) if e==BUSY) {
                    continue;
                }
                changed.clear();
                due = None;
                checked = Instant::now();
                match res {
                    Ok(info) => {
                        if last == lib.watches.load(SeqCst) {
                            let _ = app.emit("index-done", info);
                        }
                    }
                    Err(e) => notify_error(&app, &e),
                }
            }
            if saved.elapsed().as_secs() >= 30 && lib.dirty.swap(false, SeqCst) {
                saved = Instant::now();
                let r = with_db(&app, false, |db| {
                    let _lock = lib.writing.try_lock().map_err(|_| BUSY)?;
                    if last != lib.watches.load(SeqCst) {
                        return Err(BUSY.into());
                    }
                    backup(db, &settings, false)
                });
                if let Err(e) = r {
                    lib.dirty.store(true, SeqCst);
                    if e != BUSY {
                        notify_error(&app, &format!("自动备份未完成 · {e}"))
                    }
                }
            }
        }
    });
}
