use super::*;
use std::path::PathBuf;

fn source() -> Res<(tempfile::TempDir, PathBuf, PathBuf)> {
    let dir = tempfile::tempdir().map_err(err)?;
    let root = dir.path().join("来源");
    let file = root.join("明细.csv");
    let db = dir.path().join("索引.db");
    fs::create_dir(&root).map_err(err)?;
    fs::write(
        &file,
        "编号,客户,金额,内部\nA001,甲公司,100,备注甲\nA002,乙公司,200,备注乙\n",
    )
    .map_err(err)?;
    init(&db)?;
    sync(&db, Some(&root), |_, _, _| {})?;
    Ok((dir, db, file))
}

fn collect(db: &Path, columns: Value) -> Res<Value> {
    let h = &search(db, "A001", 0, 1)?.items[0];
    command(
        db,
        "keys",
        json!({"fileId":h.file_id,"sheet":h.sheet,"block":h.block,"keyColumns":["编号"]}),
    )?;
    let page = command(db, "search", json!({"query":"A001"}))?;
    let group = text(&page["groups"][0]["key"]);
    let args = json!({"kind":"collection","groupName":"报价","note":"待确认","query":"A001",
        "selection":{"all":true,"columns":{(group):columns}}});
    assert_eq!(command(db, "add", args.clone())?["added"], 1);
    assert_eq!(collection(db)?[0]["projection"], columns);
    Ok(args)
}

fn collection(db: &Path) -> Res<Value> {
    command(db, "snapshots", json!({"kind":"collection"}))
}

fn write_contracts(path: &Path, rows: u32, cost: i32, amount: i32) -> Fallible<()> {
    let mut book = rust_xlsxwriter::Workbook::new();
    let sheet = book.add_worksheet();
    sheet
        .set_name("合同")?
        .write_row(0, 0, ["合同编号", "内部成本", "金额"])?;
    for i in 1..=rows {
        sheet
            .write(i, 0, format!("HT-{i:03}"))?
            .write(i, 1, if i == 2 { 96 } else { cost })?
            .write(i, 2, if i == 2 { 120 } else { amount })?;
    }
    sheet.set_column_hidden(1)?.set_row_hidden(2)?;
    // A second sheet would also match both hidden terms if the scope widened.
    book.add_worksheet()
        .set_name("其他")?
        .write_row(0, 0, ["合同编号", "内部成本", "金额"])?
        .write_row(1, 0, ["HT-002", "96", "120"])?;
    book.save(path)?;
    Ok(())
}

#[test]
fn p01_manual_candidates_inherit_visibility_before_search_counts_and_paging() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("演示.xlsx");
    let db = tmp.path().join("索引.db");
    write_contracts(&path, 2, 80, 100)?;
    init(&db)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    for kind in ["pin", "collection"] {
        let capture = json!({"kind":kind,"query":"HT-001","visibleOnly":true});
        assert_eq!(command(&db, "add", capture)?["added"], 1);
    }
    let id = pins(&db)?[0].id;
    let candidates = |id: i64, query: &str, offset: usize| {
        // Even forged search options cannot remove the restriction or switch sheets.
        command(
            &db,
            "snapshot_candidates",
            json!({"id":id,"query":query,"limit":1,"offset":offset,
            "visibleOnly":false,"fileId":0,"sheet":"其他","history":true,"quick":true}),
        )
    };
    let masked = |row: &Value| {
        assert_eq!(row["sheet"], "合同");
        assert_eq!(row["values"][1], "");
        assert_eq!(row["types"][1], "empty");
        assert!(row["meta"]["raw"][1].is_null());
        assert_eq!(row["meta"]["visibleOnly"], true);
    };
    let initial = candidates(id, "", 0)?;
    assert_eq!(initial["total"], 1);
    assert_eq!(initial["hasMore"], false);
    assert_eq!(initial["items"][0]["values"], json!(["HT-001", "", "100"]));
    masked(&initial["items"][0]);
    masked(&candidates(number(&collection(&db)?[0]["id"])?, "", 0)?["items"][0]);
    for query in ["HT-002", "96", "80", "内部成本:80"] {
        let hidden = candidates(id, query, 0)?;
        assert_eq!(hidden["items"], json!([]));
        assert_eq!(hidden["total"], 0);
        assert_eq!(hidden["hasMore"], false);
    }
    let report = command(&db, "check", json!({"ids":[id]}))?;
    assert_eq!(report[0]["status"], "ambiguous");
    masked(&report[0]["candidates"][0]);
    let hidden = command(&db, "search", json!({"query":"HT-002","sheet":"合同"}))?;
    assert!(command(
        &db,
        "refresh",
        json!({"id":id,"candidateId":hidden["items"][0]["id"],"manual":true})
    )
    .is_err());

    write_contracts(&path, 4, 80, 100)?;
    sync(&db, None, |_, _, _| {})?;
    assert!(command(
        &db,
        "snapshot_candidates",
        json!({"id":id,"revision":initial["revision"]})
    )
    .is_err());
    for (offset, code) in ["HT-001", "HT-003", "HT-004"].iter().enumerate() {
        let page = candidates(id, "HT-", offset)?;
        assert_eq!(page["total"], 3);
        assert_eq!(page["hasMore"], offset < 2);
        assert_eq!(page["items"][0]["values"][0], *code);
        masked(&page["items"][0]);
    }
    let picked = &candidates(id, "", 1)?["items"][0];
    masked(picked);
    command(
        &db,
        "refresh",
        json!({"id":id,"candidateId":picked["id"],"manual":true}),
    )?;
    let updated = &pins(&db)?[0];
    assert_eq!(updated.values, ["HT-003", "", "100"]);
    assert!(candidates(-1, "", 0).is_err());
    fs::remove_file(path)?;
    sync(&db, None, |_, _, _| {})?;
    assert!(candidates(id, "", 0).is_err());
    Ok(())
}

