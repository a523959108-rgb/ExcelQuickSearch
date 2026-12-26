use super::*;
use std::path::PathBuf;

const ORIGINAL: &str = "销售清单\n编号,客户,金额\nA001,甲公司,100\nA002,乙公司,200\n";
const REPLACED: &str = "销售清单\n编号,客户,金额\nA001,丙公司,999\nA002,乙公司,200\n";
fn setup() -> Res<(tempfile::TempDir, PathBuf, PathBuf, PathBuf)> {
    let dir = tempfile::tempdir().map_err(err)?;
    let root = dir.path().join("来源");
    let db = dir.path().join("查询.db");
    fs::create_dir_all(root.join("本月")).map_err(err)?;
    fs::create_dir_all(root.join("上月")).map_err(err)?;
    let target = root.join("本月/销售.csv");
    let other = root.join("上月/销售.csv");
    fs::write(&target, ORIGINAL).map_err(err)?;
    fs::write(&other, "编号,客户\nZ999,老客户\n").map_err(err)?;
    init(&db)?;
    sync(&db, Some(&root), |_, _, _| {})?;
    let target = PathBuf::from(canonical_path(&target).map_err(err)?);
    let rules = json!({"blocks":[{"sheet":"CSV","blockKey":"清单","firstCol":1,"lastCol":3,
        "headerRow":2,"lastRow":4,"depth":1,"businessKeyColumns":["编号"]}]});
    let before = parser::command(&db, "load", json!({"path":target}))?;
    parser::command(
        &db,
        "save",
        json!({"path":target,"before":before["rules"],"rules":rules}),
    )?;
    command(
        &db,
        "add",
        json!({"query":"甲公司","kind":"pin","note":"待确认"}),
    )?;
    command(&db, "add", json!({"query":"甲公司","kind":"collection"}))?;
    Ok((dir, db, target, other))
}

fn replace_preserving_stamp(path: &Path, value: &str) -> Fallible<()> {
    let original = fs::metadata(path)?;
    assert_eq!(original.len() as usize, value.len());
    fs::write(path, value)?;
    let file = fs::File::options().write(true).open(path)?;
    file.set_modified(original.modified()?)?;
    assert_eq!(fs::metadata(path)?.modified()?, original.modified()?);
    Ok(())
}

#[test]
fn force_reads_only_the_requested_file_and_preserves_rules_and_snapshots() -> Fallible<()> {
    let (_temp, db, target, other) = setup()?;
    let pin = &pins(&db)?[0];
    let old_other = &search(&db, "老客户", 0, 1)?.items[0];
    let rules = parser::command(&db, "load", json!({"path":target}))?["rules"].clone();
    replace_preserving_stamp(&target, REPLACED)?;
    replace_preserving_stamp(&other, "编号,客户\nZ999,新客户\n")?;
    init(&db)?;
    let s = sync(&db, None, |_, _, _| {})?;
    assert_eq!((s.skipped, s.updated), (2, 0));
    assert_eq!(search(&db, "甲公司", 0, 5)?.items.len(), 1);
    let ws = command(&db, "workspaces", json!({}))?;
    let args = json!({"fileId":pin.file_id,"dbId":ws["dbId"],"revision":ws["revision"]});
    command(&db, "retry", args.clone())?;
    assert!(command(&db, "retry", args).is_err());
    assert!(search(&db, "甲公司", 0, 5)?.items.is_empty());
    let fresh = &search(&db, "丙公司", 0, 5)?.items[0];
    assert_eq!((fresh.file_id, fresh.row), (pin.file_id, 3));
    assert_eq!(fresh.block, "清单");
    assert_eq!(fresh.key_columns, ["编号"]);
    assert_eq!(fresh.values[2], "999");
    assert!(!fresh.stale);
    assert_eq!(
        parser::command(&db, "load", json!({"path":target}))?["rules"],
        rules
    );
    assert_eq!(search(&db, "老客户", 0, 1)?.items[0].id, old_other.id);
    assert!(search(&db, "新客户", 0, 5)?.items.is_empty());
    let retained = &pins(&db)?[0];
    assert_eq!(retained.values, pin.values);
    assert_eq!(retained.note, "待确认");
    assert!(retained.stale);
    assert_eq!(
        command(&db, "check", json!({"ids":[pin.id]}))?[0]["status"],
        "modified"
    );
    let collection = command(&db, "snapshots", json!({"kind":"collection"}))?;
    assert_eq!(collection[0]["values"][2], "100");
    assert_eq!(collection[0]["stale"], true);
    Ok(())
}

