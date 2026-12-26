//! End-to-end checks use the same commands and synthetic files as the desktop build.
use super::*;
use std::path::PathBuf;
use std::time::Instant;

fn noop(_: usize, _: usize, _: &str) {}
fn sample(s: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../samples")
        .join(s)
}
fn database(root: &Path) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sample.db");
    init(&db).unwrap();
    sync(&db, Some(root), noop).unwrap();
    (dir, db)
}

#[test]
fn editable_quick_conditions_are_atomic_and_local_to_the_library() -> Res<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let db = dir.path().join("old.db");
    init(&db)?;
    let aliases = json!([{"name":"机会点","columns":["机会点编码","机会点编/名称"]}]);
    let old = command(&db, "set", json!({"aliases":aliases}))?;
    assert!(old.get("quickConditions").is_none());
    let first = json!([{"name":"机会点","query":"机会点:"},{"name":"ID","query":"订单号：＝"}]);
    command(&db, "set", json!({"quickConditions":first}))?;
    let edited = json!([{"name":"北区机会","query":"分区:=北区 (机会点:OP | 项目:合同)"},{"name":"ID","query":"订单号:="}]);
    command(&db, "set", json!({"quickConditions":edited}))?;
    for invalid in [
        json!([{"name":" ","query":"客户:"}]),
        json!([{"name":"客户","query":""}]),
        json!([{"name":"ID","query":"订单:"},{"name":"ｉｄ","query":"合同:"}]),
        json!([{"name":"北区","query":"(分区:北区 |"}]),
        json!([{"name":"客户","query":":="}]),
    ] {
        assert!(command(&db, "set", json!({"quickConditions":invalid})).is_err());
    }
    let saved = command(&db, "get", json!({}))?;
    assert_eq!(saved["quickConditions"], edited);
    assert_eq!(saved["aliases"], aliases);
    assert_eq!(saved["revision"], old["revision"]);
    let other = dir.path().join("other.db");
    init(&other)?;
    assert!(command(&other, "get", json!({}))?
        .get("quickConditions")
        .is_none());
    for value in [json!([]), Value::Null] {
        command(&db, "set", json!({"quickConditions":value}))?;
        assert_eq!(command(&db, "get", json!({}))?["quickConditions"], value);
    }
    Ok(())
}

#[test]
fn reconcile_and_detail_preserve_order() -> Res<()> {
    let (_dir, db) = database(&sample("01_索引源"));
    let mut a = json!({"entries":["云岚科技有限公司","松潮数码有限公司","星湾工业有限公司","云岚科技有限公司","栖川物流有限公司"],
        "sheet":"合同清单","columnFilter":"客户全称","mode":"reconcile","matchMode":"exact","returnColumns":["合同编号"]});
    let r = command(&db, "batch", a.clone())?;
    assert_eq!(r["inputRows"], 5);
    assert_eq!(r["uniqueCount"], 4);
    assert_eq!(r["total"], 4);
    assert_eq!(r["detailCount"], 6);
    assert_eq!(r["unmatchedKeywords"], json!(["星湾工业有限公司"]));
    assert_eq!(list(&r["matchedKeywords"]).len(), 3);
    assert_eq!(r["main"][3]["duplicate"], true);
    for (i, (n, word)) in [(2, ""), (1, "HT-003"), (0, ""), (2, ""), (1, "HT-004")]
        .into_iter()
        .enumerate()
    {
        assert_eq!(r["main"][i]["count"], n);
        assert_eq!(r["main"][i]["output"], json!([word]));
    }
    a["part"] = "detail".into();
    let rows = selected(&db, a.clone())?;
    assert_eq!(
        rows.iter().filter_map(|h| h.input_row).collect::<Vec<_>>(),
        [1, 1, 2, 4, 4, 5]
    );
    let mut streamed = Vec::new();
    visit_selected(&db, &a, &mut |h| {
        streamed.push(h);
        Ok(())
    })?;
    assert_eq!(
        streamed
            .iter()
            .map(|h| (&h.id, &h.matched_keywords, h.input_row, &h.values))
            .collect::<Vec<_>>(),
        rows.iter()
            .map(|h| (&h.id, &h.matched_keywords, h.input_row, &h.values))
            .collect::<Vec<_>>()
    );
    a["offset"] = 2.into();
    a["limit"] = 2.into();
    let page = command(&db, "batch", a.clone())?;
    assert_eq!(page["total"], 6);
    assert_eq!(page["items"][0]["inputRow"], 2);
    assert_eq!(page["items"][1]["inputRow"], 4);
    assert_eq!(
        page["items"][1]["matchedKeywords"],
        json!(["云岚科技有限公司"])
    );
    a["part"] = "main".into();
    a["entries"].as_array_mut().unwrap().insert(2, "".into());
    let rows = selected(&db, a)?;
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[2].values[2], "空行");
    assert_eq!(rows[5].values[4], "HT-004");
    let r = command(
        &db,
        "batch",
        json!({"entries":["HT-001","HT-00","-001"],"matchMode":"contains","sheet":"合同清单"}),
    )?;
    assert_eq!(r["total"], 6);
    assert_eq!(r["detailCount"], 8);
    Ok(())
}
#[test]
fn filter_sort_select_beyond_page_and_summarize() -> Res<()> {
    let (_dir, db) = database(&sample("01_索引源"));
    let mut a = json!({"query":"批次青禾","filters":[{"column":"地区","value":"华东","exact":true}],"sort":{"column":"发货编号","desc":true},"limit":1});
    let r = command(&db, "search", a.clone())?;
    assert_eq!(r["total"], 49);
    assert!(list(&r["groups"][0]["empty"]).contains(&json!("补充说明")));
    let key = text(&r["groups"][0]["key"]);
    let ids = command(&db, "ids", a.clone())?;
    assert_eq!(list(&ids).len(), 49);
    a["selection"] = json!({"ids":[ids[48],ids[0]],"columns":{(key):["地区","发货编号","件数"]}});
    let hits = selected(&db, a.clone())?;
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].values, ["华东", "FH-245", "5"]);
    assert_eq!(hits[1].values, ["华东", "FH-005", "5"]);
    let r = command(&db, "summarize", a.clone())?;
    assert_eq!(r["rows"], 2);
    assert_eq!(r["byUnit"][0]["sum"], 10.);
    a["selection"] = json!({"ranges":[{"group":key,"first":47,"last":48,"columns":["地区"]}],"except":[ids[47]]});
    let hits = selected(&db, a.clone())?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].headers, ["地区"]);
    let last = ids[48].to_string();
    let first = ids[0].to_string();
    a["selection"] = json!({"ids":[ids[48],ids[0]],"columns":{(key):["地区","发货编号","件数"]},
        "cells":{(first):["地区"],(last):["件数"]}});
    let hits = selected(&db, a.clone())?;
    assert_eq!(hits[0].values, ["华东", ""]);
    assert_eq!(hits[0].types[1], "empty");
    assert!(hits[0].meta["raw"][1].is_null());
    assert_eq!(hits[1].values, ["", "5"]);
    a["kind"] = "collection".into();
    assert_eq!(command(&db, "add", a.clone())?["added"], 2);
    a["collectionConflict"] = "appendFields".into();
    a["selection"]["cells"] = Value::Null;
    assert_eq!(command(&db, "add", a.clone())?["added"], 2);
    let saved = command(&db, "snapshots", json!({"kind":"collection"}))?;
    assert_eq!(list(&saved[0]["projection"]).len(), 3);
    a["collectionConflict"] = "saveCopy".into();
    assert_eq!(command(&db, "add", a.clone())?["added"], 2);
    let saved = command(&db, "snapshots", json!({"kind":"collection"}))?;
    assert_eq!(list(&saved).len(), 4);
    Ok(())
}
#[test]
fn snapshots_follow_confirmed_key_only() -> Res<()> {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("合同.xlsx");
    fs::copy(sample("01_索引源/02_合同台账.xlsx"), &path).unwrap();
    let (_dir, db) = database(temp.path());
    let h = &search(&db, "HT-001", 0, 1)?.items[0];
    let keys = command(
        &db,
        "keys",
        json!({"fileId":h.file_id,"sheet":h.sheet,"block":h.block,"keyColumns":["合同编号"]}),
    )?;
    assert_eq!(keys["duplicates"], 0);
    let r = command(&db, "search", json!({"query":"HT-001|HT-005"}))?;
    let mut a = json!({"kind":"pin","query":"HT-001|HT-005","selection":{"all":true},"revision":r["revision"],"dbId":r["dbId"],"note":"基线"});
    assert_eq!(command(&db, "add", a.clone())?["added"], 2);
    assert_eq!(command(&db, "add", a.clone())?["skipped"], 2);
    a["kind"] = "collection".into();
    assert_eq!(command(&db, "add", a.clone())?["added"], 2);
    init(&db)?;
    let originals = pins(&db)?;
    assert_eq!(originals[0].row, 5);
    fs::copy(sample("02_替换样本/02_合同台账.xlsx"), &path).unwrap();
    assert_eq!(sync(&db, None, noop)?.updated, 1);
    assert!(command(&db, "add", a).is_err());
    let reports = command(
        &db,
        "check",
        json!({"ids":[originals[0].id,originals[1].id]}),
    )?;
    let m = &reports[0];
    assert_eq!(m["status"], "modified", "{reports}");
    assert_eq!(m["moved"], true);
    assert!(
        list(&m["changedColumns"]).contains(&json!("金额（元）")),
        "{}",
        m["changedColumns"]
    );
    assert_eq!(m["candidates"][0]["row"], 8);
    assert_eq!(reports[1]["status"], "missing");
    assert_eq!(pins(&db)?[0].row, 5);
    command(
        &db,
        "refresh",
        json!({"id":originals[0].id,"candidateId":m["candidates"][0]["id"]}),
    )?;
    assert_eq!(pins(&db)?[0].row, 8);
    assert_eq!(pins(&db)?[0].note, "基线");
    assert_eq!(
        command(&db, "snapshots", json!({"kind":"collection"}))?[0]["row"],
        5
    );
    Ok(())
}

