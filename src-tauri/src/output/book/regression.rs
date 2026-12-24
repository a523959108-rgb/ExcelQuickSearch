//! Round-trip the actual preview and export pipeline, including on-disk sheet options.
use super::*;
use calamine::{open_workbook, Reader, Xlsx};
use std::io::Read;

type Grid = Vec<Vec<String>>;

fn round_trip(db: &Path, path: &Path, args: Value, merged: bool) -> Result<Vec<Grid>> {
    let preview = command(db, "export_preview", json!({"args":args}))?;
    let n = export_book(
        db,
        path,
        json!({"args":args,"stamp":preview["stamp"],"format":"xlsx",
            "settings":{"format":"xlsx","merged":merged}}),
    )?;
    assert_eq!(preview["total"], n);
    let mut book: Xlsx<_> = open_workbook(path).map_err(err)?;
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path).map_err(err)?).map_err(err)?;
    let mut grids = Vec::new();
    for (i, name) in book.sheet_names().iter().enumerate() {
        let mut xml = String::new();
        archive
            .by_name(&format!("xl/worksheets/sheet{}.xml", i + 1))
            .map_err(err)?
            .read_to_string(&mut xml)
            .map_err(err)?;
        assert!(xml.contains("state=\"frozen\"") && xml.contains("ySplit=\"1\""));
        assert!(xml.contains("<autoFilter "));
        let sheet = book.worksheet_range(name).map_err(err)?;
        let grid: Grid = sheet
            .rows()
            .map(|r| r.iter().map(ToString::to_string).collect())
            .collect();
        grids.push(grid);
    }
    assert_eq!(grids.iter().map(|g| g.len() - 1).sum::<usize>(), n);
    Ok(grids)
}

#[test]
fn reconciliation_keeps_metadata_distinct_from_business_columns() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let db = tmp.path().join("audit.db");
    let src = tmp.path().join("inputs");
    std::fs::create_dir(&src).map_err(err)?;
    std::fs::write(src.join("A.csv"),
        "客户编码,原客户编码,合同号,负责人,状态,匹配状态\nNEW01,OLD01,HT961,张三,已签,历史\nNEW02,OLD02,HT962,,待签,当前\n001,OLD03,HT001,李四,已签,当前\n003,OLD04,HT003,赵六,关闭,当前\n003,OLD05,HT004,赵六,关闭,当前\n001234567890123456,OLD06,HT008,王五,待签,当前\n").map_err(err)?;
    std::fs::write(
        src.join("B.csv"),
        "客户编码,合同号,原负责人,状态\nX99,HT999,不许借用,已签\n",
    )
    .map_err(err)?;
    engine::init(&db)?;
    engine::sync(&db, Some(&src), |_, _, _| {})?;
    let mut args = json!({"mode":"reconcile","columnFilter":"客户编码","matchMode":"exact",
        "entries":["OLD01","NEW01","NEW02","X99"],"returnColumns":["合同号","负责人","状态"]});
    let result = engine::command(&db, "batch", args.clone())?;
    assert_eq!(result["main"][0]["status"], "none");
    assert_eq!(
        result["main"][1]["output"],
        json!(["HT961", "张三", "已签"])
    );
    assert_eq!(result["main"][1]["matched"], "客户编码");
    assert_eq!(result["main"][2]["note"], "负责人（空值）");
    assert_eq!(result["main"][3]["note"], "负责人（缺列）");
    assert_eq!(result["main"][3]["output"][1], "");
    args["columnExact"] = false.into();
    let fuzzy = engine::command(&db, "batch", args.clone())?;
    assert_eq!(fuzzy["main"][0]["matched"], "原客户编码");
    assert_eq!(fuzzy["main"][1]["matched"], "客户编码");
    args["columnFilter"] = "=客户编码".into();
    assert_eq!(
        engine::command(&db, "batch", args.clone())?["main"][0]["status"],
        "none"
    );
    args["entries"] = json!([
        "001",
        "001",
        "",
        "003",
        "NEW02",
        "X99",
        "找不到",
        "001234567890123456"
    ]);
    args["part"] = "main".into();
    let grid = round_trip(&db, &tmp.path().join("回填表.xlsx"), args.clone(), false)?.remove(0);
    assert_eq!(grid.len(), 9);
    assert_eq!(
        grid[0],
        [
            "原序号",
            "原词",
            "匹配状态",
            "命中数",
            "合同号",
            "负责人",
            "状态",
            "重复输入",
            "命中字段",
            "回填说明"
        ]
    );
    assert_eq!(grid[1][7], "否");
    assert_eq!(grid[2][7], "是");
    assert_eq!(grid[2][2], "唯一命中");
    assert_eq!(grid[2][6], "已签");
    assert_eq!(grid[3][2], "空行");
    assert_eq!(grid[4][2], "多条命中");
    assert_eq!(grid[4][4], "");
    assert_eq!(grid[5][9], "负责人（空值）");
    assert_eq!(grid[6][9], "负责人（缺列）");
    assert_eq!(grid[7][2], "未命中");
    assert_eq!(grid[8][1], "001234567890123456");
    args["returnColumns"] = json!(["状态", "匹配状态"]);
    let preview = command(&db, "export_preview", json!({"args":args}))?;
    assert_eq!(preview["groups"][0]["headers"][2], "匹配状态_系统");
    assert_eq!(preview["groups"][0]["headers"][5], "匹配状态");
    Ok(())
}

