use super::{tests::fixture, *};
use calamine::Reader;

#[test]
fn key_padding_is_ignored_only_for_alignment_fields() -> Res<()> {
    let (_dir, db, blocks) = fixture(&[
        "编号,地区,金额,备注\n A , 西,10,保留\nB,东,20, 保留\n",
        "编号,地区,金额,备注\nB,东,20,保留\nA,西 ,10,保留\n",
    ])?;
    let args = json!({"sources":blocks,"keys":["编号","地区"]});
    let page = command(&db, "versions", args)?;
    assert_eq!(page["stats"]["changes"], 1);
    assert_eq!(page["rows"][0]["status"], "same");
    assert_eq!(page["rows"][0]["cells"][0]["values"], json!([" A ", "A"]));
    assert_eq!(page["rows"][1]["cells"][3]["count"], 1);
    Ok(())
}

const HISTORY: &[&str] = &[
    "编号,金额,备注\nA,10,甲\nB,20,乙\nC,30,丙\nD,40,丁\nE,,戊\nX,0,重\nX,0,重\n",
    "备注,编号,金额\n乙,B,21\n甲,A,11\n丙,C,31\n丁,D,41\n戊,E,1\n重,X,1\n",
    "编号,金额,备注,新增列\nA,10,甲改,新\nB,20,乙,新\nC,31,丙,新\nE,,戊,新\n",
    "编号,金额,备注,新增列\nA,12,甲改,新\nB,20,乙,新\nC,32,丙,新\nD,42,丁,新\nE,,戊,新\n",
];

#[test]
fn field_filters_use_one_cell_for_both_conditions_and_keep_global_statistics() -> Res<()> {
    let (_dir, db, sources) = fixture(HISTORY)?;
    let args = json!({"sources":sources,"keys":["编号"]});
    let full = command(&db, "versions", args.clone())?;
    // A returned to its first value before changing again. E has actual empty
    // cells. D has a missing row, so its net change cannot be established.
    assert_eq!(
        full["fieldChanges"],
        json!([
            {"column":1,"changedCells":5,"changes":10,"net":2,"restored":3},
            {"column":2,"changedCells":1,"changes":1,"net":1,"restored":0}
        ])
    );
    assert_eq!(full["stats"]["ambiguous"], 3);
    assert_eq!(full["stats"]["added"], 1);
    assert_eq!(full["stats"]["removed"], 1);
    let run = |kind: &str, field: Option<&str>| {
        let mut a = args.clone();
        a["changeKind"] = kind.into();
        a["changeField"] = json!(field);
        command(&db, "versions", a)
    };
    for (kind, field, keys, details) in [
        ("net", Some("金额"), vec!["A", "C"], 5),
        ("restored", Some("金额"), vec!["A", "B", "E"], 7),
        ("restored", Some("备注"), vec![], 0),
        ("modified", Some("金额"), vec!["A", "B", "C", "D", "E"], 10),
        ("modified", None, vec!["A", "B", "C", "D", "E"], 11),
        ("rows", None, vec!["D"], 2),
        ("pending", None, vec!["X", "X", "X"], 3),
    ] {
        let page = run(kind, field)?;
        let actual: Vec<_> = list(&page["rows"])
            .iter()
            .map(|r| text(&r["key"]))
            .collect();
        assert_eq!(actual, keys, "{kind:?} {field:?}");
        assert_eq!(page["stats"], full["stats"]);
        assert_eq!(page["fieldChanges"], full["fieldChanges"]);
        assert_eq!(page["matchedDetails"], details);
    }
    let net = run("net", Some("金额"))?;
    assert_eq!(net["rows"][0]["cells"][2]["excluded"], true);
    assert!(run("unknown", None).is_err());
    assert!(run("net", Some("不存在")).is_err());
    assert!(run("pending", Some("金额")).is_err());
    Ok(())
}