#[test]
fn old_duplicate_does_not_silently_become_unique() -> Res<()> {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("业务键.csv");
    fs::write(&path, "合同号,客户\nEQ0001,华东公司\nEQ0001,西南公司\n").unwrap();
    let (_d, db) = database(temp.path());
    let h = &search(&db, "华东", 0, 1)?.items[0];
    let keys = command(
        &db,
        "keys",
        json!({"fileId":h.file_id,"sheet":h.sheet,"block":h.block,"keyColumns":["合同号"]}),
    )?;
    assert!(keys["duplicates"].as_u64().unwrap() > 0);
    command(&db, "add", json!({"query":"华东","kind":"pin"}))?;
    fs::write(&path, "合同号,客户\nEQ0001,西南公司\n").unwrap();
    sync(&db, None, noop)?;
    let old = pins(&db)?;
    let check = command(&db, "check", json!({"ids":[old[0].id]}))?;
    assert_eq!(check[0]["status"], "ambiguous");
    assert!(command(
        &db,
        "refresh",
        json!({"id":old[0].id,"candidateId":check[0]["candidates"][0]["id"]})
    )
    .is_err());
    assert_eq!(pins(&db)?[0].values, ["EQ0001", "华东公司"]);
    Ok(())
}

#[test]
#[ignore = "先在仓库根目录运行 python tools/generate_stress.py"]
fn million_rows() -> Res<()> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../stress");
    let dir = tempfile::tempdir().map_err(err)?;
    let db = dir.path().join("benchmark.db");
    let encrypted = std::env::var("EQS_BENCH_ENCRYPTED").as_deref() == Ok("1");
    let pass = if encrypted {
        "EQS-压力测试-非业务库"
    } else {
        ""
    };
    eprintln!("加密 {encrypted}");
    crate::database::unlock(&db, pass.into());
    let start = Instant::now();
    init(&db)?;
    let n = sync(&db, Some(&base.join("01_仅扫描此目录")), noop)?;
    assert_eq!((n.files, n.rows), (10, 1_000_000), "{:?}", n.issues);
    crate::database::lock(&db);
    eprintln!(
        "写入 {:?} 数据库 {} MiB",
        start.elapsed(),
        fs::metadata(&db).unwrap().len() / 1_048_576
    );
    let start = Instant::now();
    crate::database::unlock(&db, pass.into());
    init(&db)?;
    eprintln!("重新打开含解锁 {:?}", start.elapsed());
    let start = Instant::now();
    init(&db)?;
    eprintln!("热挂载 {:?}", start.elapsed());
    let start = Instant::now();
    assert_eq!(sync(&db, None, noop)?.skipped, 10);
    eprintln!("增量跳过 {:?}", start.elapsed());
    fn p95(db: &Path, op: &str, args: &Value) -> Res<u128> {
        let mut samples = Vec::new();
        command(db, op, args.clone())?;
        for _ in 0..20 {
            let t = Instant::now();
            command(db, op, args.clone())?;
            samples.push(t.elapsed().as_micros());
        }
        eprintln!("20 样本 μs {samples:?}");
        samples.sort_unstable();
        Ok(samples[18])
    }
    for (q, count) in [
        ("流水号:LS-1000000", 1),
        ("核验码:Z9Q", 1),
        ("客户编号:000001", 100),
        ("流水号:4567", 300),
        ("区域:华东", 200_000),
        ("区域:华东 状态:待核对", 100_000),
    ] {
        let t = Instant::now();
        let result = command(&db, "search", json!({"query":q}))?;
        let exact = t.elapsed();
        assert_eq!(result["total"], count, "{q}");
        if q == "流水号:LS-1000000" {
            assert_eq!(result["items"][0]["row"], 100_001);
        }
        let latency = p95(&db, "search", &json!({"query":q,"quick":true}))?;
        eprintln!("{q}  共 {count} 行  完整计数 {exact:?}  首屏 P95 {latency} μs");
    }
    let lines = |file: &str| {
        fs::read_to_string(base.join("02_检查清单").join(file))
            .unwrap()
            .trim_start_matches('\u{feff}')
            .lines()
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let a = json!({"entries":lines("批量500词.txt"),"mode":"reconcile","columnFilter":"流水号","returnColumns":["客户编号"],"matchMode":"exact"});
    let b = command(&db, "batch", a.clone())?;
    assert_eq!(b["total"], 450);
    assert_eq!(list(&b["matchedKeywords"]).len(), 450);
    assert_eq!(b["unmatchedKeywords"], json!(lines("预期未命中50词.txt")));
    eprintln!("500 词回填 P95 {} μs", p95(&db, "batch", &a)?);
    crate::database::lock(&db);
    Ok(())
}
#[test]
fn encrypted_reopen_preserves_layout_and_page_ids() -> Res<()> {
    use crate::database::{lock, unlock};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("密文.db");
    unlock(&db, "虚构验证口令🔒".into());
    init(&db)?;
    let root = sample("01_索引源");
    assert_eq!(sync(&db, Some(&root), noop)?.rows, 269);
    let pref = command(
        &db,
        "set",
        json!({"mode":"reconcile","columns":{"sample":["地区","件数"]}}),
    )?;
    let q = json!({"query":"批次青禾","dbId":pref["dbId"],"revision":pref["revision"]});
    let first = command(&db, "search", q.clone())?;
    assert_eq!(list(&first["items"]).len(), 200);
    let id = first["items"][0]["id"].as_i64().unwrap();
    pin(&db, id)?;
    // Trigger a failed transaction on a pooled connection. No temp state should bleed.
    assert!(command(&db, "set", json!({"mode":"lookup","password":"禁止持久化"})).is_err());
    assert_eq!(command(&db, "get", json!({}))?["mode"], "reconcile");
    assert_eq!(
        open(&db)
            .map_err(err)?
            .query_row(
                "SELECT count(*) FROM sqlite_temp_schema WHERE type='table'",
                [],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        0
    );
    lock(&db);
    assert!(init(&db).is_err());
    unlock(&db, "虚构验证口令🔒".into());
    init(&db)?;
    assert_eq!(sync(&db, None, noop)?.skipped, 6);
    assert_eq!(command(&db, "get", json!({}))?, pref);
    assert_eq!(pins(&db)?.len(), 1);
    let mut q2 = q.clone();
    q2["offset"] = 200.into();
    let second = command(&db, "search", q2.clone())?;
    assert_eq!(list(&second["items"]).len(), 45);
    let ids = list(&first["items"])
        .iter()
        .chain(list(&second["items"]))
        .map(|r| r["id"].as_i64().unwrap())
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 245);
    let blank = dir.path().join("空白.db");
    init(&blank)?;
    assert!(command(&blank, "search", q).is_err());
    assert_eq!(command(&blank, "get", json!({}))?["mode"], "lookup");
    assert!(pins(&blank)?.is_empty());
    assert_eq!(
        command(&db, "search", json!({"query":"无此客户"}))?["total"],
        0
    );
    assert_eq!(command(&db, "search", q2)?["total"], 245);
    lock(&db);
    Ok(())
}