#[test]
fn retry_rejects_a_different_library_or_disabled_workspace() -> Fallible<()> {
    let (_temp, db, target, _) = setup()?;
    let pin = &pins(&db)?[0];
    replace_preserving_stamp(&target, REPLACED)?;
    let args = json!({"fileId":pin.file_id});
    assert!(command(&db, "retry", json!({"fileId":pin.file_id,"dbId":"other"})).is_err());
    for enabled in [false, true] {
        command(
            &db,
            "toggle",
            json!({"id":pin.workspace_id,"enabled":enabled}),
        )?;
        if !enabled {
            assert!(command(&db, "retry", args.clone()).is_err());
        }
    }
    assert_eq!(search(&db, "甲公司", 0, 5)?.items.len(), 1);
    assert!(search(&db, "丙公司", 0, 5)?.items.is_empty());
    command(&db, "retry", args)?;
    assert_eq!(search(&db, "丙公司", 0, 5)?.items.len(), 1);
    Ok(())
}

#[test]
fn a_failed_retry_marks_the_retained_data_old_until_a_successful_read() -> Fallible<()> {
    let (_temp, db, target, _) = setup()?;
    let pin = &pins(&db)?[0];
    let args = json!({"fileId":pin.file_id});
    fs::write(&target, "坏表\n")?;
    assert!(command(&db, "retry", args.clone()).is_err());
    let retained = &search(&db, "甲公司", 0, 5)?.items[0];
    assert!(retained.stale);
    assert_eq!(retained.state, "error");
    assert_eq!(
        command(&db, "search", json!({"query":"甲公司","onlineOnly":true}))?["total"],
        0
    );
    assert_eq!(
        command(&db, "check", json!({"ids":[pin.id]}))?[0]["status"],
        "unverified"
    );
    fs::write(&target, REPLACED)?;
    command(&db, "retry", args)?;
    assert!(!search(&db, "丙公司", 0, 5)?.items[0].stale);
    assert!(search(&db, "甲公司", 0, 5)?.items.is_empty());
    Ok(())
}

#[test]
fn failed_retries_never_restore_deleted_history_to_default_results() -> Fallible<()> {
    let (_temp, db, target, _) = setup()?;
    let pin = &pins(&db)?[0];
    let args = json!({"fileId":pin.file_id});
    command(&db, "set", json!({"keepHistory":true}))?;
    fs::remove_file(&target)?;
    sync(&db, None, |_, _, _| {})?;
    assert!(search(&db, "甲公司", 0, 5)?.items.is_empty());
    for corrupt in [false, true] {
        if corrupt {
            fs::write(&target, "坏表\n")?;
        }
        assert!(command(&db, "retry", args.clone()).is_err());
        assert!(search(&db, "甲公司", 0, 5)?.items.is_empty());
        let old = command(&db, "search", json!({"query":"甲公司","history":true}))?;
        assert_eq!(old["items"][0]["state"], "missing");
        assert_eq!(old["items"][0]["stale"], true);
        assert_eq!(
            command(&db, "check", json!({"ids":[pin.id]}))?[0]["status"],
            "missing"
        );
    }
    fs::write(&target, REPLACED)?;
    command(&db, "retry", args)?;
    assert_eq!(search(&db, "丙公司", 0, 5)?.items.len(), 1);
    assert!(search(&db, "甲公司", 0, 5)?.items.is_empty());
    Ok(())
}

