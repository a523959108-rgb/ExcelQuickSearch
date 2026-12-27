use super::*;

type ExportedRows = (usize, Vec<(Vec<String>, Vec<String>)>);

fn exported(c: &Connection, a: &Value, limit: usize, budget: usize) -> Fallible<ExportedRows> {
    let mut rows = vec![];
    let (_, total) = stream::run(
        c,
        a,
        Some(&mut |hit| {
            rows.push((hit.headers, hit.values));
            Ok(())
        }),
        limit,
        budget,
    )?;
    Ok((total, rows))
}

#[test]
fn windows_preserve_counts_pages_and_export_in_both_directions() -> Fallible<()> {
    let (_dir, db, mut a) = field_tests::fixture()?;
    let c = open(&db)?;
    a["limit"] = 2.into();
    for reverse in [false, true] {
        if reverse {
            let saved = a["source"].take();
            a["source"] = a["target"].take();
            a["target"] = saved;
            for pair in a["checks"].as_array_mut().unwrap() {
                let name = pair["source"].take();
                pair["source"] = pair["target"].take();
                pair["target"] = name;
            }
        }
        for status in [
            "all",
            "one",
            "many",
            "none",
            "blank",
            "different",
            "same",
            "bothBlank",
        ] {
            a["status"] = status.into();
            for unique in [true, false] {
                a["uniqueTargets"] = unique.into();
                for offset in [0, 2, 7, 99] {
                    a["offset"] = offset.into();
                    let expected = align(&c, &a)?;
                    // One byte forces one source per window and no retained
                    // target positions. The other budget keeps some positions.
                    for budget in [1, 2048] {
                        let (actual, _) = stream::run(&c, &a, None, 0, budget)?;
                        assert_eq!(
                            actual, expected,
                            "{reverse} {status} {unique} {offset} {budget}"
                        );
                    }
                }
                let expected = exported(&c, &a, usize::MAX, accelerated::BUDGET)?;
                a["expectedRows"] = expected.0.into();
                assert_eq!(exported(&c, &a, usize::MAX, 1)?, expected);
                let (count, first) = exported(&c, &a, 2, 2048)?;
                assert_eq!(count, expected.0);
                assert_eq!(first, expected.1[..expected.1.len().min(2)]);
                a["expectedRows"] = (expected.0 + 1).into();
                assert!(exported(&c, &a, 2, 1).is_err());
                a["expectedRows"] = Value::Null;
            }
        }
    }
    Ok(())
}

#[test]
fn restricted_scan_preserves_sparse_target_positions() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("source.db");
    let mut source_rows = "机会点编码,金额,地区\nＯＰ-１,1,北区\n".to_owned();
    for n in 0..30 {
        source_rows.push_str(&format!("skip-{n},2,南区\n"));
    }
    source_rows.push_str("OP-1,2,南区\nOP-1,0,北区\nOP-2,3,北区\n");
    fs::write(tmp.path().join("A.csv"), source_rows)?;
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    sheet
        .write(0, 0, "机会点编/名称")?
        .write(0, 1, "金额")?
        .write(0, 2, "备注")?
        .write(0, 3, "内部")?
        .set_column_hidden(3)?;
    for i in 1..=3000 {
        let key = if i % 3 == 0 {
            "OP-1 / 甲".to_owned()
        } else {
            format!("OTHER-{i}")
        };
        sheet
            .write(i, 0, key)?
            .write(i, 1, i % 1000)?
            .write(i, 3, "不应显示")?;
        if i % 3 != 0 || i == 3 {
            sheet.write(i, 2, "非空")?;
        }
    }
    sheet.set_row_hidden(3)?;
    book.save(tmp.path().join("B.xlsx"))?;
    init(&db)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    let cat = command(&db, "catalog", json!({}))?;
    let source = list(&cat).iter().find(|s| s["file"] == "A.csv").unwrap();
    let target = list(&cat).iter().find(|s| s["file"] == "B.xlsx").unwrap();
    let mut a = json!({"source":source,"target":target,"visibleOnly":true,
        "query":"北区","sourceFilters":[{"column":"地区","values":["北区"]}],
        "checks":[{"source":"金额","target":"金额"}],"hideEmpty":true,"limit":5});
    a["source"]["column"] = "机会点编码".into();
    a["target"]["column"] = "机会点编/名称".into();
    let c = open(&db)?;
    let expected = align(&c, &a)?;
    assert_eq!(expected["details"], 1998);
    assert_eq!(expected["distinct"], 999);
    assert_eq!(expected["total"], 1999);
    assert_eq!(expected["same"], 2);
    assert_eq!(expected["empty"], json!(["备注", "内部"]));
    assert_eq!(expected["items"][0]["sourceCount"], 2);
    assert_eq!(expected["items"][0]["targetRow"], 7);
    assert_eq!(expected["items"][0]["right"][3], "");
    for status in ["all", "same", "different", "none"] {
        a["status"] = status.into();
        for unique in [false, true] {
            a["uniqueTargets"] = unique.into();
            for offset in [0, 996, 1995] {
                a["offset"] = offset.into();
                let expected = align(&c, &a)?;
                // A single source window. The lower budget cannot cache
                // positions for the complete 999-row duplicate run.
                for budget in [4096, 32768] {
                    assert_eq!(stream::run(&c, &a, None, 0, budget)?.0, expected);
                }
            }
            assert_eq!(
                exported(&c, &a, 6, 4096)?,
                exported(&c, &a, 6, accelerated::BUDGET)?
            );
        }
    }
    // Cross the boundary with the same primary key but a different tuple.
    // The first source excludes one equal target. A later source introduces
    // precisely that row, which must be the last entry of the unique page.
    let mut split = a.clone();
    split["status"] = "different".into();
    split["sourceFilters"] = Value::Null;
    split["query"] = Value::Null;
    split["uniqueTargets"] = true.into();
    split["offset"] = 998.into();
    let expected = align(&c, &split)?;
    assert_eq!(expected["total"], 999);
    assert_eq!(expected["items"][0]["sourceRow"], 33);
    assert_eq!(expected["items"][0]["targetRow"], 2002);
    assert_eq!(expected["items"][0]["sourceCount"], 3);
    assert_eq!(stream::run(&c, &split, None, 0, 16384)?.0, expected);

    a["checks"] = Value::Null;
    a["status"] = "all".into();
    a["uniqueTargets"] = true.into();
    assert_eq!(
        exported(&c, &a, 6, 1)?,
        exported(&c, &a, 6, accelerated::BUDGET)?
    );
    Ok(())
}

#[test]
fn encrypted_windows_can_page_and_export_with_query_only() -> Fallible<()> {
    let (tmp, db, mut a) = field_tests::fixture()?;
    let encrypted = tmp.path().join("加密.db");
    crate::database::duplicate(&db, &encrypted, Some("private"))?;
    crate::database::unlock(&encrypted, "private".into());
    a["status"] = "different".into();
    a["uniqueTargets"] = true.into();
    a["offset"] = 2.into();
    a["limit"] = 1.into();
    {
        let c = open(&encrypted)?;
        c.pragma_update(None, "query_only", true)?;
        let expected = align(&c, &a)?;
        assert_eq!(expected["total"], 5);
        assert_eq!(stream::run(&c, &a, None, 0, 1)?.0, expected);
        let (count, rows) = exported(&c, &a, usize::MAX, 1)?;
        assert_eq!((count, rows.len()), (5, 5));
    }
    crate::database::lock(&encrypted);
    Ok(())
}