#[test]
fn aliases_and_candidate_results_are_separate() -> Res<()> {
    let (_dir, db) = database(&sample("01_索引源"));
    let a = json!({"aliases":[{"name":"机构","columns":["客户名称","客户全称","公司名称"]},
        {"name":"机构","columns":["合同编号"],"sheet":"合同清单"}],
        "abbr":{"云司":["云岚科技有限公司"]},"pinyin":{"云岚":"zhuan lan"}});
    command(&db, "set", a)?;
    assert_eq!(search(&db, "机构:云岚", 0, 50)?.items.len(), 3);
    assert_eq!(search(&db, "机构:HT-001", 0, 50)?.items.len(), 1);
    for (query, mode) in [
        ("zhuanlan", "pinyin"),
        ("zlkj", "initials"),
        ("云司", "abbr"),
        ("云蓝科技", "typo"),
        ("云岚公司", "subsequence"),
    ] {
        let a = json!({"query":format!("客户:{query}"),"enhancements":[mode]});
        let result = command(&db, "search", a.clone())?;
        assert_eq!(result["total"], 0);
        assert_eq!(result["suggestionCount"], 5, "{query}");
        assert!(!list(&result["suggestions"][0]["reasons"]).is_empty());
        assert!(selected(&db, a.clone())?.is_empty());
    }
    assert_eq!(
        command(
            &db,
            "batch",
            json!({"entries":["zlkj"],"matchMode":"exact","enhancements":["initials"]})
        )?["total"],
        0
    );
    Ok(())
}
#[test]
fn history_visibility_exclusions_and_relocation() -> Res<()> {
    let source = tempfile::tempdir().unwrap();
    let root = source.path().join("业务");
    fs::create_dir_all(&root).unwrap();
    let csv = root.join("来源.csv");
    fs::write(&csv, "标识,状态\nA-100,生效\n").unwrap();
    let (_d, db) = database(&root);
    let wid = stats(&db)?.roots[0].id;
    command(&db, "set", json!({"keepHistory":true}))?;
    let id = search(&db, "A-100", 0, 1)?.items[0].id;
    pin(&db, id)?;
    command(&db, "toggle", json!({"id":wid,"enabled":false}))?;
    assert_eq!(stats(&db)?.rows, 0);
    assert!(search(&db, "A-100", 0, 1)?.items.is_empty());
    command(&db, "toggle", json!({"id":wid,"enabled":true}))?;
    let out = root.join("导出.csv");
    fs::copy(&csv, &out).unwrap();
    exclude(&db, &out)?;
    fs::remove_file(&csv).unwrap();
    assert_eq!(sync(&db, None, noop)?.files, 0);
    assert!(search(&db, "A-100", 0, 1)?.items.is_empty());
    let v = command(&db, "search", json!({"query":"A-100","history":true}))?;
    assert_eq!(v["total"], 1);
    assert_eq!(v["items"][0]["state"], "missing");
    let target = source.path().join("迁移");
    fs::create_dir(&target).unwrap();
    fs::copy(&out, target.join("来源.csv")).unwrap();
    command(&db, "relocate", json!({"id":wid,"path":target}))?;
    assert_eq!(sync(&db, None, noop)?.rows, 1);
    let pin = pins(&db)?;
    assert_eq!(
        Path::new(&pin[0].path).parent().unwrap(),
        Path::new(&canonical_path(&target).map_err(err)?)
    );
    assert!(!pin[0].stale);
    Ok(())
}

#[test]
fn syntax_preserves_quoted_literals_and_reports_positions() {
    let mut hit = Hit {
        headers: vec!["备注".into()],
        values: vec!["=A".into()],
        ..Hit::default()
    };
    for expression in [r#"备注:"=A""#, "备注:＝＝A", "备注:==A"] {
        assert!(Query::parse(expression)
            .unwrap()
            .accepts(&mut hit, &json!({}), &json!({}), false));
    }
    assert!(Query::parse("云岚 | )")
        .unwrap_err()
        .contains("第 6 个字符"));
    assert!(Query::parse("云岚 \"").unwrap_err().contains("第 4 个字符"));
}

#[test]
fn targeted_write_with_identical_metadata_only_refreshes_one_source() -> Res<()> {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("一.csv");
    let b = tmp.path().join("二.csv");
    fs::write(&a, "标识,状态\nA-001,生效\n").unwrap();
    fs::copy(&a, &b).unwrap();
    let (_dir, db) = database(tmp.path());
    let time = a.metadata().unwrap().modified().unwrap();
    fs::write(&a, "标识,状态\nA-002,生效\n").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&a)
        .unwrap()
        .set_modified(time)
        .unwrap();
    assert_eq!(sync(&db, None, noop)?.skipped, 2);
    let s = sync_changed(&db, &[a], noop)?;
    assert_eq!((s.updated, s.skipped), (1, 1));
    assert_eq!(search(&db, "A-002", 0, 20)?.items.len(), 1);
    assert_eq!(search(&db, "A-001", 0, 20)?.items.len(), 1);
    Ok(())
}

#[test]
fn wrong_relocation_is_atomic() -> Res<()> {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("原目录");
    let b = tmp.path().join("相似目录");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(a.join("1.csv"), "标识,状态\nA-001,生效\n").unwrap();
    fs::write(a.join("2.csv"), "标识,状态\nB-001,生效\n").unwrap();
    let (_dir, db) = database(&a);
    let root = stats(&db)?.roots.remove(0);
    let h = search(&db, "A-001", 0, 1)?.items.remove(0);
    pin(&db, h.id)?;
    fs::copy(a.join("1.csv"), b.join("1.csv")).unwrap();
    let args = json!({"id":root.id,"path":b});
    for i in 0..2 {
        if i == 1 {
            fs::write(b.join("2.csv"), "标识,状态\nC-001,生效\n").unwrap();
        }
        assert!(command(&db, "relocate", args.clone()).is_err());
        assert_eq!(stats(&db)?.roots[0].path, root.path);
        assert_eq!(pins(&db)?[0].path, h.path);
        assert_eq!(search(&db, "B-001", 0, 1)?.items.len(), 1);
    }
    fs::copy(a.join("2.csv"), b.join("2.csv")).unwrap();
    command(&db, "relocate", args)?;
    assert_ne!(pins(&db)?[0].path, h.path);
    Ok(())
}

#[test]
fn repeated_keys_are_bounded_before_exporting_any_detail() -> Res<()> {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("明细.csv");
    let mut data = String::from("编号,字段\n");
    for n in 1..=1001 {
        data.push_str(&format!("{n},同一个词\n"));
    }
    fs::write(&a, data).unwrap();
    let (_dir, db) = database(tmp.path());
    let mut args = json!({"part":"detail","entries":vec!["同一个词";2000],"matchMode":"exact"});
    let mut rows = 0;
    let mut visit = |_: Hit| {
        rows += 1;
        Ok(())
    };
    let msg = visit_selected(&db, &args, &mut visit).unwrap_err();
    assert!(msg.contains("200 万"));
    args["inputRows"] = json!([71]);
    visit_selected(&db, &args, &mut visit)?;
    assert_eq!(rows, 1001);
    Ok(())
}

