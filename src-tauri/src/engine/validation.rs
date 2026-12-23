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
