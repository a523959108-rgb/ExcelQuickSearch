use super::*;

pub(crate) fn fixture() -> Fallible<(tempfile::TempDir, std::path::PathBuf, Value)> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("test.db");
    fs::write(tmp.path().join("A.csv"), "CRM机会点编码,金额,负责人,区域\n001,100,甲,北\n001,200,乙,南\n002,,丙,北\n003,,,北\n004,10,丁,北\n,30,戊,北\n005,001,小王,北\n006,0,,北\n")?;
    fs::write(tmp.path().join("B.csv"), "机会点编码,合同金额,销售,备注\n001,100,甲,\n002,0,丙,\n001,100,乙,\n001,200,乙,有值\n003,,,\n005,1,小王,\n006,0,,\n1,100,甲,\n,30,戊,\n")?;
    init(&db)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    let cat = command(&db, "catalog", json!({}))?;
    let info = command(&db, "get", json!({}))?;
    let side = |file: &str| list(&cat).iter().find(|s| s["file"] == file).unwrap();
    let mut a = json!({
        "dbId":info["dbId"], "revision":info["revision"],
        "source":side("A.csv"), "target":side("B.csv"),
        "checks":[{"source":"金额","target":"合同金额"},{"source":"负责人","target":"销售"}],
        "hideEmpty": true
    });
    a["source"]["column"] = "CRM机会点编码".into();
    a["target"]["column"] = "机会点编码".into();
    Ok((tmp, db, a))
}

#[test]
fn field_checks_do_not_treat_matching_keys_as_equal_values() -> Fallible<()> {
    let (_tmp, db, mut a) = fixture()?;
    let page = command(&db, "align", a.clone())?;
    assert_eq!(page["details"], 10);
    assert_eq!(page["total"], 12);
    assert_eq!(page["one"], 4);
    assert_eq!(page["many"], 2);
    assert_eq!(page["blank"], 1);
    assert_eq!(page["none"], 1);
    assert_eq!(page["different"], 6);
    assert_eq!(page["same"], 3);
    assert_eq!(page["bothBlank"], 1);
    let items = list(&page["items"]);
    assert_eq!(items[1]["changed"], json!([1]));
    assert_eq!(items[2]["changed"], json!([0, 1]));
    assert_eq!(items[6]["verdict"], "different");
    assert_eq!(items[7]["verdict"], "bothBlank");
    assert!(items[8]["verdict"].is_null() && items[9]["verdict"].is_null());
    assert_eq!(items[10]["left"][1], "001");
    assert_eq!(items[10]["verdict"], "different");
    a["status"] = "different".into();
    a["limit"] = 1.into();
    let expected = [
        (2, 4, 2),
        (2, 5, 3),
        (3, 2, 1),
        (3, 4, 2),
        (4, 3, 1),
        (8, 7, 1),
    ];
    for (offset, (left, right, ordinal)) in expected.into_iter().enumerate() {
        a["offset"] = offset.into();
        let page = command(&db, "align", a.clone())?;
        assert_eq!(page["total"], 6);
        assert_eq!(page["distinct"], 5);
        let item = &page["items"][0];
        assert_eq!(item["sourceRow"], left);
        assert_eq!(item["targetRow"], right);
        assert_eq!(item["ordinal"], ordinal);
        assert_eq!(item["verdict"], "different");
    }
    Ok(())
}

#[test]
fn checked_filter_deduplicates_only_qualifying_rows_and_respects_empty_columns() -> Fallible<()> {
    let (_tmp, db, mut a) = fixture()?;
    a["status"] = "different".into();
    a["uniqueTargets"] = true.into();
    let page = command(&db, "align", a.clone())?;
    assert_eq!(page["details"], 6);
    assert_eq!(page["distinct"], 5);
    assert_eq!(page["total"], 5);
    // The first target equals the first source, but differs from the second.
    // De-duplicating by key before applying the value filter would lose it.
    assert_eq!(page["items"][2]["sourceRow"], 3);
    assert_eq!(page["items"][2]["targetRow"], 2);
    assert_eq!(page["items"][2]["sourceCount"], 2);
    a["uniqueTargets"] = false.into();
    a["sourceFilters"] = json!([{"column":"区域","values":["北"]}]);
    a["status"] = "same".into();
    let same = command(&db, "align", a.clone())?;
    assert_eq!(same["total"], 2);
    assert_eq!(same["empty"], json!(["备注"]));
    assert_eq!(same["different"], 4);
    assert_eq!(same["bothBlank"], 1);
    a["status"] = "different".into();
    a["limit"] = 1.into();
    assert_eq!(command(&db, "align", a.clone())?["empty"], json!([]));
    a["status"] = "bothBlank".into();
    let blank = command(&db, "align", a.clone())?;
    assert_eq!(blank["empty"], json!(["合同金额", "销售", "备注"]));
    assert_eq!(blank["items"][0]["targetRow"], 6);
    for checks in [
        json!([]),
        json!(false),
        json!([{"source":"金额","target":"错列"}]),
        json!([{"source":"金额","target":"销售"},{"source":"金额","target":"销售"}]),
    ] {
        a["checks"] = checks;
        assert!(command(&db, "align", a.clone()).is_err());
    }
    Ok(())
}