#[test]
fn selected_rows_keep_visible_column_order_across_pages_and_groups() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let db = tmp.path().join("audit.db");
    let src = tmp.path().join("inputs");
    std::fs::create_dir(&src).map_err(err)?;
    let mut contents = String::from("合同号,分区,金额,负责人\n");
    for i in 1..=205 {
        contents.push_str(&format!(
            "HT{i:03},{},{i},张三\n",
            if i == 2 { "南区" } else { "北区" }
        ));
    }
    std::fs::write(src.join("A.csv"), contents).map_err(err)?;
    std::fs::write(
        src.join("B.csv"),
        "合同号,金额,客户\nB001,301,甲\nB002,302,乙\n",
    )
    .map_err(err)?;
    engine::init(&db)?;
    engine::sync(&db, Some(&src), |_, _, _| {})?;
    let mut args = json!({"groupBy":"sheet","limit":200});
    let first = engine::command(&db, "search", args.clone())?;
    assert_eq!(first["items"].as_array().unwrap().len(), 200);
    args["offset"] = 200.into();
    let next = engine::command(&db, "search", args.clone())?;
    let mut ids = Vec::new();
    let mut columns = json!({});
    for page in [first, next] {
        for h in page["items"].as_array().unwrap() {
            let group = h["group"].as_str().unwrap();
            let key = h["values"][0].as_str().unwrap();
            columns[group] = if key.starts_with("HT") {
                json!(["金额", "合同号", "分区"])
            } else {
                json!(["金额", "合同号", "客户"])
            };
            if matches!(key, "HT001" | "HT002" | "HT003" | "HT205" | "B001") {
                ids.push((key.to_owned(), h["id"].clone()));
            }
        }
    }
    ids.sort_unstable_by_key(|(key, _)| key.starts_with('B'));
    assert_eq!(ids.len(), 5);
    let selected = |n| ids.iter().take(n).map(|(_, id)| id).collect::<Vec<_>>();
    let mut args = json!({"groupBy":"sheet","selection":{"ids":selected(5),"columns":columns}});
    let split = round_trip(&db, &tmp.path().join("分表.xlsx"), args.clone(), false)?;
    assert_eq!(split.len(), 2);
    assert!(split
        .iter()
        .any(|g| g.len() == 5 && g[0] == ["金额", "合同号", "分区"]));
    assert!(split
        .iter()
        .any(|g| g.len() == 2 && g[0] == ["金额", "合同号", "客户"]));
    let merged = round_trip(&db, &tmp.path().join("合表.xlsx"), args.clone(), true)?.remove(0);
    assert_eq!(merged.len(), 6);
    assert_eq!(merged[0][0], "金额");
    assert!(!merged[0].iter().any(|v| v == "负责人"));
    let region = merged[0].iter().position(|v| v == "分区").unwrap();
    let client = merged[0].iter().position(|v| v == "客户").unwrap();
    assert_eq!(merged.iter().find(|r| r[1] == "B001").unwrap()[region], "");
    assert_eq!(merged.iter().find(|r| r[1] == "HT205").unwrap()[client], "");
    args["selection"]["ids"] = json!(selected(3));
    args["filters"] = json!([{"column":"分区","value":"北区","exact":true}]);
    let filtered = round_trip(&db, &tmp.path().join("北区.xlsx"), args, false)?.remove(0);
    assert_eq!(filtered.len(), 3);
    assert_eq!(filtered[1][1], "HT001");
    assert_eq!(filtered[2][1], "HT003");
    Ok(())
}