#[test]
fn filtered_export_is_explicit_and_matches_all_pages_even_with_a_history_filter() -> Res<()> {
    let (dir, db, sources) = fixture(HISTORY)?;
    let status = command(&db, "get", json!({}))?;
    let mut args = json!({"dbId":status["dbId"],"revision":status["revision"],
        "sources":sources,"keys":["编号"],"changeField":"金额","changeKind":"restored",
        "offset":1,"limit":1,"exportScope":"filtered"});
    let run = |a: &Value, name: &str| {
        let page = command(&db, "versions", a.clone())?;
        let file = dir.path().join(name);
        let count =
            crate::output::export_book(&db, &file, json!({"format":"xlsx","versionDiff":a}))?;
        if a["exportScope"] == "filtered" {
            assert_eq!(page["matchedDetails"], count);
        }
        let mut book = calamine::open_workbook_auto(file).map_err(err)?;
        if a["exportScope"] == "filtered" {
            let meta = book.worksheet_range("版本来源").map_err(err)?;
            assert_eq!(meta[(0, 5)].to_string(), "筛选范围");
            assert!(meta[(1, 5)].to_string().contains("曾还原"));
            assert!(meta[(1, 5)].to_string().contains("金额"));
            assert_eq!(book.worksheet_range("结构变化").map_err(err)?.height(), 1);
        }
        let changes = book.worksheet_range("字段修改").map_err(err)?;
        let keys = changes
            .rows()
            .skip(1)
            .map(|r| r[3].to_string())
            .collect::<Vec<_>>();
        Ok::<_, String>((count, keys))
    };
    let (count, keys) = run(&args, "filtered.xlsx")?;
    assert_eq!(count, 7);
    assert_eq!(keys, ["A", "A", "A", "B", "B", "E", "E"]);
    args["filter"] = "１１".into();
    assert_eq!(run(&args, "history.xlsx")?.1, ["A", "A", "A"]);
    args["exportScope"] = "all".into();
    assert_eq!(run(&args, "all.xlsx")?.0, 17);
    args["exportScope"] = "bad".into();
    assert!(run(&args, "error.xlsx").is_err());
    assert!(!dir.path().join("error.xlsx").exists());
    Ok(())
}

#[test]
fn a_missing_column_breaks_the_history_but_not_an_already_observed_return() -> Res<()> {
    let (_dir, db, sources) = fixture(&[
        "编号,金额,备注\nA,10,初\nB,20,初\n",
        "编号,金额,备注\nA,11,初\nB,21,初\n",
        "编号,金额,备注\nA,10,初\nB,21,初\n",
        "编号,备注\nA,初\nB,初\n",
        "编号,金额,备注\nA,11,初\nB,21,初\n",
        "编号,金额,备注\nA,12,初\nB,20,初\n",
    ])?;
    let mut args = json!({"sources":sources,"keys":["编号"],"changeKind":"restored"});
    let page = command(&db, "versions", args.clone())?;
    assert_eq!(page["total"], 1);
    assert_eq!(page["rows"][0]["key"], "A");
    assert_eq!(page["matchedDetails"], 3);
    assert_eq!(page["fieldChanges"][0]["changes"], 5);
    assert_eq!(page["fieldChanges"][0]["restored"], 1);
    args["changeKind"] = "net".into();
    assert_eq!(command(&db, "versions", args)?["total"], 0);
    Ok(())
}