#[test]
fn p01_hidden_sheet_is_excluded_only_for_visible_snapshots() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("资料.xlsx");
    let db = tmp.path().join("索引.db");
    let publish = |hidden: bool| -> Fallible<()> {
        let mut book = rust_xlsxwriter::Workbook::new();
        book.add_worksheet()
            .set_name("其他")?
            .write_row(0, 0, ["编号", "客户"])?;
        book.add_worksheet()
            .set_name("合同")?
            .set_hidden(hidden)
            .write_row(0, 0, ["编号", "客户"])?
            .write_row(1, 0, ["HT-001", "甲公司"])?;
        book.save(&path)?;
        Ok(())
    };
    init(&db)?;
    publish(false)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    // Index hidden sheets so both snapshots can exercise their own policy.
    save_rules(
        &db,
        &key(&canonical_path(&path)?),
        &json!({"includeHidden":true,"blocks":[]}),
    )?;
    for (group, visible) in [("可见", true), ("全部", false)] {
        command(
            &db,
            "add",
            json!({"kind":"pin","groupName":group,
            "query":"HT-001","visibleOnly":visible}),
        )?;
    }
    publish(true)?;
    sync(&db, None, |_, _, _| {})?;
    let snapshots = pins(&db)?;
    assert_eq!(snapshots.len(), 2);
    let visible = snapshots[0].id;
    let full = snapshots[1].id;
    assert!(snapshots[0].stale && !snapshots[1].stale);
    assert_eq!(
        command(&db, "snapshot_candidates", json!({"id":visible}))?["total"],
        0
    );
    let page = command(
        &db,
        "snapshot_candidates",
        json!({"id":full,"query":"HT-001"}),
    )?;
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["pinId"], full);
    let checked = command(&db, "check", json!({"ids":[visible,full]}))?;
    assert_eq!(checked[0]["candidates"], json!([]));
    assert_eq!(
        checked[1]["candidates"][0]["values"],
        json!(["HT-001", "甲公司"])
    );
    assert!(command(
        &db,
        "refresh",
        json!({"id":visible,"candidateId":page["items"][0]["id"],"manual":true})
    )
    .is_err());
    Ok(())
}

#[test]
fn p02_visible_pin_ignores_only_hidden_values_and_tracks_visible_changes() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("演示.xlsx");
    let db = tmp.path().join("索引.db");
    write_contracts(&path, 2, 80, 100)?;
    init(&db)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    let h = &search(&db, "HT-001", 0, 1)?.items[0];
    command(
        &db,
        "keys",
        json!({"fileId":h.file_id,"sheet":h.sheet,"block":h.block,
        "keyColumns":["合同编号"]}),
    )?;
    command(
        &db,
        "add",
        json!({"kind":"pin","query":"HT-001","visibleOnly":true}),
    )?;
    let id = pins(&db)?[0].id;
    let check = || command(&db, "check", json!({"ids":[id]}));
    let current = || -> Fallible<()> {
        assert!(!pins(&db)?[0].stale);
        let report = check()?;
        assert_eq!(report[0]["status"], "unchanged");
        assert_eq!(report[0]["changedColumns"], json!([]));
        assert_eq!(report[0]["candidates"][0]["values"][1], "");
        assert_eq!(search(&db, "HT-001", 0, 1)?.items[0].pin_id, Some(id));
        let c = open(&db)?;
        // The desktop jump uses the same join as the search and snapshot list.
        let sql = concat!(
            "SELECT count(*) FROM active_rows a JOIN snapshots p ON ",
            include_str!("matches.sql"),
            " WHERE p.id=?1"
        );
        assert_eq!(c.query_row(sql, [id], |r| r.get::<_, i64>(0))?, 1);
        Ok(())
    };
    current()?;
    write_contracts(&path, 2, 91234, 100)?;
    assert_eq!(sync(&db, None, |_, _, _| {})?.updated, 1);
    current()?;
    write_contracts(&path, 2, 91234, 1999)?;
    sync(&db, None, |_, _, _| {})?;
    assert!(pins(&db)?[0].stale);
    assert!(!search(&db, "HT-001", 0, 1)?.items[0].pinned);
    let report = check()?;
    assert_eq!(report[0]["status"], "modified");
    assert_eq!(report[0]["changedColumns"], json!(["金额"]));
    assert_eq!(
        report[0]["candidates"][0]["values"],
        json!(["HT-001", "", "1999"])
    );
    command(
        &db,
        "refresh",
        json!({"id":id,"candidateId":report[0]["candidates"][0]["id"]}),
    )?;
    current()?;
    Ok(())
}