#[test]
#[ignore = "独立大表与目录压力测试"]
fn large_workbook_while_searching() -> Res<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let db = dir.path().join("large.db");
    let root = dir.path().join("单表与小文件");
    fs::create_dir(&root).map_err(err)?;
    for n in 0..1000 {
        let csv = format!("合同号,客户\nHT{n:06},小表样本\n");
        fs::write(root.join(format!("{n}.csv")), csv).map_err(err)?;
    }
    init(&db)?;
    assert_eq!(sync(&db, Some(&root), noop)?.rows, 1000);
    let t = Instant::now();
    let report = sync(&db, None, noop)?;
    eprintln!(
        "1000 个未变文件 {:?} 跳过 {} 解析 {}",
        t.elapsed(),
        report.skipped,
        report.updated
    );
    assert_eq!((report.skipped, report.updated), (1000, 0));
    {
        let mut wb = rust_xlsxwriter::Workbook::new();
        let ws = wb.add_worksheet_with_constant_memory();
        ws.write_string(0, 0, "合同号").map_err(err)?;
        ws.write_string(0, 1, "客户").map_err(err)?;
        for n in 1..=500_000 {
            ws.write_string(n, 0, format!("XL{n:06}")).map_err(err)?;
            ws.write_string(n, 1, "大表样本").map_err(err)?;
        }
        wb.save(root.join("large.xlsx")).map_err(err)?;
    }
    let t = Instant::now();
    let (send, recv) = std::sync::mpsc::channel();
    let (info, reads) = std::thread::scope(|scope| -> Res<_> {
        let path = &db;
        let task = scope.spawn(move || {
            sync(path, None, |_, _, name| {
                if name == "large.xlsx" {
                    let _ = send.send(());
                }
            })
        });
        recv.recv_timeout(std::time::Duration::from_secs(60))
            .map_err(err)?;
        let mut reads = 0usize;
        while !task.is_finished() && reads < 100 {
            let hits = search(&db, "HT000500", 0, 10)?;
            assert_eq!(hits.items.len(), 1);
            reads += 1;
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        Ok((task.join().unwrap()?, reads))
    })?;
    eprintln!(
        "单张 50 万行 XLSX 同步 {:?} 并发检索 {} 次",
        t.elapsed(),
        reads
    );
    assert!(reads > 0);
    assert_eq!(
        (info.skipped, info.updated, info.rows),
        (1000, 1, 501000),
        "{:?}",
        info.issues
    );
    let hits = search(&db, "XL500000", 0, 10)?;
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].row, 500_001);
    Ok(())
}

// Two header layouts, six sheets with 100 matching rows each. The first two
// intentionally duplicate every row. Another workbook reuses a sheet name.
fn stores() -> Res<(tempfile::TempDir, PathBuf, i64)> {
    let dir = tempfile::tempdir().map_err(err)?;
    let root = dir.path().join("来源");
    fs::create_dir(&root).map_err(err)?;
    let mut book = rust_xlsxwriter::Workbook::new();
    for (i, city) in ["北京", "北京", "大连", "昆明", "重庆", "杭州"]
        .into_iter()
        .enumerate()
    {
        let ws = book.add_worksheet();
        ws.set_name(format!("门店{}", i + 1)).map_err(err)?;
        if i < 3 {
            ws.write_row(0, 0, ["国家", "城市", "编号"]).map_err(err)?;
        } else {
            ws.write_row(0, 0, ["编号", "国家", "负责人", "城市"])
                .map_err(err)?;
        }
        for row in 1..=100 {
            let id = format!("{row:05}");
            if i < 3 {
                ws.write_row(row, 0, ["中国", city, &id]).map_err(err)?;
            } else {
                ws.write_row(row, 0, [&id[..], "中国", "小乔", city])
                    .map_err(err)?;
            }
        }
    }
    book.save(root.join("门店.xlsx")).map_err(err)?;
    let mut other = rust_xlsxwriter::Workbook::new();
    other
        .add_worksheet()
        .set_name("门店1")
        .map_err(err)?
        .write_row(0, 0, ["国家", "城市", "编号"])
        .map_err(err)?
        .write_row(1, 0, ["中国", "广州", "00001"])
        .map_err(err)?;
    other.save(root.join("其他.xlsx")).map_err(err)?;
    let db = dir.path().join("业务.db");
    init(&db)?;
    assert_eq!(sync(&db, Some(&root), noop)?.rows, 601);
    let catalog = command(&db, "catalog", json!({}))?;
    let main: Vec<_> = list(&catalog)
        .iter()
        .filter(|s| s["file"] == "门店.xlsx")
        .collect();
    assert_eq!(main.len(), 6);
    assert!(main.iter().all(|s| s["rows"] == 100));
    let file_id = main[0]["fileId"].as_i64().unwrap();
    Ok((dir, db, file_id))
}

fn round_trip(db: &Path, path: &Path, args: &Value, expected: usize) -> Res<Vec<parser::Block>> {
    let preview = crate::output::command(db, "export_preview", json!({"args":args}))?;
    assert_eq!(preview["total"], expected);
    let count = crate::output::export_book(
        db,
        path,
        json!({
            "args":args,"stamp":preview["stamp"],"format":"xlsx",
            "settings":{"format":"xlsx","extras":["工作表"]}
        }),
    )?;
    assert_eq!(count, expected);
    parser::parse(path)
}

#[test]
fn sheet_counts_scope_and_split_export_span_all_pages() -> Res<()> {
    let (dir, db, file_id) = stores()?;
    let mut args = json!({"query":"中国","fileId":file_id,"limit":200,"groupBy":"sheet"});
    let page = command(&db, "search", args.clone())?;
    assert_eq!(page["total"], 600);
    assert_eq!(list(&page["items"]).len(), 200);
    assert_eq!(list(&page["groups"]).len(), 6);
    let counts = list(&page["sheetCounts"]);
    assert_eq!(counts.len(), 6);
    assert!(counts
        .iter()
        .all(|s| s["count"] == 100 && s["fileId"] == file_id));
    let sixth = list(&page["groups"])
        .iter()
        .find(|g| text(&g["title"]).contains("门店6"))
        .unwrap();
    let mut last = args.clone();
    last["group"] = sixth["key"].clone();
    last["offset"] = 90.into();
    let tail = command(&db, "search", last)?;
    assert_eq!(tail["total"], 100);
    assert_eq!(list(&tail["items"]).len(), 10);
    assert_eq!(tail["items"][9]["sheet"], "门店6");
    assert_eq!(tail["items"][9]["row"], 101);
    let sheets = round_trip(&db, &dir.path().join("分工作表.xlsx"), &args, 600)?;
    assert_eq!(sheets.len(), 6);
    assert!(sheets
        .iter()
        .all(|s| s.rows.len() == 100 && s.rows.iter().all(|(_, r)| r.last() == Some(&s.sheet))));
    args["groupBy"] = "schema".into();
    let grouped = command(&db, "search", args)?;
    assert_eq!(list(&grouped["groups"]).len(), 2);
    assert_eq!(grouped["total"], 600);
    let scope = json!([{"fileId":file_id,"sheet":"门店1"},{"fileId":file_id,"sheet":"门店6"}]);
    let batch = command(
        &db,
        "batch",
        json!({"entries":["中国","未找到"],"matchMode":"exact","sheetScope":scope}),
    )?;
    assert_eq!(batch["total"], 200);
    assert_eq!(batch["unmatchedKeywords"], json!(["未找到"]));
    assert!(list(&batch["items"]).iter().all(|h| h["fileId"] == file_id));
    Ok(())
}

