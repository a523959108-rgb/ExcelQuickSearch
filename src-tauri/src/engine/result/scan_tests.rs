use super::*;
use rust_xlsxwriter::Workbook;

#[test]
fn common_terms_verify_each_cell_beyond_the_visible_page() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("inputs");
    fs::create_dir(&root)?;
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write_row(
        0,
        0,
        ["客户", "项目", "后页有值", "仅非命中", "全空", "序号"],
    )?;
    for i in [1, 2, 3] {
        sheet.write_row(i, 0, ["云软件 ab-01 |", "云软件 ab-01 |", "", "", ""])?;
        sheet.write_number(i, 5, i)?;
    }
    // The two bigrams are present, but never in the same cell.
    sheet.write_row(4, 0, ["云软", "软件", "", "假阳性", ""])?;
    sheet.write_row(5, 0, ["云软件 ＡＢ－０１ ｜", "", "0", "", "　"])?;
    book.save(root.join("机会.xlsx"))?;
    let db = dir.path().join("sample.db");
    init(&db)?;
    assert_eq!(sync(&db, Some(&root), |_, _, _| {})?.rows, 5);
    for word in ["云软件", "ab-01", "ＡＢ－０１", "\"|\""] {
        let search = |limit, offset| {
            command(
                &db,
                "search",
                json!({"query":word,"limit":limit,"offset":offset}),
            )
        };
        let full = search(100, 0)?;
        assert_eq!(full["total"], 4, "{word}");
        assert_eq!(full["items"][0]["matchedColumns"], json!(["客户", "项目"]));
        assert_eq!(full["groups"][0]["empty"], json!(["仅非命中", "全空"]));
        for offset in 0..4 {
            let page = search(1, offset)?;
            assert_eq!(page["total"], 4, "{word} offset={offset}");
            assert_eq!(page["groups"], full["groups"]);
            assert_eq!(page["sheetCounts"], full["sheetCounts"]);
            assert_eq!(page["items"][0], full["items"][offset as usize]);
        }
    }
    Ok(())
}

#[test]
fn indexed_formula_after_plain_hits_keeps_its_match() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("inputs");
    fs::create_dir(&root)?;
    let mut book = Workbook::new();
    let sheet = book.add_worksheet();
    sheet.write_row(0, 0, ["项目", "计算", "序号"])?;
    for i in 1..=3 {
        sheet.write_string(i, 0, "云软件")?;
        sheet.write_number(i, 2, i)?;
    }
    sheet.write_string(4, 0, "普通")?;
    sheet.write_formula(
        4,
        1,
        rust_xlsxwriter::Formula::new(r#"=LEN("云软件")"#).set_result("3"),
    )?;
    sheet.write_number(4, 2, 4)?;
    book.save(root.join("公式.xlsx"))?;
    let db = dir.path().join("sample.db");
    init(&db)?;
    sync(&db, Some(&root), |_, _, _| {})?;
    let key: String = open(&db)?.query_row("SELECT path_key FROM files", [], |r| r.get(0))?;
    let search = |offset| {
        command(
            &db,
            "search",
            json!({"query":"云软件","offset":offset,"limit":1}),
        )
    };
    assert_eq!(search(0)?["total"], 3);
    save_rules(&db, &key, &json!({"indexFormula":true}))?;
    let first = search(0)?;
    assert_eq!(first["total"], 4);
    assert_eq!(first["groups"][0]["empty"], json!([]));
    let last = search(3)?;
    assert_eq!(last["items"][0]["matchedColumns"], json!(["计算"]));
    Ok(())
}

