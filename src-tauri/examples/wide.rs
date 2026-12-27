//! Test transport for tools/wide. Timings are native engine calls, excluding IPC.
use eqs_core::engine;
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, BufRead, Write},
    path::Path,
    time::Instant,
};

fn ingest(db: &Path, side: &str, rows: usize, reserve: u64) -> Result<(), String> {
    let id = engine::command(db, "get", json!({}))?;
    let root = db.parent().unwrap();
    let lib = root.join(format!("{side}.duckdb"));
    let wal = db.with_extension("db-wal");
    let t = Instant::now();
    let result = engine::index_split_source(
        db,
        id["dbId"].as_str().unwrap(),
        &lib,
        |send| {
            let mut seen = 0;
            for line in io::stdin().lock().lines() {
                let data: Value = serde_json::from_str(&line.map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                if let Some(chunk) = data.get("chunk") {
                    seen += chunk.as_array().unwrap().len();
                } else {
                    assert_eq!(data["source"]["total"], rows);
                    assert_eq!(data["source"]["headers"].as_array().unwrap().len(), 100);
                }
                if seen % 65536 < 256
                    && fs2::available_space(root).map_err(|e| e.to_string())?
                        < reserve * 1024 * 1024
                {
                    return Err("Synthetic wide test free-space guard".into());
                }
                send(data)?;
            }
            Ok(seen)
        },
        |done, total| {
            if done % 250000 < 256 || done == total {
                eprintln!(
                    "index {side} rows={done} dbBytes={} walBytes={} elapsedMs={}",
                    fs::metadata(db).unwrap().len(),
                    fs::metadata(&wal).map(|s| s.len()).unwrap_or_default(),
                    t.elapsed().as_millis()
                );
            }
        },
    )?;
    assert_eq!(result.rows, if side == "A" { rows } else { rows * 2 });
    let elapsed = t.elapsed().as_micros();
    // Exercise clean shutdown and measure the complete main file after WAL checkpoint.
    eqs_core::database::lock(db);
    println!("{}", json!({"total":result.rows,"elapsedUs":elapsed}));
    Ok(())
}
fn main() -> Result<(), String> {
    let args: Vec<_> = env::args().collect();
    let root = Path::new(&args[1]);
    let db = &root.join("wide.db");
    let t = Instant::now();
    eqs_core::database::unlock(db, String::new());
    engine::init(db)?;
    if let Some(side @ ("A" | "B")) = args.get(2).map(String::as_str) {
        return ingest(db, side, args[3].parse().unwrap(), args[4].parse().unwrap());
    }
    println!("{}", json!({"elapsedUs":t.elapsed().as_micros()}));
    io::stdout().flush().unwrap();
    for line in io::stdin().lock().lines() {
        let input: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let op = input["op"].as_str().unwrap();
        assert!(matches!(
            op,
            "get"
                | "catalog"
                | "search"
                | "lookup_values"
                | "profile_values"
                | "batch"
                | "align"
                | "align_prepare"
                | "align_page"
                | "align_drop"
                | "visit_sorted"
        ));
        let args = input["args"].clone();
        let t = Instant::now();
        let response = if op == "visit_sorted" {
            let mut sample = Vec::new();
            engine::visit_selected(db, &args, &mut |h| {
                if sample.len() >= 128 {
                    return Err("宽表选区超出预期".into());
                }
                sample.push(json!([h.headers, h.values]));
                Ok(())
            })?;
            Value::Array(sample)
        } else {
            engine::command(db, op, args)?
        };
        let elapsed = t.elapsed().as_micros();
        println!("{}", json!({"elapsedUs":elapsed,"data":response}));
        io::stdout().flush().unwrap();
    }
    eqs_core::database::lock(db);
    Ok(())
}
