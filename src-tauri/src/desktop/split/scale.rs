//! Opt-in release check. Always use a private, generated history and the
//! real worker pipe (including the packaged helper on Windows).
use super::tests::worker_command;
use super::*;
use eqs_core::engine;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::time::Instant;

fn digest(path: &Path) -> Reply<Vec<u8>> {
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(path).map_err(err)?, &mut hash).map_err(err)?;
    Ok(hash.finalize().to_vec())
}

#[test]
#[ignore = "large synthetic history; run separately with splitter Python dependencies"]
fn whole_library() -> Reply<()> {
    let rows = std::env::var("EQS_SCALE_ROWS")
        .unwrap_or_else(|_| "10000000".into())
        .parse::<usize>()
        .map_err(err)?;
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let resources = project.join(if cfg!(windows) {
        "splitter-runtime"
    } else {
        "../splitter"
    });
    let tmp = tempfile::tempdir().map_err(err)?;
    let source = tmp.path().join("正式明细.duckdb");
    let db = tmp.path().join("查询.db");
    let wal = db.with_extension("db-wal");
    let status = Command::new(std::env::var_os("EQS_SPLIT_PYTHON").unwrap_or_else(|| "python".into()))
        .current_dir(project.join("../splitter"))
        .args(["-B", "-c", "from scale_fixture import create_history; import sys; create_history(sys.argv[1],int(sys.argv[2]))"])
        .arg(&source).arg(rows.to_string()).status().map_err(err)?;
    assert!(status.success());
    let checksum = digest(&source)?;
    let other = tmp.path().join("灵活查询");
    fs::create_dir(&other).map_err(err)?;
    let final_key = format!("OP-{:08}", rows - 1);
    fs::write(
        other.join("机会.csv"),
        format!("机会点编码,负责人\nOP-00000000,甲\n{final_key},乙\nNO-SUCH-KEY,丙\n"),
    )
    .map_err(err)?;
    engine::init(&db)?;
    assert_eq!(engine::sync(&db, Some(&other), |_, _, _| {})?.rows, 3);
    let id = engine::command(&db, "get", json!({}))?["dbId"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = Instant::now();
    let high = Cell::new(0);
    let tick = Cell::new(0);
    let control = Mutex::new(Control::default());
    let floor = std::env::var("EQS_SCALE_RESERVE_MIB")
        .unwrap_or_else(|_| "512".into())
        .parse::<u64>()
        .map_err(err)?;
    let result = engine::index_split_source(
        &db,
        &id,
        &source,
        |send| {
            read_query_source(
                worker_command(&resources),
                &control,
                &source,
                &mut |frame| {
                    if frame.get("chunk").is_some()
                        && tick.get() % 256 == 0
                        && fs2::available_space(&db).map_err(err)? < floor * 1024 * 1024
                    {
                        return Err("Not enough disk space for this scale test".into());
                    }
                    send(frame)
                },
            )
        },
        |done, total| {
            assert_eq!(total, rows);
            tick.set(tick.get() + 1);
            high.set(
                high.get()
                    .max(fs::metadata(&wal).map(|s| s.len()).unwrap_or_default()),
            );
            if done == total || done % 250000 < 256 {
                println!(
                    "stream rows={done} dbBytes={} sampledWalMax={} elapsedMs={}",
                    fs::metadata(&db).unwrap().len(),
                    high.get(),
                    started.elapsed().as_millis()
                );
            }
        },
    )?;
    assert_eq!(result.rows, rows + 3);
    let build_ms = started.elapsed().as_millis();
    engine::init(&db)?;
    let mut timings = json!({});
    let mut request = |label: &str, op: &str, args: Value| -> Reply<Value> {
        let start = Instant::now();
        let response = engine::command(&db, op, args)?;
        timings[label] = json!(start.elapsed().as_millis());
        println!(
            "operation={label} elapsedMs={} total={}",
            timings[label], response["total"]
        );
        Ok(response)
    };
    let catalog = request("catalog", "catalog", json!({}))?;
    let info = request("get", "get", json!({}))?;
    let mut temporary = catalog[0].clone();
    let mut split = catalog[1].clone();
    assert_eq!(split["rows"], rows);
    split["column"] = "CRM 机会点编码".into();
    temporary["column"] = "机会点编码".into();
    let last = request(
        "browseLast",
        "search",
        json!({"sheetScope":[split],"offset":rows-20,"limit":20}),
    )?;
    assert_eq!(last["total"], rows);
    assert_eq!(last["items"][19]["values"][4], final_key);
    let home = request(
        "browseAllLast",
        "search",
        json!({"offset":rows+2,"limit":20}),
    )?;
    assert_eq!(home["total"], rows + 3);
    assert_eq!(home["items"].as_array().unwrap().len(), 1);
    assert_eq!(home["items"][0]["values"][4], final_key);
    let mid = format!("OP-{:08}", rows / 2);
    let hit = request(
        "search",
        "search",
        json!({"query":mid,"sheetScope":[split]}),
    )?;
    assert_eq!(hit["total"], 1);
    assert_eq!(hit["items"][0]["values"][4], mid);
    let mut entries = (0..499)
        .map(|i| format!("OP-{:08}", i * (rows / 500)))
        .collect::<Vec<_>>();
    entries.push("NO-SUCH-KEY".into());
    let batch = request(
        "batch500",
        "batch",
        json!({"sheetScope":[split],"entries":entries,
        "mode":"reconcile","columnFilter":"CRM 机会点编码","returnColumns":["客户名称"],"matchMode":"exact"}),
    )?;
    assert_eq!(batch["total"], 499);
    assert_eq!(batch["unmatchedKeywords"], json!(["NO-SUCH-KEY"]));
    for (a, b, label, expected) in [
        (&temporary, &split, "toSplit", 3),
        (&split, &temporary, "fromSplit", rows),
    ] {
        let link = request(
            &format!("link_{label}"),
            "search",
            json!({
            "linkedCell":{"source":a,"column":a["column"],"value":final_key,"matchMode":"exact"},
            "sheetScope":[b]}),
        )?;
        assert_eq!(link["total"], 1);
        assert_eq!(link["items"][0]["fileId"], b["fileId"]);
        let aligned = request(
            &format!("align_{label}"),
            "align",
            json!({"source":a,"target":b,"limit":10}),
        )?;
        assert_eq!(aligned["one"], 2);
        assert_eq!(aligned["none"], expected - 2);
        assert_eq!(aligned["total"], expected);
        assert!(aligned["items"].as_array().unwrap().len() <= 10);
        let mut args = json!({"source":a,"target":b,"limit":10,"dbId":info["dbId"],
                              "revision":info["revision"]});
        let plan = request(&format!("prepare_{label}"), "align_prepare", args.clone())?;
        args["planId"] = plan["planId"].clone();
        let first = request(&format!("first_{label}"), "align_page", args.clone())?;
        assert_eq!(first["items"], aligned["items"]);
        assert_eq!(first["one"], 2);
        assert_eq!(first["none"], expected - 2);
        args["offset"] = json!(expected - 1);
        let end = request(&format!("last_{label}"), "align_page", args.clone())?;
        assert_eq!(end["total"], expected);
        assert_eq!(end["items"].as_array().unwrap().len(), 1);
        if expected == rows {
            assert_eq!(end["items"][0]["sourceRow"], rows);
            assert_eq!(end["items"][0]["targetRow"], 3);
        } else {
            assert_eq!(end["items"][0]["status"], "none");
        }
        request(&format!("drop_{label}"), "align_drop", args)?;
    }
    let db_bytes = fs::metadata(&db).map_err(err)?.len();
    let workspace = result.roots.iter().find(|r| r.split_source).unwrap().id;
    let remove_started = Instant::now();
    let remaining = engine::remove(&db, workspace)?;
    let remove_ms = remove_started.elapsed().as_millis();
    assert_eq!(remaining.rows, 3);
    assert_eq!(remaining.roots.len(), 1);
    assert!(!remaining.roots[0].split_source);
    let gone = request("afterRemove", "search", json!({"query":mid}))?;
    assert_eq!(gone["total"], 0);
    let original = request("temporaryOnly", "search", json!({"query":final_key}))?;
    assert_eq!(original["total"], 1);
    // A detached workspace must be gone from storage, not just the tree.
    {
        let conn =
            rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(err)?;
        for table in ["workspaces", "rows", "rows_fts"] {
            let count: usize = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .map_err(err)?;
            assert_eq!(count, if table == "workspaces" { 1 } else { 3 }, "{table}");
        }
    }
    assert_eq!(digest(&source)?, checksum);
    let report = json!({"rows":rows,"columns":8,"snapshotMs":build_ms,"dbBytes":db_bytes,
        "sampledWalMax":high.get(),"operationsMs":timings,"unchanged":true,
        "removeMs":remove_ms,"remainingRows":remaining.rows});
    println!("SCALE {report}");
    if let Some(path) = std::env::var_os("EQS_SCALE_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report).map_err(err)?).map_err(err)?;
    }
    Ok(())
}