#[test]
fn sheet_scope_reads_in_index_order_without_buffering_projected_rows() -> Fallible<()> {
    let c = Connection::open_in_memory()?;
    c.execute_batch(include_str!("../../schema.sql"))?;
    let restrictions = [sheet_scope_sql("seq.sheet_id")];
    let scope = json!([{"fileId":1,"sheet":"机会"},{"fileId":3,"sheet":"机会"}]);
    for sql in [
        scan_sql("active_rows", &restrictions, false, false),
        browse::block_sql(&restrictions),
    ] {
        let plan = c
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?
            .query_map([scope.to_string()], |r| r.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .join("\n");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        assert!(plan.contains("SEARCH seq USING COVERING INDEX"), "{plan}");
    }
    let plan = c
        .prepare(&format!("EXPLAIN QUERY PLAN {}", browse::IDS))?
        .query_map([1, 200, 90_000], |r| r.get::<_, String>(3))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .join("\n");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    assert!(plan.contains("SEARCH rows USING COVERING INDEX"), "{plan}");
    Ok(())
}

#[test]
fn scoped_browse_matches_full_scan_across_blocks_pins_and_schemas() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("inputs");
    fs::create_dir(&root)?;
    for i in 0..3 {
        let mut book = Workbook::new();
        let target = book.add_worksheet().set_name("机会")?;
        let late = if i == 2 { "经办" } else { "负责人" };
        target.write_row(0, 0, ["机会点编码", "全空", late, "区域"])?;
        for n in 1..=5 {
            target.write_string(n, 0, format!("OP{i}{n}"))?;
            target.write_row(n, 1, ["　", if n == 5 { "0" } else { "" }, "北区"])?;
        }
        book.save(root.join(format!("{i}.xlsx")))?;
    }
    let db = dir.path().join("sample.db");
    crate::database::unlock(&db, String::new());
    init(&db)?;
    assert_eq!(sync(&db, Some(&root), |_, _, _| {})?.rows, 15);
    command(&db, "add", json!({"query":"OP11","kind":"pin"}))?;
    let catalog = command(&db, "catalog", json!({}))?;
    let scope: Vec<_> = list(&catalog)
        .iter()
        .map(|s| json!({"fileId":s["fileId"],"sheet":s["sheet"]}))
        .collect();
    assert_eq!(scope.len(), 3);
    for (mode, n) in [("sheet", 3), ("schema", 2), ("union", 1)] {
        for offset in [0, 4, 9, 14, 15, 16] {
            let mut a = json!({"sheetScope":scope,"groupBy":mode,"offset":offset,"limit":3,
                "unionBase":["区域","其他表字段","负责人"]});
            let run = |args| -> Fallible<Value> {
                let mut r = command(&db, "search", args)?;
                let obj = r.as_object_mut().unwrap();
                obj.remove("queryId");
                obj.remove("tookMs");
                Ok(r)
            };
            let fast = run(a.clone())?;
            assert_eq!(fast["total"], 15);
            assert_eq!(list(&fast["groups"]).len(), n);
            let mut home = a.clone();
            home.as_object_mut().unwrap().remove("sheetScope");
            assert_eq!(run(home.clone())?, fast, "home {mode} offset={offset}");
            for group in list(&fast["groups"]) {
                home["group"] = group["key"].clone();
                let page = run(home.clone())?;
                assert_eq!(page["total"], group["count"]);
                let mut check = home.clone();
                check["sourceFilters"] = json!([{"column":"区域","values":["北区"]}]);
                assert_eq!(page, run(check)?, "group {mode} offset={offset}");
            }
            // This filter accepts every fixture row but forces a per-cell scan.
            a["sourceFilters"] = json!([{"column":"区域","values":["北区"]}]);
            assert_eq!(fast, run(a)?, "{mode} offset={offset}");
        }
    }
    assert!(
        open(&db)?
            .coverage()
            .unwrap()
            .hits
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
    );
    crate::database::lock(&db);
    Ok(())
}

#[test]
fn column_coverage_follows_revision_scope_and_library_session() -> Fallible<()> {
    use std::sync::atomic::Ordering::Relaxed;
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("inputs");
    fs::create_dir(&root)?;
    let file = root.join("机会.csv");
    fs::write(&file, "编码,区域,负责人,复核人\n10,东,,\n20,西,小王,\n")?;
    let db = dir.path().join("sample.db");
    crate::database::unlock(&db, String::new());
    init(&db)?;
    sync(&db, Some(&root), |_, _, _| {})?;
    let args = || -> Fallible<Value> {
        let catalog = command(&db, "catalog", json!({}))?;
        let first = &catalog[0];
        Ok(
            json!({"sheetScope":[{"fileId":first["fileId"],"sheet":first["sheet"]}],
            "limit":1,"groupBy":"sheet","readSessionIds":[]}),
        )
    };
    let check = |a: Value, expected: Value| -> Fallible<()> {
        let result = command(&db, "search", a)?;
        assert_eq!(result["groups"][0]["empty"], expected);
        Ok(())
    };
    let previous = open(&db)?;
    let cache = previous.coverage().unwrap();
    check(args()?, json!(["复核人"]))?;
    let mut page = args()?;
    page["offset"] = 1.into();
    check(page, json!(["复核人"]))?;
    assert_eq!(cache.hits.load(Relaxed), 1);
    let mut filtered = args()?;
    filtered["query"] = "东".into();
    check(filtered, json!(["负责人", "复核人"]))?;
    let mut visible = args()?;
    visible["visibleOnly"] = true.into();
    check(visible, json!(["复核人"]))?;
    assert_eq!(cache.hits.load(Relaxed), 1);
    fs::write(&file, "编码,区域,负责人,复核人\n10,东,,\n20,西,,新复核人\n")?;
    sync(&db, Some(&root), |_, _, _| {})?;
    check(args()?, json!(["负责人"]))?;
    assert_eq!(cache.hits.load(Relaxed), 1);
    crate::database::lock(&db);
    crate::database::unlock(&db, String::new());
    assert!(previous.coverage().is_none());
    check(args()?, json!(["负责人"]))?;
    let current = open(&db)?.coverage().unwrap();
    assert_eq!(current.hits.load(Relaxed), 0);
    assert!(!std::sync::Arc::ptr_eq(&cache, &current));
    crate::database::lock(&db);
    Ok(())
}