#[test]
fn checked_export_preserves_values_and_detail_scope_across_pages() -> Fallible<()> {
    use calamine::{open_workbook, Reader, Xlsx};
    let (tmp, db, mut a) = fixture()?;
    let output = tmp.path().join("导出差异.xlsx");
    a["status"] = "different".into();
    a["offset"] = 3.into();
    a["limit"] = 1.into();
    a["expectedRows"] = 6.into();
    a["sourceColumns"] = json!(["CRM机会点编码", "金额", "负责人"]);
    a["targetColumns"] = json!(["机会点编码", "合同金额", "销售"]);
    let args = json!({"alignment":a});
    let preview = crate::output::command(&db, "export_preview", json!({"args":args}))?;
    assert_eq!(preview["total"], 6);
    let request =
        json!({"args":args,"stamp":preview["stamp"],"format":"xlsx","settings":{"format":"xlsx"}});
    assert_eq!(
        crate::output::export_book(&db, &output, request.clone())?,
        6
    );
    let mut workbook: Xlsx<_> = open_workbook(&output)?;
    let range = workbook.worksheet_range("核对差异")?;
    let rows: Vec<Vec<String>> = range
        .rows()
        .map(|row| row.iter().map(ToString::to_string).collect())
        .collect();
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[0][5], "核对结果");
    assert_eq!(rows[0][6], "差异字段");
    assert_eq!(
        rows[1],
        [
            "2",
            "001",
            "100",
            "甲",
            "匹配多条",
            "有差异",
            "负责人 → 销售",
            "4",
            "001",
            "100",
            "乙"
        ]
    );
    assert_eq!(rows[6][2], "001");
    assert_eq!(rows[6][9], "1");
    let mut changed = request.clone();
    changed["args"]["alignment"]["revision"] = (-1).into();
    let invalid = tmp.path().join("不应保存.xlsx");
    assert!(crate::output::export_book(&db, &invalid, changed).is_err());
    assert!(!invalid.exists());
    a["status"] = "all".into();
    a["expectedRows"] = 12.into();
    let mut sampled = 0;
    let total = crate::engine::visit_alignment(&db, &a, 6, &mut |_| {
        sampled += 1;
        assert!(sampled <= 6, "preview expanded extra pairs");
        Ok(())
    })?;
    assert_eq!((total, sampled), (12, 6));
    let args = json!({"alignment":a});
    let preview = crate::output::command(&db, "export_preview", json!({"args":args}))?;
    assert_eq!(preview["total"], 12);
    assert_eq!(preview["groups"][0]["count"], 12);
    assert_eq!(list(&preview["first"]).len(), 6);
    let request =
        json!({"args":args,"stamp":preview["stamp"],"format":"xlsx","settings":{"format":"xlsx"}});
    let output = tmp.path().join("导出全部.xlsx");
    assert_eq!(crate::output::export_book(&db, &output, request)?, 12);
    let mut workbook: Xlsx<_> = open_workbook(&output)?;
    let range = workbook.worksheet_range("批量比对")?;
    assert_eq!(range.height(), 13);
    assert_eq!(range[(12, 5)].to_string(), "一致");
    let mut changed = args.clone();
    changed["alignment"]["expectedRows"] = 11.into();
    assert!(crate::output::command(&db, "export_preview", json!({"args":changed})).is_err());
    let mut all = vec![];
    visit_selected(&db, &args, &mut |h| {
        all.push(h.values);
        Ok(())
    })?;
    assert_eq!(all.len(), 12);
    assert_eq!(all[7][5], "双方全空");
    assert_eq!(all[8][4], "未匹配");
    assert_eq!(all[8][5], "未核对");
    assert_eq!(all[9][4], "主键空");
    assert_eq!(all[9][7], "");
    Ok(())
}