#[test]
fn union_keeps_columns_after_filtering_away_a_whole_source() -> Res<()> {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("A.csv"), "编号,姓名,分区\nX1,小林,北\n").map_err(err)?;
    fs::write(tmp.path().join("B.csv"), "编号,余额,分区\nX2,1200,南\n").map_err(err)?;
    let (out, db) = database(tmp.path());
    for mode in ["search", "batch"] {
        let mut a = json!({"groupBy":"union","query":""});
        if mode == "batch" {
            a["entries"] = json!(["X1", "X2", "X2"]);
            a["columnFilter"] = "编号".into();
            a["matchMode"] = "exact".into();
        }
        let full = command(&db, mode, a.clone())?;
        let ids = command(&db, "ids", a.clone())?;
        let headers = &full["groups"][0]["headers"];
        a["filters"] = json!([{"group":"union","column":"分区","values":["北"]}]);
        a["unionBase"] = headers.clone();
        let filtered = command(&db, mode, a.clone())?;
        assert_eq!(filtered["total"], 1);
        assert_eq!(filtered["groups"][0]["headers"], *headers);
        assert_eq!(filtered["items"][0]["headers"], *headers);
        assert_eq!(filtered["groups"][0]["empty"], json!(["余额"]));
        a["selection"] = json!({"ids":ids,"columns":{"union":["余额","编号"]}});
        let rows = selected(&db, a.clone())?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].values, ["", "X1"]);
        let book = round_trip(&db, &out.path().join(format!("{mode}.xlsx")), &a, 1)?;
        assert_eq!(book[0].rows[0].1[..2], ["", "X1"]);
        a["filters"] = Value::Null;
        let book = round_trip(&db, &out.path().join(format!("all-{mode}.xlsx")), &a, 2)?;
        assert!(book[0].rows.iter().any(|r| r.1[..2] == ["1200", "X2"]));
        let b = list(&full["items"])
            .iter()
            .find(|r| r["file"] == "B.csv")
            .unwrap();
        a["selection"]["ids"] = json!([b["id"]]);
        a["selection"]["cells"] = json!({(b["id"].to_string()):["余额"]});
        assert_eq!(selected(&db, a.clone())?[0].values, ["1200"]);
        if mode == "batch" {
            a["part"] = "detail".into();
            a["inputRows"] = json!([3]);
            a["selection"] = json!({"columns":{"union":["余额","编号"]}});
            let picked = selected(&db, a.clone())?;
            assert_eq!(picked.len(), 1);
            assert!(picked[0].headers.ends_with(&["余额".into(), "编号".into()]));
            assert!(picked[0].values.ends_with(&["1200".into(), "X2".into()]));
        }
    }
    Ok(())
}

#[test]
fn union_primary_comparison_dedup_export_and_pin_preserve_source() -> Res<()> {
    let (dir, db, file_id) = stores()?;
    let mut args = json!({"query":"中国","groupBy":"union","limit":1,
        "sheetScope":[{"fileId":file_id,"sheet":"门店1"},{"fileId":file_id,"sheet":"门店2"},{"fileId":file_id,"sheet":"门店6"}],
        "primaryFields":["编号"],"primarySource":{"fileId":file_id,"sheet":"门店6"}});
    let page = command(&db, "search", args.clone())?;
    assert_eq!(page["total"], 300);
    assert_eq!(page["duplicates"], 0);
    assert_eq!(list(&page["groups"]).len(), 1);
    assert_eq!(page["groups"][0]["key"], "union");
    assert_eq!(page["items"][0]["sheet"], "门店6");
    assert_eq!(page["items"][0]["headers"][0], "编号");
    args["selection"] = json!({"columns":{"union":["城市","编号","负责人"]}});
    let rows = selected(&db, args.clone())?;
    assert_eq!(rows.len(), 300);
    for [main, others @ ..] in rows.as_chunks::<3>().0 {
        assert_eq!(main.sheet, "门店6");
        assert_eq!(main.values[0], "杭州");
        assert_eq!(main.values[2], "小乔");
        for other in others {
            assert_eq!(other.values, ["北京", &main.values[1], ""]);
            assert_eq!(other.meta["primaryMatch"], "different");
            assert!(list(&other.meta["differentColumns"]).contains(&json!("城市")));
        }
    }
    args["dedup"] = "row".into();
    let unique = command(&db, "search", args.clone())?;
    assert_eq!(unique["total"], 200);
    assert_eq!(unique["duplicates"], 100);
    assert_eq!(command(&db, "summarize", args.clone())?["rows"], 200);
    let sheets = round_trip(&db, &dir.path().join("主字段对照.xlsx"), &args, 200)?;
    assert_eq!(sheets.len(), 1);
    assert_eq!(sheets[0].headers, ["城市", "编号", "负责人", "工作表"]);
    let saved = &sheets[0].rows;
    assert_eq!(saved.len(), 200);
    assert_eq!(saved[0].1, ["杭州", "00001", "小乔", "门店6"]);
    assert_eq!(&saved[199].1[..3], ["北京", "00100", ""]);
    let ids = command(&db, "ids", args.clone())?;
    assert_eq!(list(&ids).len(), 200);
    args["selection"]["ids"] = json!([ids[199]]);
    let last = selected(&db, args.clone())?;
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].values, ["北京", "00100", ""]);
    assert_eq!(last[0].meta["primaryMatch"], "different");
    assert_eq!(last[0].meta["differentColumns"], json!(["城市"]));
    args["kind"] = "pin".into();
    assert_eq!(command(&db, "add", args)?["added"], 1);
    let pin = &pins(&db)?[0];
    assert_eq!(pin.sheet, last[0].sheet);
    assert_eq!(pin.headers, ["国家", "城市", "编号"]);
    assert_eq!(pin.values, ["中国", "北京", "00100"]);
    assert_eq!(pin.row, 101);
    assert!(!pin.stale);
    Ok(())
}

#[test]
fn sheet_dedup_respects_primary_source_and_preserves_incomplete_keys() -> Res<()> {
    let (_dir, db, file_id) = stores()?;
    let mut args = json!({"query":"中国","groupBy":"sheet","fileId":file_id,
        "primaryFields":["国家","编号"],"primarySource":{"fileId":file_id,"sheet":"门店2"}});
    let page = command(&db, "search", args.clone())?;
    assert_eq!(page["total"], 600);
    let first = list(&page["items"])
        .iter()
        .find(|h| h["sheet"] == "门店1")
        .unwrap();
    assert_eq!(first["meta"]["primaryMatch"], "same");
    // Filtering by group or row after the fact must not revive a hidden duplicate.
    args["dedup"] = "row".into();
    let mut group_page = args.clone();
    group_page["group"] = first["group"].clone();
    assert_eq!(command(&db, "search", group_page)?["total"], 0);
    let mut selection = args.clone();
    selection["selection"] = json!({"ids":[first["id"]]});
    assert!(selected(&db, selection)?.is_empty());
    let unique = command(&db, "search", args.clone())?;
    assert_eq!(unique["total"], 500);
    assert_eq!(unique["duplicates"], 100);
    assert_eq!(unique["items"][0]["sheet"], "门店2");
    args["dedup"] = "off".into();
    // Only the last three sheets have 负责人. The other 300 rows have no
    // complete key and must all survive, including otherwise identical rows.
    args["primaryFields"] = json!(["负责人", "编号"]);
    args["offset"] = 300.into();
    let incomplete = command(&db, "search", args)?;
    assert_eq!(incomplete["total"], 600);
    assert_eq!(incomplete["duplicates"], 0);
    assert_eq!(incomplete["items"][0]["meta"]["primaryMatch"], "empty");
    Ok(())
}

