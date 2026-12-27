use super::*;

fn prepare(c: &Connection, a: &Value) -> Fallible<Plan> {
    let (left, right) = sides(c, a)?;
    Ok(Plan::build(c, a, &left, &right, ticket())?.unwrap())
}

fn compare(c: &Connection, a: &Value, plan: &mut Plan) -> Fallible<()> {
    let expected = stream::run(c, a, None, 0, accelerated::BUDGET)?.0;
    let actual = plan.serve(c, a, None, 0, ticket())?.0;
    assert_eq!(
        actual, expected,
        "{} {} {}",
        a["status"], a["uniqueTargets"], a["offset"]
    );
    Ok(())
}

#[test]
fn route_large_pairs_in_both_directions_before_the_index_budget_is_exhausted() -> Fallible<()> {
    let (_dir, db, a) = field_tests::fixture()?;
    let c = open(&db)?;
    let (mut left, mut right) = sides(&c, &a)?;
    for (x, y, expected) in [
        (1_000_000, 1_000_000, true),
        (400_000, 400_000, true),
        (100_000, 700_000, true),
        (99_999, 10_000_000, false),
        (399_999, 400_000, false),
    ] {
        (left.max_rows, right.max_rows) = (x, y);
        assert_eq!(suitable(&left, &right), expected);
        assert_eq!(suitable(&right, &left), expected);
    }
    Ok(())
}

#[test]
fn millions_of_duplicate_keys_count_full_products_without_enumeration() {
    // Accumulate a 10M x 10M duplicate group as identical source blocks.
    let mut record = Record {
        target: Span {
            start: 0,
            len: 10_000_000,
        },
        equal: Span {
            start: 10_000_000,
            len: 3_000_000,
        },
        ..Default::default()
    };
    let mut block = Totals::default();
    for _ in 0..1_000 {
        block.observe(record);
    }
    let mut totals = Totals::default();
    for _ in 0..9_999 {
        totals.add(block);
    }
    for _ in 0..999 {
        totals.observe(record);
    }
    record.flags = FIRST | FIRST_EQUAL;
    totals.observe(record);
    assert_eq!(totals.details(ALL), 100_000_000_000_000);
    assert_eq!(totals.count(MANY, false), 100_000_000_000_000);
    assert_eq!(totals.count(SAME, false), 30_000_000_000_000);
    assert_eq!(totals.count(DIFFERENT, false), 70_000_000_000_000);
    assert_eq!(totals.count(ALL, true), 10_000_000);
    assert_eq!(totals.count(SAME, true), 3_000_000);
    assert_eq!(totals.count(DIFFERENT, true), 7_000_000);
}

#[test]
fn partitioned_views_match_streaming_for_all_statuses_and_exports() -> Fallible<()> {
    let (_dir, db, mut a) = field_tests::fixture()?;
    let c = open(&db)?;
    let (left, right) = sides(&c, &a)?;
    let failed = Plan::prepare(&c, &a, &left, &right, ticket(), 1)
        .err()
        .unwrap();
    assert!(failed.is::<Capacity>());
    let old = ticket().wrapping_add(1);
    assert!(Plan::build(&c, &a, &left, &right, old).is_err());
    a["limit"] = 2.into();
    for direction in 0..2 {
        if direction == 1 {
            let source = a["source"].take();
            a["source"] = a["target"].take();
            a["target"] = source;
            for pair in a["checks"].as_array_mut().unwrap() {
                let name = pair["source"].take();
                pair["source"] = pair["target"].take();
                pair["target"] = name;
            }
        }
        let mut plan = prepare(&c, &a)?;
        assert!(plan.serve(&c, &a, None, 0, old).is_err());
        for status in STATUS {
            a["status"] = status.into();
            for unique in [true, false] {
                a["uniqueTargets"] = unique.into();
                for offset in [0, 2, 5, 9, 30] {
                    a["offset"] = offset.into();
                    compare(&c, &a, &mut plan)?;
                }
                let mut expected = vec![];
                let (_, n) = stream::run(
                    &c,
                    &a,
                    Some(&mut |h| {
                        expected.push((h.headers, h.values));
                        Ok(())
                    }),
                    usize::MAX,
                    accelerated::BUDGET,
                )?;
                a["expectedRows"] = n.into();
                for limit in [2, usize::MAX] {
                    let mut rows = vec![];
                    let (_, m) = plan.serve(
                        &c,
                        &a,
                        Some(&mut |h| {
                            rows.push((h.headers, h.values));
                            Ok(())
                        }),
                        limit,
                        ticket(),
                    )?;
                    assert_eq!(m, n);
                    assert_eq!(rows, expected[..n.min(limit)]);
                }
                a["expectedRows"] = (n + 1).into();
                assert!(plan
                    .serve(&c, &a, Some(&mut |_| panic!("stale export")), 2, ticket())
                    .is_err());
                a["expectedRows"] = Value::Null;
            }
        }
    }
    Ok(())
}