#[test]
fn p02_column_order_has_confirmable_status_and_preserves_fields_and_notes() -> Fallible<()> {
    let (_dir, db, file) = source()?;
    collect(&db, json!(["客户", "金额"]))?;
    command(
        &db,
        "add",
        json!({"kind":"pin","query":"A001","note":"请复核"}),
    )?;
    let id = pins(&db)?[0].id;
    let other = number(&collection(&db)?[0]["id"])?;
    let check = || command(&db, "check", json!({"ids":[id,other]}));
    assert_eq!(check()?[0]["status"], "unchanged");
    fs::write(&file, "编号,金额,客户,内部\nA001,100,甲公司,备注甲\n")?;
    sync(&db, None, |_, _, _| {})?;
    assert!(pins(&db)?[0].stale);
    assert!(!search(&db, "A001", 0, 1)?.items[0].pinned);
    for report in list(&check()?) {
        assert_eq!(report["status"], "reordered");
        assert_eq!(report["changedColumns"], json!([]));
        assert_eq!(report["moved"], false);
        assert!(text(&report["reason"]).contains("列顺序"));
        command(
            &db,
            "refresh",
            json!({"id":report["id"],"candidateId":report["candidates"][0]["id"]}),
        )?;
    }
    let pin = &pins(&db)?[0];
    assert!(!pin.stale);
    assert_eq!(pin.note, "请复核");
    assert_eq!(pin.headers, ["编号", "金额", "客户", "内部"]);
    assert_eq!(collection(&db)?[0]["projection"], json!(["客户", "金额"]));
    assert_eq!(check()?[0]["status"], "unchanged");
    assert_eq!(search(&db, "A001", 0, 1)?.items[0].pin_id, Some(id));
    fs::write(&file, "编号,客户,金额,内部\nA001,甲公司,1999,备注甲\n")?;
    sync(&db, None, |_, _, _| {})?;
    let report = check()?;
    assert_eq!(report[0]["status"], "modified");
    assert_eq!(report[0]["changedColumns"], json!(["金额"]));
    Ok(())
}

#[test]
fn renamed_fields_need_an_explicit_mapping_and_keep_copies_independent() -> Res<()> {
    let (_dir, db, file) = source()?;
    let mut args = collect(&db, json!(["客户", "金额"]))?;
    args["collectionConflict"] = "saveCopy".into();
    assert_eq!(command(&db, "add", args)?["added"], 1);
    fs::write(
        &file,
        "编号,金额（元）,客户,内部,新增\nA001,999,甲公司,备注甲,额外\n",
    )
    .map_err(err)?;
    sync(&db, None, |_, _, _| {})?;
    let before = collection(&db)?;
    let id = &before[1]["id"];
    let check = &command(&db, "check", json!({"ids":[id]}))?[0];
    assert_eq!(check["status"], "modified");
    let mut update = json!({"id":id,"candidateId":check["candidates"][0]["id"]});
    assert!(command(&db, "refresh", update.clone())
        .unwrap_err()
        .contains("金额"));
    for invalid in [
        json!([{"from":"金额","to":"客户"}]),
        json!([{"from":"金额","to":"不存在"}]),
        json!([{"from":"金额"}]),
        json!([{"from":"金额","to":"金额（元）"},{"from":"金额","to":"内部"}]),
        json!([{"from":"金额","to":"金额（元）"},{"from":"客户","to":"新增"}]),
        json!([{"from":"金额","to":"金额（元）"},{"from":"内部","to":"内部"}]),
    ] {
        update["fieldMappings"] = invalid;
        assert!(command(&db, "refresh", update.clone()).is_err());
    }
    assert_eq!(collection(&db)?, before);
    update["fieldMappings"] = json!([{"from":"金额","to":"金额（元）"}]);
    command(&db, "refresh", update)?;
    init(&db)?;
    let after = collection(&db)?;
    assert_eq!(after[0], before[0]);
    assert_eq!(after[1]["id"], *id);
    assert_eq!(after[1]["projection"], json!(["客户", "金额（元）"]));
    assert_eq!(after[1]["values"][1], "999");
    assert_eq!(after[1]["groupName"], "报价");
    assert_eq!(after[1]["note"], "待确认");
    assert_eq!(after[1]["stale"], false);
    assert_eq!(
        command(&db, "check", json!({"ids":[id]}))?[0]["status"],
        "unchanged"
    );
    Ok(())
}