#[test]
fn linked_cell_uses_clicked_value_and_exports_only_matching_details() -> Res<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let src = dir.path().join("客户与合同.xlsx");
    fs::copy(sample("05_主字段对照/客户与合同.xlsx"), &src).map_err(err)?;
    let (outputs, db) = database(dir.path());
    let catalog = command(&db, "catalog", json!({}))?;
    assert_eq!(list(&catalog).len(), 4);
    let file = &catalog[0]["fileId"];
    let source = json!({"fileId":file,"sheet":"客户名录"});
    let left = command(&db, "search", json!({"query":"","sheetScope":[source]}))?;
    assert_eq!(left["total"], 2);
    let first = &left["items"][0];
    assert_eq!(first["values"][0], "C001");
    assert_eq!(first["values"][1], "示例青禾科技");

    // A click replaces the right-hand lookup, without adding the left table
    // to its results. Even an identical backup is visible by default.
    let mut args = json!({"query":"","groupBy":"sheet","linkedCell":{
        "source":source,"column":first["headers"][0],"value":first["values"][0],"matchMode":"exact"
    }});
    let page = command(&db, "search", args.clone())?;
    assert_eq!(page["total"], 4);
    let counts: BTreeMap<_, _> = list(&page["sheetCounts"])
        .iter()
        .map(|s| (text(&s["sheet"]), s["count"].as_u64().unwrap()))
        .collect();
    assert_eq!(counts, BTreeMap::from([("合同明细", 3), ("合同备份", 1)]));

    args["sheetScope"] = json!([{"fileId":file,"sheet":"合同明细"}]);
    args["groupBy"] = "schema".into();
    let contracts = command(&db, "search", args.clone())?;
    assert_eq!(contracts["total"], 3);
    assert_eq!(contracts["items"][2]["values"][2], "示例青禾技术");
    let original = parser::parse(&src)?
        .into_iter()
        .find(|b| b.sheet == "合同明细")
        .unwrap();
    let mut headers = original.headers.clone();
    headers.push("工作表".into());
    args["groupBy"] = "union".into();
    for (i, expected) in [(0, 3), (1, 2)] {
        args["linkedCell"]["column"] = first["headers"][i].clone();
        args["linkedCell"]["value"] = first["values"][i].clone();
        let page = command(&db, "search", args.clone())?;
        assert_eq!(page["total"], expected);
        let matched = json!([first["headers"][i]]);
        assert!(list(&page["items"])
            .iter()
            .all(|h| h["matchedColumns"] == matched));
        assert_eq!(list(&command(&db, "ids", args.clone())?).len(), expected);
        let path = outputs.path().join(format!("联查{i}.xlsx"));
        let exported = round_trip(&db, &path, &args, expected)?;
        assert_eq!(exported.len(), 1);
        let block = &exported[0];
        assert_eq!(block.headers, headers);
        assert_eq!(block.rows.len(), expected);
        for (row, (_, values)) in block.rows.iter().enumerate() {
            let mut detail = original.rows[row].1.clone();
            detail.push("合同明细".into());
            assert_eq!(values, &detail);
        }
    }
    Ok(())
}

fn version_sources(catalog: &Value, sheet: &str) -> Value {
    let sources: Vec<_> = list(catalog)
        .iter()
        .filter(|s| s["sheet"] == sheet)
        .collect();
    assert_eq!(sources.len(), 4);
    let mut blocks = Vec::new();
    for (i, s) in sources.into_iter().enumerate() {
        assert_eq!(s["file"], format!("合同台账_v{}.xlsx", i + 1));
        blocks.push(json!({"fileId":s["fileId"],"sheet":sheet,"block":s["block"]}));
    }
    Value::Array(blocks)
}

#[test]
fn version_history_pairs_reordered_rows_and_counts_reverted_values() -> Res<()> {
    // Git checkouts don't preserve source mtimes. Use explicit times on private copies.
    let root = tempfile::tempdir().map_err(err)?;
    for v in (1..=4).rev() {
        let name = format!("合同台账_v{v}.xlsx");
        let dst = root.path().join(&name);
        fs::copy(sample("06_多版本对比").join(name), &dst).map_err(err)?;
        let date = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + v * 86_400);
        fs::File::options()
            .write(true)
            .open(dst)
            .and_then(|file| file.set_modified(date))
            .map_err(err)?;
    }
    let (_dir, db) = database(root.path());
    let info = command(&db, "get", json!({}))?;
    let mut catalog = command(&db, "version_catalog", json!({"dbId":info["dbId"]}))?;
    assert_eq!(list(&catalog).len(), 12);
    catalog
        .as_array_mut()
        .unwrap()
        .sort_by_key(|s| s["modifiedMs"].as_u64().unwrap());
    assert_eq!(catalog[0]["modifiedMs"], 1_700_086_400_000_u64);
    let mut args = json!({"dbId":info["dbId"], "revision":info["revision"],
        "sources":version_sources(&catalog, "合同明细"), "keys":["合同编号"],
        "offset":0, "limit":50, "changesOnly":false});
    let page = command(&db, "versions", args.clone())?;
    assert_eq!(page["revision"], info["revision"]);
    assert_eq!(
        page["headers"],
        json!(["合同编号", "项目名称", "客户编码", "金额（元）"])
    );
    assert_eq!(page["total"], 6);
    assert_eq!(page["stats"]["changedCells"], 3);
    assert_eq!(page["stats"]["changes"], 6);
    assert_eq!(page["stats"]["added"], 1);
    assert_eq!(page["stats"]["removed"], 1);
    assert_eq!(page["stats"]["ambiguous"], 0);
    let rows = list(&page["rows"]);
    assert_eq!(rows.len(), 6);
    let contract = |id: &str| rows.iter().find(|r| r["key"] == id).unwrap();
    for (key, status, count, values) in [
        ("HT-001", "changed", 3, json!(["100", "120", "100", "130"])),
        ("HT-002", "changed", 2, json!(["200", "220", "200", "200"])),
        ("HT-003", "changed", 1, json!(["300", "300", "350", "350"])),
        ("HT-004", "same", 0, json!(["400", "400", "400", "400"])),
        ("HT-005", "removed", 0, json!(["500", "500", null, null])),
        ("HT-006", "added", 0, json!([null, "600", "600", "600"])),
    ] {
        let row = contract(key);
        assert_eq!(row["status"], status, "{key}");
        assert_eq!(row["cells"][3]["count"], count, "{key}");
        assert_eq!(row["cells"][3]["values"], values, "{key}");
    }
    assert_eq!(contract("HT-004")["rowNumbers"], json!([5, 2, 4, 3]));
    assert_eq!(contract("HT-005")["rowNumbers"], json!([6, 4, null, null]));
    assert_eq!(contract("HT-006")["rowNumbers"], json!([null, 7, 6, 2]));

    args["changesOnly"] = true.into();
    let changes = command(&db, "versions", args.clone())?;
    assert_eq!(changes["total"], 5);
    assert!(list(&changes["rows"]).iter().all(|r| r["status"] != "same"));
    args["offset"] = 1.into();
    args["limit"] = 1.into();
    let next = command(&db, "versions", args.clone())?;
    assert_eq!(next["rows"], json!([changes["rows"][1]]));
    assert_eq!(next["stats"], page["stats"]);
    args["offset"] = 0.into();
    args["filter"] = "HT-002".into();
    let filtered = command(&db, "versions", args.clone())?;
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["rows"], json!([contract("HT-002")]));
    assert_eq!(filtered["stats"], page["stats"]);
    args["revision"] = (-1).into();
    assert!(command(&db, "versions", args).is_err());
    Ok(())
}

#[test]
fn version_history_resolves_duplicate_keys_and_distinguishes_absence_from_blank() -> Res<()> {
    let (_dir, db) = database(&sample("06_多版本对比"));
    let mut catalog = command(&db, "version_catalog", json!({}))?;
    // Select these files by name, independently of their checkout timestamps.
    catalog
        .as_array_mut()
        .unwrap()
        .sort_by(|a, b| text(&a["file"]).cmp(text(&b["file"])));
    let mut args = json!({"sources":version_sources(&catalog, "客户名录"), "keys":[],
        "offset":0, "limit":50, "changesOnly":false});
    let stable = command(&db, "versions", args.clone())?;
    assert_eq!(stable["total"], 3);
    assert!(list(&stable["rows"]).iter().all(|r| r["status"] == "same"));
    args["changesOnly"] = true.into();
    assert_eq!(command(&db, "versions", args.clone())?["total"], 0);

    args["sources"] = version_sources(&catalog, "分期计划");
    args["changesOnly"] = false.into();
    args["keys"] = json!(["合同编号"]);
    let ambiguous = command(&db, "versions", args.clone())?;
    assert_eq!(ambiguous["stats"]["ambiguous"], 8);
    assert_eq!(list(&ambiguous["rows"]).len(), 8);
    assert!(list(&ambiguous["rows"])
        .iter()
        .all(|r| r["status"] == "ambiguous"));
    args["keys"] = json!(["合同编号", "期次"]);
    let paired = command(&db, "versions", args)?;
    assert_eq!(paired["total"], 2);
    assert_eq!(paired["stats"]["ambiguous"], 0);
    assert_eq!(paired["stats"]["changedCells"], 1);
    assert_eq!(paired["stats"]["changes"], 1);
    let col = |name: &str| {
        list(&paired["headers"])
            .iter()
            .position(|h| h == name)
            .unwrap()
    };
    let last = list(&paired["rows"])
        .iter()
        .find(|r| r["cells"][col("期次")]["values"][0] == "尾款")
        .unwrap();
    assert_eq!(last["rowNumbers"], json!([3, 2, 3, 2]));
    let cell = |name: &str| &last["cells"][col(name)];
    assert_eq!(
        cell("收款状态")["values"],
        json!(["待收", "待收", "待收", "已收"])
    );
    assert_eq!(cell("收款状态")["count"], 1);
    assert_eq!(
        cell("经办组")["values"],
        json!(["华东组", "华东组", null, null])
    );
    assert_eq!(cell("回款备注")["values"], json!([null, null, "", ""]));
    assert_eq!(cell("经办组")["count"], 0);
    assert_eq!(cell("回款备注")["count"], 0);
    Ok(())
}