#[test]
fn pending_and_row_exports_keep_the_exact_requested_category_and_original_positions() -> Res<()> {
    let (dir, db, sources) = fixture(HISTORY)?;
    let status = command(&db, "get", json!({}))?;
    let mut args = json!({"dbId":status["dbId"],"revision":status["revision"],
        "sources":sources,"keys":["编号"],"limit":1,"exportScope":"filtered"});
    for (kind, filter, n_changes, n_rows, n_pending) in [
        ("pending", "重", 0, 0, 3),
        ("rows", "D", 0, 2, 0),
        ("all", "D", 1, 2, 0),
    ] {
        args["changeKind"] = kind.into();
        args["filter"] = filter.into();
        let path = dir.path().join(format!("{kind}.xlsx"));
        let count =
            crate::output::export_book(&db, &path, json!({"format":"xlsx","versionDiff":args}))?;
        let page = command(&db, "versions", args.clone())?;
        assert_eq!(page["matchedDetails"], count);
        let mut book = calamine::open_workbook_auto(&path).map_err(err)?;
        let changes = book.worksheet_range("字段修改").map_err(err)?;
        let rows = book.worksheet_range("整行增删").map_err(err)?;
        let pending = book.worksheet_range("待核对").map_err(err)?;
        assert_eq!(
            (
                changes.height() - 1,
                rows.height() - 1,
                pending.height() - 1
            ),
            (n_changes, n_rows, n_pending)
        );
        if n_rows > 0 {
            assert_eq!(rows[(1, 4)].to_string(), "删除");
            assert_eq!(rows[(2, 4)].to_string(), "新增");
            assert_eq!(rows[(1, 6)].to_string(), "5");
            assert_eq!(rows[(1, 7)].to_string(), r#"["丁","D","41"]"#);
        }
        if n_pending > 0 {
            assert_eq!(pending[(1, 4)].to_string(), "7");
            assert_eq!(pending[(2, 4)].to_string(), "8");
            assert_eq!(pending[(3, 4)].to_string(), "7");
        }
    }
    Ok(())
}

#[test]
fn filtered_export_requires_a_real_filter_and_never_falls_back_to_all() -> Res<()> {
    let (dir, db, sources) = fixture(HISTORY)?;
    let status = command(&db, "get", json!({}))?;
    let mut args = json!({"dbId":status["dbId"],"revision":status["revision"],"sources":sources,
        "keys":["编号"],"exportScope":"filtered"});
    let file = dir.path().join("filtered.xlsx");
    for filter in ["  ", "无匹配记录"] {
        args["filter"] = filter.into();
        assert!(crate::output::export_book(
            &db,
            &file,
            json!({"format":"xlsx","versionDiff":args})
        )
        .is_err());
        assert!(!file.exists());
    }
    args["filter"] = "金额".into();
    args["sources"][0]["memoryOnly"] = true.into();
    let error = crate::output::export_book(&db, &file, json!({"format":"xlsx","versionDiff":args}))
        .unwrap_err();
    assert!(error.contains("临时解锁"));
    assert!(!file.exists());
    Ok(())
}

#[test]
fn same_named_files_keep_paths_and_user_order_through_filtered_export() -> Res<()> {
    let (dir, db, _) = fixture(&[])?;
    for (folder, value) in [("周一", 10), ("周二", 20)] {
        let root = dir.path().join("source").join(folder);
        fs::create_dir_all(&root).map_err(err)?;
        fs::write(root.join("报价.csv"), format!("编号,金额\nA,{value}\n")).map_err(err)?;
    }
    sync(&db, None, |_, _, _| {})?;
    let status = command(&db, "get", json!({}))?;
    let mut sources = command(&db, "version_catalog", json!({}))?;
    let items = sources.as_array_mut().unwrap();
    assert_eq!(items.len(), 2);
    items.sort_by_key(|s| !text(&s["path"]).contains("周二"));
    assert_ne!(items[0]["fileId"], items[1]["fileId"]);
    let args = json!({"dbId":status["dbId"],"revision":status["revision"],"sources":sources,
        "keys":["编号"],"changeField":"金额","exportScope":"filtered"});
    let path = dir.path().join("报价差异.xlsx");
    assert_eq!(
        crate::output::export_book(&db, &path, json!({"format":"xlsx","versionDiff":args}))?,
        1
    );
    let mut book = calamine::open_workbook_auto(&path).map_err(err)?;
    let meta = book.worksheet_range("版本来源").map_err(err)?;
    assert_eq!(meta[(1, 1)].to_string(), sources[0]["path"]);
    assert_eq!(meta[(2, 1)].to_string(), sources[1]["path"]);
    let rows = book.worksheet_range("字段修改").map_err(err)?;
    assert_eq!(rows[(1, 5)].to_string(), "20");
    assert_eq!(rows[(1, 6)].to_string(), "10");
    Ok(())
}

/// Optional end-to-end check at the supported row cap. Use a release build
/// and fresh temporary CSVs so the test never opens an existing library.
#[test]
#[ignore = "Indexes 500,000 synthetic rows and streams 25,000 changes to XLSX"]
fn filtered_export_at_row_limit() -> Res<()> {
    use std::fmt::Write;
    use std::time::Instant;
    let start = Instant::now();
    let (dir, db, sources) = {
        let versions: Vec<String> = (0..4)
            .map(|v| {
                let mut s = String::from("编号,金额,状态\n");
                for r in 0..125_000 {
                    let id = if v == 1 { 124_999 - r } else { r };
                    let amount = if v == 1 && id % 10 == 0 { 110 } else { 100 };
                    writeln!(&mut s, "{id:06},{amount},{v}").unwrap();
                }
                s
            })
            .collect();
        fixture(&versions.iter().map(String::as_str).collect::<Vec<_>>())?
    };
    let status = command(&db, "get", json!({}))?;
    let args = json!({"dbId":status["dbId"],"revision":status["revision"],"sources":sources,
        "keys":["编号"],"changeField":"金额","changeKind":"restored",
        "offset":12499,"limit":1,"exportScope":"filtered"});
    let indexed = Instant::now();
    let result = command(&db, "versions", args.clone())?;
    assert_eq!(result["total"], 12_500);
    assert_eq!(result["rows"][0]["key"], "124990");
    assert_eq!(result["stats"]["changes"], 400_000);
    assert_eq!(result["matchedDetails"], 25_000);
    let compared = Instant::now();
    let path = dir.path().join("filtered.xlsx");
    let count =
        crate::output::export_book(&db, &path, json!({"format":"xlsx","versionDiff":args}))?;
    assert_eq!(count, 25_000);
    eprintln!(
        "index {:?}, compare {:?}, export {:?}",
        indexed - start,
        compared - indexed,
        compared.elapsed()
    );
    Ok(())
}