#[test]
fn a_returned_file_can_repair_its_header_without_reviving_history() -> Fallible<()> {
    let (_temp, db, target, _) = setup()?;
    let pin = &pins(&db)?[0];
    let args = json!({"fileId":pin.file_id});
    let editable = || -> Res<bool> {
        let paths = parser::command(&db, "files", json!({}))?;
        Ok(list(&paths).iter().any(|path| path == &json!(target)))
    };
    command(&db, "set", json!({"keepHistory":true}))?;
    fs::remove_file(&target)?;
    sync(&db, None, |_, _, _| {})?;
    assert!(command(&db, "retry", args.clone()).is_err());
    assert!(!editable()?);
    assert!(parser::command(&db, "load", json!({"path":target})).is_err());
    assert!(stats(&db)?.issues.is_empty());

    // The original title row is now gone. The old rule no longer finds 编号.
    fs::write(&target, REPLACED.trim_start_matches("销售清单\n"))?;
    assert!(command(&db, "retry", args.clone()).is_err());
    assert!(search(&db, "甲公司", 0, 5)?.items.is_empty());
    assert!(search(&db, "丙公司", 0, 5)?.items.is_empty());
    assert!(editable()?);
    assert_eq!(stats(&db)?.issues.len(), 1);
    // Removing a failed replacement must not erase a previous retained copy.
    command(&db, "set", json!({"keepHistory":false}))?;
    fs::remove_file(&target)?;
    assert!(sync(&db, None, |_, _, _| {})?.issues.is_empty());
    assert!(!editable()?);
    let old = command(&db, "search", json!({"query":"甲公司","history":true}))?;
    assert_eq!(old["items"][0]["state"], "missing");
    fs::write(&target, REPLACED.trim_start_matches("销售清单\n"))?;
    assert_eq!(sync(&db, None, |_, _, _| {})?.issues.len(), 1);
    let original = parser::command(&db, "load", json!({"path":target}))?["rules"].clone();
    let mut repaired = original.clone();
    repaired["blocks"][0]["headerRow"] = json!(1);
    repaired["blocks"][0]["lastRow"] = json!(3);
    parser::command(
        &db,
        "save",
        json!({"path":target,"before":original,"rules":repaired}),
    )?;
    assert!(stats(&db)?.issues.is_empty());
    assert!(search(&db, "甲公司", 0, 5)?.items.is_empty());
    let fresh = &search(&db, "丙公司", 0, 5)?.items[0];
    assert_eq!((fresh.file_id, fresh.row), (pin.file_id, 2));
    assert_eq!(fresh.key_columns, ["编号"]);
    assert!(!fresh.stale);
    assert_eq!(pins(&db)?[0].note, "待确认");
    Ok(())
}

#[test]
fn legacy_errors_from_before_a_deletion_do_not_reopen_a_missing_file() -> Fallible<()> {
    let (_temp, db, target, _) = setup()?;
    let pin = &pins(&db)?[0];
    command(&db, "set", json!({"keepHistory":true}))?;
    fs::remove_file(&target)?;
    sync(&db, None, |_, _, _| {})?;
    open(&db)?.execute(
        "UPDATE files SET error_msg='原文件已经损坏',last_attempt_ms=10,missing_since_ms=20 WHERE id=?1",
        [pin.file_id],
    )?;
    assert!(stats(&db)?.issues.is_empty());
    let ws = command(&db, "workspaces", json!({}))?;
    let file = list(&ws["files"])
        .iter()
        .find(|f| f["id"] == pin.file_id)
        .unwrap();
    assert_eq!(file["error"], "");
    assert!(parser::command(&db, "load", json!({"path":target})).is_err());
    command(&db, "set", json!({"keepHistory":false}))?;
    sync(&db, None, |_, _, _| {})?;
    let old = command(&db, "search", json!({"query":"甲公司","history":true}))?;
    assert_eq!(old["items"][0]["state"], "missing");
    Ok(())
}