#[test]
fn related_rows_respect_scope_filters_missing_keys_and_export() -> Res<()> {
    let (_dir, db, file_id) = stores()?;
    let mut args = json!({"query":"北京 00001","primaryFields":["编号"], "limit":1,
      "groupBy":"union","sheetScope":[{"fileId":file_id,"sheet":"门店1"},{"fileId":file_id,"sheet":"门店6"}]});
    assert_eq!(command(&db, "search", args.clone())?["total"], 1);
    args["expandPrimary"] = json!(true);
    let page = command(&db, "search", args.clone())?;
    assert_eq!(page["total"], 2);
    assert_eq!(page["supplementCount"], 1);
    assert_eq!(
        command(&db, "ids", args.clone())?.as_array().unwrap().len(),
        2
    );
    let related = selected(&db, args.clone())?;
    assert_eq!(related.len(), 2);
    assert!(related
        .iter()
        .any(|h| h.sheet == "门店6" && h.meta["supplemented"] == true));
    args["primaryFields"] = json!(["编号", "负责人"]);
    assert_eq!(command(&db, "search", args.clone())?["total"], 1);
    args["primaryFields"] = json!(["编号"]);
    args["filters"] = json!([{"column":"城市","value":"北京","exact":true}]);
    assert_eq!(command(&db, "search", args.clone())?["total"], 1);
    args["filters"] = json!([]);
    args["query"] = json!("北京 00001 -杭州");
    assert_eq!(command(&db, "search", args.clone())?["total"], 1);
    args["query"] = json!("北京 sheet:门店1");
    assert_eq!(command(&db, "search", args.clone())?["total"], 100);
    Ok(())
}

#[test]
fn reused_row_opens_only_the_matching_pin() -> Res<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let path = dir.path().join("业务.csv");
    fs::write(&path, "合同编号,客户,金额\nHT-1,甲,100\n").map_err(err)?;
    let (_temp, db) = database(dir.path());
    let add = json!({"query":"HT-","kind":"pin","selection":{"all":true}});
    assert_eq!(command(&db, "add", add)?["added"], 1);
    fs::write(&path, "合同编号,客户,金额\nHT-9,新客户,999\nHT-1,甲,100\n").map_err(err)?;
    sync(&db, None, noop)?;
    let q = json!({"query":"HT-9"});
    assert_eq!(
        command(&db, "search", q.clone())?["items"][0]["pinned"],
        false
    );
    assert_eq!(
        command(&db, "add", json!({"query":"HT-9","kind":"pin"}))?["added"],
        1
    );
    let pins = command(&db, "snapshots", json!({"kind":"pin"}))?;
    let hit = command(&db, "search", q.clone())?;
    assert_eq!(list(&pins).len(), 2);
    assert_eq!(hit["items"][0]["pinId"], pins[1]["id"]);
    assert_eq!(pins[1]["values"][0], "HT-9");
    command(
        &db,
        "add",
        json!({"query":"HT-9","kind":"pin","groupName":"另存"}),
    )?;
    let ambiguous = command(&db, "search", q)?;
    assert_eq!(ambiguous["items"][0]["pinned"], true);
    assert_eq!(ambiguous["items"][0]["pinId"], Value::Null);
    Ok(())
}

#[test]
fn visible_columns_stay_masked_when_hydrating_exporting_and_refreshing() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let mut book = rust_xlsxwriter::Workbook::new();
    let ws = book.add_worksheet();
    ws.write(0, 0, "编码")?
        .write(0, 1, "说明")?
        .write(0, 2, "内部价")?
        .write(0, 3, "分区")?;
    for r in 1..4 {
        ws.write(r, 0, format!("X{r}"))?
            .write(r, 1, "隐藏样本")?
            .write(r, 2, 91827364)?
            .write(r, 3, "北")?;
    }
    ws.set_column_hidden(1)?
        .set_column_hidden(2)?
        .set_row_hidden(2)?;
    book.save(tmp.path().join("原表.xlsx"))?;
    let (_dir, db) = database(tmp.path());
    let plain = command(&db, "search", json!({"query":"隐藏样本"}))?;
    assert_eq!(plain["total"], 3);
    assert_eq!(
        command(
            &db,
            "search",
            json!({"query":"隐藏样本","visibleOnly":true})
        )?["total"],
        0
    );
    let safe = |v: &Value| {
        let text = v.to_string();
        assert!(!text.contains("隐藏样本") && !text.contains("91827364"));
    };
    let mut a = json!({"query":"北","visibleOnly":true,"selection":{"all":true},
        "sort":{"column":"编码","desc":true}});
    let single = command(&db, "search", a.clone())?;
    assert_eq!(single["total"], 2);
    assert_eq!(single["items"][0]["values"], json!(["X3", "", "", "北"]));
    safe(&single);
    let mut batch = json!({"entries":["X1","X2","X3"],"columnFilter":"编码","mode":"reconcile",
        "matchMode":"exact","returnColumns":["说明","分区"],"visibleOnly":true,"selection":{"all":true}});
    let page = command(&db, "batch", batch.clone())?;
    assert_eq!(page["main"][0]["output"], json!(["", "北"]));
    assert_eq!(page["main"][1]["status"], "none");
    safe(&page);
    batch["part"] = "detail".into();
    safe(&command(&db, "batch", batch.clone())?);
    let mut exported = 0;
    visit_selected(&db, &batch, &mut |h| {
        exported += 1;
        safe(&json!(h));
        Ok(())
    })?;
    assert_eq!(exported, 2);
    a["kind"] = "pin".into();
    a["query"] = "X1".into();
    assert_eq!(command(&db, "add", a.clone())?["added"], 1);
    let saved = command(&db, "snapshots", json!({"kind":"pin"}))?;
    safe(&saved);
    let id = &saved[0]["id"];
    let checked = command(&db, "check", json!({"ids":[id]}))?;
    safe(&checked);
    command(
        &db,
        "refresh",
        json!({"id":id,"manual":true,"candidateId":checked[0]["candidates"][0]["id"]}),
    )?;
    safe(&command(&db, "snapshots", json!({"kind":"pin"}))?);
    assert_eq!(
        command(&db, "search", json!({"query":"隐藏样本"}))?["total"],
        3
    );
    Ok(())
}

#[test]
fn hidden_differences_prevent_false_unique_fills() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let mut book = rust_xlsxwriter::Workbook::new();
    let ws = book.add_worksheet();
    ws.write(0, 0, "编码")?
        .write(0, 1, "姓名")?
        .write(0, 2, "内部价")?;
    for (r, price) in [(1, 91827364), (2, 91827365), (3, 91827364)] {
        ws.write(r, 0, "X")?
            .write(r, 1, "小林")?
            .write(r, 2, price)?;
    }
    ws.write(4, 0, "Y")?
        .write(4, 2, 91827366)?
        .set_column_hidden(2)?;
    book.save(tmp.path().join("原表.xlsx"))?;
    let (_dir, db) = database(tmp.path());
    let mut a = json!({"entries":["X","","Y"],"mode":"reconcile","columnFilter":"编码",
        "returnColumns":["姓名","内部价"],"visibleOnly":true,"dedup":"row",
        "groupBy":"union","sort":{"column":"姓名","desc":true}});
    let p = command(&db, "batch", a.clone())?;
    assert_eq!(p["duplicates"], 1);
    assert_eq!(p["total"], 3);
    assert_eq!(p["main"][0]["count"], 2);
    assert_eq!(p["main"][0]["output"], json!(["", ""]));
    assert_eq!(p["main"][1]["status"], "blank");
    assert_eq!(p["main"][2]["note"], "姓名（空值）、内部价（缺列）");
    assert!(!p.to_string().contains("9182736"));
    a["part"] = "detail".into();
    let mut ordinals = vec![];
    visit_selected(&db, &a, &mut |h| {
        assert!(!json!(h).to_string().contains("9182736"));
        ordinals.push(h.input_row);
        Ok(())
    })?;
    assert_eq!(ordinals, [Some(1), Some(1), Some(3)]);
    Ok(())
}