#[test]
fn partitioned_duplicate_runs_cross_position_pages_and_source_blocks() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("dup.db");
    let mut source = "机会点编码,金额,区\n".to_owned();
    for i in 0..1100 {
        source.push_str(if i < 1024 {
            "OP-1,1,北\n"
        } else {
            "OP-1,2,北\n"
        });
    }
    source.push_str("OP-1,2,南\n");
    fs::write(tmp.path().join("A.csv"), source)?;
    let mut target = "机会点编码,金额,说明\n".to_owned();
    for i in 0..8600 {
        target.push_str(if i % 2 == 0 {
            "OP-1,1,有值\n"
        } else {
            "OP-1,2,\n"
        });
    }
    fs::write(tmp.path().join("B.csv"), target)?;
    init(&db)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    let cat = command(&db, "catalog", json!({}))?;
    let sheet = |file| {
        list(&cat)
            .iter()
            .find(|v| text(&v["file"]) == file)
            .unwrap()
    };
    let mut a = json!({"source":sheet("A.csv"),"target":sheet("B.csv"),
        "checks":[{"source":"金额","target":"金额"}],"sourceFilters":[{"column":"区","values":["北"]}],
        "limit":5,"query":"北","status":"different","uniqueTargets":true,"offset":4299});
    a["source"]["column"] = "机会点编码".into();
    a["target"]["column"] = "机会点编码".into();
    let c = open(&db)?;
    let mut plan = prepare(&c, &a)?;
    let page = plan.serve(&c, &a, None, 0, ticket())?.0;
    assert_eq!(page["total"], 8600);
    assert_eq!(page["items"][0]["targetRow"], 8601);
    assert_eq!(page["items"][1]["targetRow"], 2);
    assert_eq!(page["items"][1]["sourceRow"], 1026);
    assert_eq!(page["items"][1]["sourceCount"], 1100);
    for (status, unique, offset) in [
        ("different", true, 4299),
        ("same", true, 4299),
        ("many", true, 8599),
        ("different", false, 1100 * 4300 - 3),
        ("same", false, 1024 * 4300 - 1),
        ("all", false, 1100 * 8600 - 5),
        ("none", false, 0),
    ] {
        a["status"] = status.into();
        a["uniqueTargets"] = unique.into();
        a["offset"] = offset.into();
        compare(&c, &a, &mut plan)?;
    }
    Ok(())
}

