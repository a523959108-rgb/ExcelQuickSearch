pub mod database;
pub mod diagnostics;
pub mod engine;
pub mod output;
pub mod parser;

/// Exercise the same parser, bundled SQLite FTS, snapshot and writer used by the shipped executable.
/// The smoke test operates only inside a new temporary directory and never loads user preferences.
pub fn self_test() -> Result<(), String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let db = tmp.path().join("test.db");
    let src = tmp.path().join("源表");
    std::fs::create_dir(&src).map_err(|e| e.to_string())?;
    std::fs::write(
        src.join("订单.csv"),
        "单号,客户名称\r\n000042,云岚科技\r\n000043,松潮数码\r\n",
    )
    .map_err(|e| e.to_string())?;
    engine::init(&db)?;
    engine::sync(&db, Some(&src), |_, _, _| {})?;
    let page = engine::search(&db, "云岚", 0, 200)?;
    if page.items.len() != 1 || page.items[0].values[0] != "000042" {
        return Err("检索自检失败".into());
    }
    let hit = &page.items[0];
    engine::pin(&db, hit.id)?;
    engine::init(&db)?;
    if engine::pins(&db)?.len() != 1 {
        return Err("图钉自检失败".into());
    }
    let path = tmp.path().join("导出.xlsx");
    output::export(
        &path,
        &hit.headers,
        std::slice::from_ref(&hit.values),
        "xlsx",
    )?;
    let blocks = parser::parse(&path)?;
    if blocks.len() != 1 || blocks[0].rows.len() != 1 || blocks[0].rows[0].1 != hit.values {
        return Err("导出自检失败".into());
    }
    Ok(())
}

#[test]
fn preview_smoke_test() {
    self_test().unwrap()
}