#[test]
fn checked_unique_export_keeps_the_first_qualifying_source_only() -> Fallible<()> {
    let (_tmp, db, mut a) = fixture()?;
    a["status"] = "different".into();
    a["uniqueTargets"] = true.into();
    a["sourceColumns"] = json!(["金额", "负责人"]);
    a["targetColumns"] = json!(["合同金额", "销售"]);
    let collect = |scope: &Value| -> Fallible<Vec<Hit>> {
        let mut rows = vec![];
        visit_selected(&db, &json!({"alignment":scope}), &mut |h| {
            rows.push(h);
            Ok(())
        })?;
        Ok(rows)
    };
    let hits = collect(&a)?;
    let pairs: Vec<_> = hits
        .iter()
        .map(|h| (&h.values[0][..], &h.values[6][..]))
        .collect();
    assert_eq!(
        pairs,
        [("2", "4"), ("2", "5"), ("3", "2"), ("4", "3"), ("8", "7")]
    );
    assert_eq!(hits[2].values[5], "金额 → 合同金额、负责人 → 销售");
    assert_eq!(hits[4].values[1], "001");
    assert_eq!(hits[4].values[7], "1");
    a["checks"] = Value::Null;
    a["status"] = "all".into();
    let hits = collect(&a)?;
    assert_eq!(hits.len(), 7);
    assert_eq!(
        hits[0].headers,
        ["目标行号", "目标 · 合同金额", "目标 · 销售"]
    );
    assert_eq!(hits[0].values, ["2", "100", "甲"]);
    Ok(())
}

#[test]
fn checked_fields_respect_original_visibility_and_keep_literal_text() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("test.db");
    let mut book = rust_xlsxwriter::Workbook::new();
    for name in ["主表", "目标"] {
        let ws = book.add_worksheet();
        ws.set_name(name)?
            .write(0, 0, "编码")?
            .write(0, 1, "负责人")?;
        for (i, v) in ["甲", "Ab", "Ａ", "001", "1.00"].iter().enumerate() {
            ws.write(i as u32 + 1, 0, format!("{i:03}"))?
                .write(i as u32 + 1, 1, *v)?;
        }
        if name == "目标" {
            ws.set_column_hidden(1)?;
            for (i, v) in [" 甲　", "ab", "A", "1", "1"].iter().enumerate() {
                ws.write(i as u32 + 1, 1, *v)?;
            }
        }
    }
    book.save(tmp.path().join("隐藏列.xlsx"))?;
    init(&db)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    let cat = command(&db, "catalog", json!({}))?;
    let mut a = json!({"source":cat[0],"target":cat[1],"visibleOnly":true,"checks":[{"source":"负责人","target":"负责人"}]});
    a["source"]["column"] = "编码".into();
    a["target"]["column"] = "编码".into();
    assert!(command(&db, "align", a.clone())
        .unwrap_err()
        .contains("仅原表可见区域"));
    let mut masked = a.clone();
    let info = command(&db, "get", json!({}))?;
    masked["dbId"] = info["dbId"].clone();
    masked["revision"] = info["revision"].clone();
    masked["targetColumns"] = json!(["编码", "负责人"]);
    masked["checks"] = Value::Null;
    let mut checked = 0;
    visit_selected(&db, &json!({"alignment":masked}), &mut |hit| {
        let idx = hit
            .headers
            .iter()
            .position(|h| h == "目标 · 负责人")
            .unwrap();
        assert!(hit.values[idx].is_empty());
        checked += 1;
        Ok(())
    })?;
    assert_eq!(checked, 5);
    a["visibleOnly"] = false.into();
    let full = command(&db, "align", a.clone())?;
    assert_eq!(full["same"], 1);
    assert_eq!(full["different"], 4);
    a["checks"] = Value::Null;
    let keys = command(&db, "align", a)?;
    assert_eq!(keys["total"], 5);
    assert!(keys.get("different").is_none());
    assert!(keys["items"][0].get("verdict").is_none());
    Ok(())
}