#[test]
fn sorted_batch_details_keep_input_order_across_pages_and_export() -> Res<()> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let mut csv = String::from("编码,名称\n");
    for i in 1..=202 {
        csv.push_str(&format!("AB,{i:04}\n"));
    }
    fs::write(tmp.path().join("排序.csv"), csv).map_err(err)?;
    let dir = tempfile::tempdir().map_err(err)?;
    let db = dir.path().join("encrypted.db");
    crate::database::unlock(&db, "回归测试密码".into());
    init(&db)?;
    sync(&db, Some(tmp.path()), noop)?;
    crate::database::lock(&db);
    crate::database::unlock(&db, "回归测试密码".into());
    for group in ["schema", "sheet", "union"] {
        let mut a = json!({"entries":["AB","","AB"],"columnFilter":"编码","matchMode":"exact",
            "groupBy":group,"sort":{"column":"名称","desc":true},"offset":200,"limit":4,
            "part":"detail","inputRows":[1,2,3]});
        let page = command(&db, "batch", a.clone())?;
        assert_eq!(page["total"], 404);
        let mut exported = vec![];
        visit_selected(&db, &a, &mut |h| {
            exported.push(json!([h.input_row, h.values[1]]));
            Ok(())
        })?;
        assert_eq!(exported.len(), 404);
        let boundary = json!([[1, "0002"], [1, "0001"], [3, "0202"], [3, "0201"]]);
        assert_eq!(json!(exported[200..204]), boundary);
        let displayed = list(&page["items"])
            .iter()
            .map(|h| json!([h["inputRow"], h["values"][1]]))
            .collect::<Vec<_>>();
        assert_eq!(json!(displayed), boundary);
        a["inputRows"] = json!([3]);
        let one = selected(&db, a)?;
        assert_eq!(one.len(), 202);
        assert_eq!(one[0].values[1], "0202");
        assert_eq!(one[0].input_row, Some(3));
    }
    crate::database::lock(&db);
    Ok(())
}

#[test]
fn batch_condition_agrees_across_counts_review_detail_and_export() -> Res<()> {
    let temp = tempfile::tempdir().unwrap();
    fs::write(
        temp.path().join("签约.csv"),
        "客户编码,姓名,分区\n001234,青禾,北区\n001235,雨田,南区\n",
    )
    .map_err(err)?;
    fs::write(
        temp.path().join("收款.csv"),
        "客户编码,姓名,分区\n001234,另一人,北区\n001235,乙,北区\n",
    )
    .map_err(err)?;
    let (_dir, db) = database(temp.path());
    let mut a = json!({"entries":["001234","001235","","001234"],"matchMode":"exact",
        "mode":"reconcile","columnFilter":"客户编码","returnColumns":["姓名"],
        "withinQuery":"file:签约 分区:北区","selection":{"all":true}});
    let r = command(&db, "batch", a.clone())?;
    assert_eq!(r["total"], 1);
    assert_eq!(r["matchedKeywords"], json!(["001234"]));
    assert_eq!(r["unmatchedKeywords"], json!(["001235"]));
    assert_eq!(r["main"][0]["output"], json!(["青禾"]));
    assert_eq!(r["main"][1]["status"], "none");
    assert_eq!(r["main"][2]["status"], "blank");
    assert_eq!(r["main"][3]["duplicate"], true);
    assert_eq!(r["items"][0]["matchedColumns"], json!(["客户编码"]));
    assert_eq!(selected(&db, a.clone())?.len(), 1);
    a["part"] = "main".into();
    assert_eq!(selected(&db, a.clone())?.len(), 4);
    a["part"] = "detail".into();
    let mut seen = vec![];
    visit_selected(&db, &a, &mut |h| {
        assert_eq!(h.file, "签约.csv");
        seen.push(h.input_row);
        Ok(())
    })?;
    assert_eq!(seen, [Some(1), Some(4)]);
    a["part"] = Value::Null;
    a["withinQuery"] = Value::Null;
    assert_eq!(command(&db, "batch", a.clone())?["total"], 4);
    a["withinQuery"] = "file:收款 -姓名:乙".into();
    let r = command(&db, "batch", a)?;
    assert_eq!(r["main"][0]["output"], json!(["另一人"]));
    Ok(())
}

#[test]
fn review_subset_preserves_ordinal_duplicate_blank_and_order_in_both_paths() -> Res<()> {
    let (_dir, db) = database(&sample("01_索引源"));
    let mut a = json!({"entries":["云岚科技有限公司","松潮数码有限公司","未知客户","","云岚科技有限公司"],
        "sheet":"合同清单","columnFilter":"客户全称","mode":"reconcile","matchMode":"exact","returnColumns":["合同编号"],
        "part":"main","inputRows":[5,3,1,4],"sort":{"column":"合同编号","desc":true}});
    let rows = selected(&db, a.clone())?;
    assert_eq!(
        rows.iter().filter_map(|r| r.input_row).collect::<Vec<_>>(),
        [1, 3, 4, 5]
    );
    assert_eq!(rows[1].values[2], "未命中");
    assert_eq!(rows[2].values[2], "空行");
    assert_eq!(rows[3].values[5], "是");
    let mut streamed = vec![];
    visit_selected(&db, &a, &mut |h| {
        streamed.push(h.values);
        Ok(())
    })?;
    assert_eq!(
        streamed,
        rows.into_iter().map(|h| h.values).collect::<Vec<_>>()
    );
    a["part"] = json!("detail");
    a["inputRows"] = json!([5]);
    a["offset"] = json!(1);
    a["limit"] = json!(1);
    let r = command(&db, "batch", a.clone())?;
    assert_eq!(r["total"], 2);
    assert_eq!(r["items"][0]["inputRow"], 5);
    let mut ids = vec![];
    visit_selected(&db, &a, &mut |h| {
        ids.push(h.input_row);
        Ok(())
    })?;
    assert_eq!(ids, [Some(5), Some(5)]);
    for invalid in [json!([]), json!([0]), json!([1, 6]), json!([1, "2"])] {
        a["inputRows"] = invalid;
        assert!(selected(&db, a.clone()).is_err());
        assert!(visit_selected(&db, &a, &mut |_| panic!("不可导出全库")).is_err());
    }
    Ok(())
}

#[test]
fn batch_substrings_are_counted_once_per_record_with_overlaps_and_multiple_columns() -> Res<()> {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(
        tmp.path().join("长备注.csv"),
        format!("合同,说明,另注\nA,{},aa\nB,bb,AA\n", "a".repeat(32000)),
    )
    .unwrap();
    let (_dir, db) = database(tmp.path());
    let r = command(
        &db,
        "batch",
        json!({"entries":["a","aa","aaa","aaaa","AA"],"matchMode":"contains","columnFilter":"注","columnExact":false,"returnColumns":["合同"]}),
    )?;
    assert_eq!(r["total"], 2);
    assert_eq!(r["detailCount"], 6);
    let r = command(
        &db,
        "batch",
        json!({"entries":["a","aa","aaa","aaaa","AA"],"matchMode":"contains","returnColumns":["合同"]}),
    )?;
    assert_eq!(r["detailCount"], 8);
    assert_eq!(r["main"][1]["count"], 2);
    assert_eq!(r["main"][1]["matched"], "说明、另注");
    assert_eq!(r["main"][2]["output"], json!(["A"]));
    assert_eq!(r["main"][4]["duplicate"], true);
    Ok(())
}