#[test]
fn already_broken_projection_can_be_repaired_without_exposing_other_fields() -> Res<()> {
    let (_dir, db, _) = source()?;
    collect(&db, json!(["金额"]))?;
    let id = &collection(&db)?[0]["id"];
    // Emulate a snapshot saved by an older version after a rename.
    command(&db, "edit", json!({"id":id,"projection":["原金额"]}))?;
    let check = &command(&db, "check", json!({"ids":[id]}))?[0];
    assert_eq!(check["status"], "unchanged");
    assert_eq!(collection(&db)?[0]["stale"], true);
    let mut update = json!({"id":id,"candidateId":check["candidates"][0]["id"],
        "fieldMappings":[{"from":"原金额","to":null}]});
    assert!(command(&db, "refresh", update.clone()).is_err());
    assert_eq!(collection(&db)?[0]["projection"], json!(["原金额"]));
    update["fieldMappings"][0]["to"] = "金额".into();
    command(&db, "refresh", update)?;
    assert_eq!(collection(&db)?[0]["projection"], json!(["金额"]));
    assert_eq!(collection(&db)?[0]["stale"], false);
    Ok(())
}

#[test]
fn legacy_full_row_stays_bounded_to_original_columns() -> Fallible<()> {
    let h = Hit {
        headers: vec!["客户".into(), "金额".into()],
        ..Hit::default()
    };
    let mut next = Hit {
        headers: vec!["金额".into(), "客户".into(), "内部".into()],
        ..Hit::default()
    };
    assert_eq!(
        refreshed_columns(&h, &next, &Value::Null)?,
        ["客户", "金额"]
    );
    next.headers.remove(0);
    assert!(refreshed_columns(&h, &next, &Value::Null).is_err());
    assert_eq!(
        refreshed_columns(&h, &next, &json!([{"from":"金额","to":null}]))?,
        ["客户"]
    );
    Ok(())
}

#[test]
fn horizontal_move_invalidates_both_pin_and_search_until_confirmed() -> Res<()> {
    let (_dir, db, file) = source()?;
    let save = |left: u32| -> Res<()> {
        let path = &parser::command(&db, "files", json!({}))?[0];
        let load = parser::command(&db, "load", json!({"path":path}))?;
        let rules = json!({"blocks":[{"sheet":"CSV","blockKey":"国内","firstCol":left,
            "lastCol":left+3,"headerRow":1,"lastRow":3,"depth":1,"businessKeyColumns":["编号"]}]});
        parser::command(
            &db,
            "save",
            json!({"path":path,"before":load["rules"],"rules":rules}),
        )?;
        Ok(())
    };
    save(1)?;
    command(
        &db,
        "add",
        json!({"query":"公司","kind":"pin","note":"原备注"}),
    )?;
    let original = pins(&db)?;
    assert_eq!(original.len(), 2);
    let id = original[0].id;
    assert_eq!(search(&db, "A001", 0, 1)?.items[0].pin_id, Some(id));
    fs::write(
        &file,
        ",编号,客户,金额,内部\n,A001,甲公司,100,备注甲\n,A002,乙公司,200,备注乙\n",
    )
    .map_err(err)?;
    save(2)?;
    let check = &command(&db, "check", json!({"ids":[id]}))?[0];
    assert_eq!(check["status"], "moved");
    assert!(pins(&db)?[0].stale);
    assert!(!search(&db, "A001", 0, 1)?.items[0].pinned);
    command(
        &db,
        "refresh",
        json!({"id":id,"candidateId":check["candidates"][0]["id"]}),
    )?;
    let updated = pins(&db)?;
    assert_eq!(updated[0].id, id);
    assert_eq!(updated[0].row, original[0].row);
    assert_eq!(updated[0].first_col, 2);
    assert_eq!(updated[0].key_columns, ["编号"]);
    assert_eq!(updated[0].note, "原备注");
    assert_eq!(updated[0].values, original[0].values);
    assert!(!updated[0].stale);
    assert_eq!(updated[1].id, original[1].id);
    assert!(updated[1].stale);
    assert_eq!(search(&db, "A001", 0, 1)?.items[0].pin_id, Some(id));
    assert_eq!(
        command(&db, "add", json!({"query":"A001","kind":"pin"}))?["skipped"],
        1
    );
    Ok(())
}