thread_local! {
    pub(super) static FORCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn two_wide_encrypted_snapshots_page_both_ways_and_expire_on_lock() -> Fallible<()> {
    const N: usize = 700;
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("wide.db");
    crate::database::unlock(&db, "test-only".into());
    init(&db)?;
    let id = command(&db, "get", json!({}))?["dbId"].clone();
    for shuffled in [false, true] {
        let path = tmp
            .path()
            .join(if shuffled { "B.duckdb" } else { "A.duckdb" });
        fs::write(&path, b"readonly")?;
        let mut headers = (1..=100).map(|i| format!("字段{i}")).collect::<Vec<_>>();
        headers[4] = "机会点编码".to_owned();
        headers[5] = "金额".to_owned();
        index_split_source(
            &db,
            text(&id),
            &path,
            |send| {
                send(json!({"source":{"headers":headers,"total":N}}))?;
                for base in (0..N).step_by(100) {
                    let mut rows = vec![];
                    for physical in base..base + 100 {
                        let seq = if shuffled {
                            (physical * 37 + 17) % N
                        } else {
                            physical
                        };
                        let key = if shuffled {
                            match seq % 100 {
                                1 => seq + N,
                                2 => seq + 1,
                                _ => seq,
                            }
                        } else {
                            seq
                        };
                        let mut row = vec!["有值".to_owned(); 100];
                        row[4] = if seq % 100 == 0 {
                            String::new()
                        } else {
                            format!("OP-{key:08}")
                        };
                        let changed = shuffled && matches!(seq % 100, 2 | 4 | 5 | 6);
                        row[5] = (key * 10 + usize::from(changed)).to_string();
                        row[97].clear(); // Globally empty.
                        if seq % 100 != 1 {
                            row[98].clear();
                        } // Empty only among matched codes.
                        row[99] = format!("LN-{seq:08}");
                        rows.push(row);
                    }
                    send(json!({"chunk":rows}))?;
                }
                Ok(N)
            },
            |_, _| {},
        )?;
    }
    let info = command(&db, "get", json!({}))?;
    let cat = command(&db, "catalog", json!({}))?;
    let sheet = |file| {
        list(&cat)
            .iter()
            .find(|v| text(&v["file"]) == file)
            .unwrap()
    };
    let _guard = accelerated::TEST_SESSION.lock().unwrap();
    FORCE.set(true);
    let mut last = Value::Null;
    for (source, target, reverse) in [
        ("A.duckdb", "B.duckdb", false),
        ("B.duckdb", "A.duckdb", true),
    ] {
        for tail in [false, true] {
            let mut a = json!({"source":sheet(source),"target":sheet(target),"dbId":id,
                "revision":info["revision"],"gpu":false,"limit":5,"visibleOnly":true,"hideEmpty":true});
            let column = if tail { "字段100" } else { "机会点编码" };
            a["source"]["column"] = column.into();
            a["target"]["column"] = column.into();
            if !tail {
                a["checks"] = json!([{"source":"金额","target":"金额"}]);
            }
            let ordinary = command(&db, "align", a.clone())?;
            let mut interactive = a.clone();
            interactive["comparisonId"] = "wide-plain".into();
            let plain = command(&db, "align", interactive.clone())?;
            assert!(!text(&plain["planId"]).is_empty());
            interactive["planId"] = plain["planId"].clone();
            let mut preview = interactive.clone();
            preview["expectedRows"] = ordinary["total"].clone();
            preview["sourceColumns"] = json!([column]);
            preview["targetColumns"] = json!([column]);
            let c = open(&db)?;
            assert_eq!(visit(&c, &preview, 1, &mut |_| Ok(()))?, ordinary["total"]);
            assert_eq!(
                command(&db, "align", interactive.clone())?["planId"],
                plain["planId"]
            );
            command(&db, "align_drop", interactive.clone())?;
            assert!(command(&db, "align_page", interactive).is_err());
            let cpu = command(&db, "align_prepare", a.clone())?;
            assert!(text(&cpu["reason"]).contains("分区"));
            a["planId"] = cpu["planId"].clone();
            a["uniqueTargets"] = true.into();
            let unique = command(&db, "align_page", a.clone())?;
            assert_eq!(unique["total"], ordinary["distinct"]);
            assert_eq!(command(&db, "align", a.clone())?["items"], unique["items"]);
            command(&db, "align_drop", a.clone())?;
            assert!(command(&db, "align_page", a.clone()).is_err());
            a["uniqueTargets"] = false.into();
            a["gpu"] = true.into();
            let plan = command(&db, "align_prepare", a.clone())?;
            assert_eq!(plan["sourceCount"], N);
            assert_eq!(plan["targetCount"], if tail { N } else { 693 });
            assert!(text(&plan["reason"]).contains("分区"));
            assert!(plan["sourceKeys"].is_null() && plan["targetKeys"].is_null());
            a["planId"] = plan["planId"].clone();
            let mut page = command(&db, "align_page", a.clone())?;
            assert_eq!(page["backend"], "cpu");
            for k in ["backend", "reason", "threads"] {
                page.as_object_mut().unwrap().remove(k);
            }
            assert_eq!(page, ordinary);
            if tail {
                assert_eq!(page["one"], N);
                assert_eq!(page["empty"], json!(["字段98"]));
            } else {
                assert_eq!(page["empty"], json!(["字段98", "字段99"]));
                assert_eq!(page["total"], if reverse { N } else { N + 7 });
                assert_eq!(page["distinct"], if reverse { 679 } else { 686 });
                assert_eq!(page["different"], 28);
                assert_eq!(page["same"], 658);
            }
            let c = open(&db)?;
            for status in if tail {
                &["all"][..]
            } else {
                &["all", "different"][..]
            } {
                a["status"] = (*status).into();
                for unique in [true, false] {
                    a["uniqueTargets"] = unique.into();
                    a["offset"] = if *status == "all" {
                        677.into()
                    } else {
                        23.into()
                    };
                    let expected = stream::run(&c, &a, None, 0, accelerated::BUDGET)?.0;
                    let actual = command(&db, "align_page", a.clone())?;
                    assert_eq!(actual["total"], expected["total"]);
                    assert_eq!(actual["items"], expected["items"]);
                    let mut emitted = 0;
                    let total = visit(&c, &a, 2, &mut |_| {
                        emitted += 1;
                        Ok(())
                    })?;
                    assert_eq!(emitted, 2);
                    assert_eq!(expected["total"], total);
                }
            }
            last = a;
        }
    }
    FORCE.set(false);
    crate::database::lock(&db);
    crate::database::unlock(&db, "test-only".into());
    assert!(command(&db, "align_page", last).is_err());
    crate::database::lock(&db);
    Ok(())
}

#[test]
fn hot_key_repartitions_distinct_amounts_and_preserves_first_exclusions() -> Fallible<()> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("hot.db");
    let mut input = "机会点编码,金额\nOP,1\nOP,1\nOP,5000\nOP,\n".to_string();
    let mut target = "机会点编码,金额\nOP,\n".to_string();
    for i in 0..800 {
        input.push_str(&format!("OP,{}\n", i % 400));
        target.push_str(&format!("OP,{}\n", (i * 37) % 400));
    }
    fs::write(tmp.path().join("A.csv"), input)?;
    fs::write(tmp.path().join("B.csv"), target)?;
    init(&db)?;
    sync(&db, Some(tmp.path()), |_, _, _| {})?;
    let cat = command(&db, "catalog", json!({}))?;
    let sheet = |name| {
        list(&cat)
            .iter()
            .find(|v| text(&v["file"]) == name)
            .unwrap()
    };
    let mut a = json!({"source":sheet("A.csv"),"target":sheet("B.csv"),
        "checks":[{"source":"金额","target":"金额"}],"limit":4,
        "status":"different","uniqueTargets":true,"offset":798});
    a["source"]["column"] = "机会点编码".into();
    a["target"]["column"] = "机会点编码".into();
    let c = open(&db)?;
    let (left, right) = sides(&c, &a)?;
    // Force a secondary hash partition with 400 distinct tuples on one key.
    let mut plan = Plan::prepare(&c, &a, &left, &right, ticket(), 128 * 1024)?;
    let result = plan.serve(&c, &a, None, 0, ticket())?.0;
    assert_eq!(result["total"], 801);
    assert_eq!(result["items"][0]["sourceRow"], 2);
    assert_eq!(result["items"][1]["sourceRow"], 4);
    assert_eq!(result["items"][2]["sourceRow"], 4);
    for status in ["all", "different", "same", "bothBlank"] {
        a["status"] = status.into();
        for unique in [false, true] {
            a["uniqueTargets"] = unique.into();
            for offset in [0, 798, 1596, 641595] {
                a["offset"] = offset.into();
                compare(&c, &a, &mut plan)?;
            }
        }
    }
    Ok(())
}

#[test]
fn stop_token_interrupts_cached_export_and_partition_build() -> Fallible<()> {
    use crate::engine::align_progress as jobs;
    let (_dir, db, a) = field_tests::fixture()?;
    let c = open(&db)?;
    let job = json!({"comparisonId":"partition-cancel-regression"});
    let _active = jobs::enter(&job)?;
    let mut plan = prepare(&c, &a)?;
    let status = jobs::control("align_progress", &job)?;
    assert_eq!(status["stage"], "match");
    assert_eq!(status["done"], PARTITIONS);
    let mut count = 0;
    let result = plan.serve(
        &c,
        &a,
        Some(&mut |_| {
            count += 1;
            jobs::control("align_cancel", &job)?;
            Ok(())
        }),
        usize::MAX,
        ticket(),
    );
    assert!(result.is_err());
    assert_eq!(count, 1);
    assert!(prepare(&c, &a).is_err());
    Ok(())
}