#[test]
fn scoped_totals_respect_history_offline_and_disabled_sources() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("inputs");
    fs::create_dir(&root)?;
    fs::write(
        root.join("客户.csv"),
        "编码,客户名称,地区\nC01,甲公司,北区\nC02,乙公司,南区\n",
    )?;
    let db = dir.path().join("sample.db");
    init(&db)?;
    assert_eq!(sync(&db, Some(&root), |_, _, _| {})?.rows, 2);
    let catalog = command(&db, "catalog", json!({}))?;
    let id = &catalog[0]["fileId"];
    let check = |history: bool, online: bool, n: usize| -> Fallible<()> {
        let r = command(
            &db,
            "search",
            json!({"fileId":id,"history":history,"onlineOnly":online}),
        )?;
        assert_eq!(r["total"], n);
        assert_eq!(list(&r["items"]).len(), n);
        assert_eq!(list(&r["groups"]).is_empty(), n == 0);
        assert_eq!(list(&r["sheetCounts"]).is_empty(), n == 0);
        Ok(())
    };
    check(false, true, 2)?;
    let c = open(&db)?;
    c.execute("UPDATE files SET state='offline'", [])?;
    check(false, false, 2)?;
    check(false, true, 0)?;
    c.execute("UPDATE files SET state='missing'", [])?;
    check(false, false, 0)?;
    check(true, false, 2)?;
    c.execute("UPDATE workspaces SET enabled=0", [])?;
    check(true, false, 0)?;
    Ok(())
}

#[test]
fn empty_columns_cover_all_matching_pages_and_ignore_nonmatches() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("inputs");
    fs::create_dir(&root)?;
    for i in 0..3 {
        let mut book = Workbook::new();
        let target = book.add_worksheet().set_name("机会")?;
        target.write_row(0, 0, ["机会点编码", "全空", "后页有值", "仅其他行", "区域"])?;
        for n in 1..=6 {
            let late = if n == 6 { "0" } else { "" };
            target.write_row(n, 0, ["OP-555", "　", late, "", "北区"])?;
        }
        target.write_row(7, 0, ["OP-444", "", "", "其他", "南区"])?;
        book.save(root.join(format!("{i}.xlsx")))?;
    }
    let db = dir.path().join("sample.db");
    init(&db)?;
    assert_eq!(sync(&db, Some(&root), |_, _, _| {})?.rows, 21);
    let catalog = command(&db, "catalog", json!({}))?;
    let scope: Vec<_> = list(&catalog)
        .iter()
        .map(|s| json!({"fileId":s["fileId"],"sheet":s["sheet"]}))
        .collect();
    assert_eq!(scope.len(), 3);
    let mut args = json!({"query":"","groupBy":"sheet","sheetScope":&scope[1..],"limit":2,"quick":true,"enhancements":["pinyin"]});
    let quick = command(&db, "search", args.clone())?;
    assert!(quick["total"].is_null());
    assert_eq!(quick["groups"][0]["empty"], json!([]));
    args["quick"] = false.into();
    args["offset"] = 6.into();
    let page = command(&db, "search", args.clone())?;
    assert_eq!(page["total"], 14);
    assert_ne!(page["items"][0]["fileId"], page["items"][1]["fileId"]);
    for group in list(&page["groups"]) {
        assert_eq!(group["empty"], json!(["全空"]));
        assert_eq!(group["count"], 7);
    }
    let mut single = args.clone();
    single["fileId"] = scope[1]["fileId"].clone();
    single["sheetScope"] = Value::Null;
    single["offset"] = 0.into();
    assert_eq!(command(&db, "search", single.clone())?["total"], 7);
    single["sourceFilters"] = json!([{"column":"区域","values":["北区"]}]);
    let filtered = command(&db, "search", single)?;
    assert_eq!(filtered["total"], 6);
    assert_eq!(filtered["groups"][0]["empty"], json!(["全空", "仅其他行"]));
    args["offset"] = 0.into();
    args["linkedCell"] =
        json!({"source":scope[0],"column":"机会点编码","value":"OP-555","matchMode":"exact"});
    for (mode, n) in [("sheet", 2), ("schema", 1), ("union", 1)] {
        args["groupBy"] = mode.into();
        let page = command(&db, "search", args.clone())?;
        assert_eq!(page["total"], 12);
        assert_eq!(list(&page["groups"]).len(), n);
        for group in list(&page["groups"]) {
            assert_eq!(group["empty"], json!(["全空", "仅其他行"]));
        }
    }
    Ok(())
}

#[test]
fn switching_sheets_cancels_only_the_old_screen() -> Fallible<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("switch.db");
    init(&db)?;
    let old = json!({"screenId": 9001,"query":""});
    command(&db, "cancel_screen", old.clone())?;
    assert!(command(&db, "search", old).unwrap_err().contains("取消"));
    assert_eq!(
        command(&db, "search", json!({"screenId":9002,"query":""}))?["total"],
        0
    );
    assert_eq!(command(&db, "search", json!({"query":""}))?["total"], 0);
    Ok(())
}
