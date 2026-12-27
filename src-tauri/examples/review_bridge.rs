//! Test-only transport for tests/ui. Uses a private temporary index and synthetic files.
//! No dialog, clipboard, system integration or user library is accessed.
use eqs_core::{engine, output, parser};
use rust_xlsxwriter::Workbook;
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Write},
    path::Path,
};
fn dispatch(db: &Path, v: &Value) -> Result<Value, String> {
    let args = &v["args"];
    let op = args["op"].as_str().unwrap_or_default();
    let a = args["args"].clone();
    match v["command"].as_str().unwrap_or_default() {
        "admin" if op == "bootstrap" => Ok(json!({"path":db})),
        "stats" => Ok(json!(engine::stats(db)?)),
        "engine_cmd" if op != "relocate" => engine::command(db, op, a),
        "parser_cmd" if matches!(op, "export_preview" | "export_templates") => {
            parser::command(db, op, a)
        }
        "copy_rows" => {
            let headers: Vec<String> = serde_json::from_value(args["headers"].clone()).unwrap();
            let rows: Vec<Vec<String>> = serde_json::from_value(args["rows"].clone()).unwrap();
            let (text, html) = output::clipboard(
                &headers,
                &rows,
                args["mode"].as_str().unwrap(),
                args["includeHeader"].as_bool().unwrap_or_default(),
            )?;
            Ok(json!({"text":text,"hasHtml":html.is_some()}))
        }
        "export_book" => {
            let path = db.with_file_name(if args["request"]["format"] == "csv" {
                "结果.csv"
            } else {
                "结果.xlsx"
            });
            let count = output::export_book(db, &path, args["request"].clone())?;
            Ok(json!({"path":path,"count":count}))
        }
        "inspect_export" => {
            let path = db.with_file_name(if args["format"] == "csv" {
                "结果.csv"
            } else {
                "结果.xlsx"
            });
            Ok(json!(parser::parse(&path)?.into_iter().map(|b|json!({"sheet":b.sheet,"headers":b.headers,"count":b.rows.len(),"first":b.rows.first(),"last":b.rows.last()})).collect::<Vec<_>>()))
        }
        _ => Err(format!("未识别命令 {} {op}", v["command"])),
    }
}
fn sample(
    root: &Path,
    name: &str,
    sheet: &str,
    headers: &[&str],
    rows: &[&[&str]],
) -> Result<(), rust_xlsxwriter::XlsxError> {
    let mut b = Workbook::new();
    let w = b.add_worksheet().set_name(sheet)?;
    w.write_row(0, 0, headers.iter().copied())?;
    for (i, row) in rows.iter().enumerate() {
        w.write_row(i as u32 + 1, 0, row.iter().copied())?;
    }
    b.save(root.join(format!("{name}.xlsx")))
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("样表");
    std::fs::create_dir(&root)?;
    let db = tmp.path().join("测试.db");
    let expected = match std::env::args().nth(1).as_deref() {
        Some("collect") => {
            sample(
                &root,
                "收集",
                "Sheet",
                &["合同编号", "内部成本", "金额"],
                &[&["HT-001", "80", "100"], &["HT-002", "96", "120"]],
            )?;
            2
        }
        Some("cmp") => {
            sample(
                &root,
                "1主表",
                "主表",
                &["客户", "客户名称", "合同ID", "CRM 机会点编码", "金额"],
                &[&["甲公司", "甲公司", "HT-001", "OP-001", "100"]],
            )?;
            sample(
                &root,
                "2对照",
                "对照",
                &["客户名称/编码", "合同ID", "合同ＩＤ", "机会点编码", "金额"],
                &[&["甲公司 / A001", "HT-999", "HT-001", "OP-001", "100"]],
            )?;
            sample(
                &root,
                "3收款",
                "收款",
                &["客户", "合同ID", "金额", "金额", "金额_2"],
                &[&["甲公司", "HT-001", "50", "98", "100"]],
            )?;
            3
        }
        Some("versions") => {
            for v in 1..=2 {
                let mut b = Workbook::new();
                for region in ["甲区", "乙区", "丙区"] {
                    let id = if v == 1 {
                        "CRM 机会点编码"
                    } else if region == "丙区" {
                        "内部编号"
                    } else {
                        "机会点编码"
                    };
                    let sheet = b.add_worksheet().set_name(region)?;
                    sheet.write_row(0, 0, [id, "项目", "金额"])?;
                    sheet.write_row(v, 0, ["OP-001", "项目一", "100"])?;
                    sheet.write_row(3 - v, 0, ["OP-002", "项目二", "180"])?;
                }
                let path = root.join(format!("商机v{v}.xlsx"));
                b.save(&path)?;
                std::fs::File::options()
                    .write(true)
                    .open(path)?
                    .set_modified(
                        std::time::SystemTime::UNIX_EPOCH
                            + std::time::Duration::from_secs(1700000000 + v as u64 * 3600),
                    )?;
            }
            12
        }
        _ => return Err("expected collect, cmp or versions".into()),
    };
    eqs_core::database::unlock(&db, String::new());
    engine::init(&db)?;
    let stats = engine::sync(&db, Some(&root), |_, _, _| {})?;
    assert_eq!(stats.rows, expected, "{stats:?}");
    for line in io::stdin().lock().lines() {
        let reply = match serde_json::from_str::<Value>(&line?)
            .map_err(|e| e.to_string())
            .and_then(|v| dispatch(&db, &v))
        {
            Ok(value) => json!({"value":value}),
            Err(error) => json!({"error":error}),
        };
        println!("{}", reply);
        io::stdout().flush()?;
    }
    Ok(())
}
