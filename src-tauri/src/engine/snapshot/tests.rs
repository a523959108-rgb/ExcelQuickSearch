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
