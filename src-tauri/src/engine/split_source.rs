//! A split source is a read-only, manually refreshed snapshot. Only the query
//! database is opened here. The splitter owns authorization and the DuckDB reader.
use super::*;

pub(super) const PREFIX: &str = "eqs:split:";
pub(super) const READ_ONLY: &str = "拆分库是只读数据源，请通过「刷新拆分库」更新快照";
const INVALID: &str = "拆分库返回的明细格式或行数不一致，请重新加载";

fn source_key(canonical: &str) -> String {
    format!("{PREFIX}{}", key(canonical))
}

// Only the picker-authorized path of this published source may replace the
// saved spelling. An alias can disappear or be retargeted after publication.
pub(super) fn current_signature(path: &str, path_key: &str) -> Option<(i64, i64)> {
    let canonical = canonical_path(Path::new(path)).ok()?;
    if source_key(&canonical) != path_key {
        return None;
    }
    signature(Path::new(&canonical)).ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum Frame {
    Source { headers: Vec<String>, total: u32 },
    Chunk(Vec<Vec<String>>),
}

struct Writer<'a> {
    c: &'a Connection,
    task: u64,
    version: i64,
    sheet: Option<i64>,
    width: usize,
    total: usize,
    written: usize,
}

impl Writer<'_> {
    fn receive(&mut self, frame: Value) -> Fallible<()> {
        check(self.task)?;
        match serde_json::from_value(frame).map_err(|_| INVALID)? {
            Frame::Source { headers, total } if self.sheet.is_none() => {
                if total == 0
                    || headers.is_empty()
                    || headers.iter().any(|v| v.trim().is_empty())
                    || headers.iter().collect::<HashSet<_>>().len() != headers.len()
                {
                    return Err(INVALID.into());
                }
                self.width = headers.len();
                self.total = total as usize;
                let raw = serde_json::to_string(&headers)?;
                // No physical header row or permanent business key. Number the
                // returned details from 1 only within this particular snapshot.
                self.c.execute(
                    "INSERT INTO sheets(version_id,sheet_name,block_key,first_column_num,last_column_num,
                     header_row_num,header_depth,last_row_num,headers_json,schema_hash,key_columns_json,meta_json)
                     VALUES(?1,'拆分明细（只读）','main',1,?2,1,0,?3,?4,?5,'[]',?6)",
                    params![self.version, self.width, total, raw, hash(&raw), r#"{"splitSource":true}"#],
                )?;
                self.sheet = Some(self.c.last_insert_rowid());
            }
            Frame::Chunk(rows) => {
                let sheet = self.sheet.ok_or(INVALID)?;
                if !(1..=256).contains(&rows.len())
                    || rows.len() > self.total - self.written
                    || rows.iter().any(|r| r.len() != self.width)
                {
                    return Err(INVALID.into());
                }
                let mut buffer = rows
                    .into_iter()
                    .enumerate()
                    .map(|(i, row)| {
                        (
                            (self.written + i + 1) as u32,
                            row,
                            json!({"splitSource":true}),
                        )
                    })
                    .collect();
                self.written += write_chunk(self.c, sheet, &[], &mut buffer, self.task)?;
            }
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }
}

pub fn index_split_source(
    db: &Path,
    db_id: &str,
    source: &Path,
    stream: impl FnOnce(&mut dyn FnMut(Value) -> Res<()>) -> Res<usize>,
    progress: impl Fn(usize, usize),
) -> Res<Stats> {
    let task = ticket();
    let result = (|| -> Fallible<Stats> {
        // Preserve the exact path authorized by the native file picker. Use
        // the canonical path for identity, alias detection and change checks.
        let path = source.to_str().ok_or("拆分库路径无效")?;
        let canonical = canonical_path(source)?;
        let actual = Path::new(&canonical);
        if !actual.is_file()
            || !source.extension().is_some_and(|x| x.eq_ignore_ascii_case("duckdb"))
            || key(&canonical) == key(&canonical_path(db)?)
        {
            return Err("请选择有效的拆分库文件（.duckdb）".into());
        }
        let name = source.file_name().and_then(|n| n.to_str()).ok_or("拆分库名称无效")?;
        let k = source_key(&canonical);
        let (mtime, size) = signature(actual)?;
        let mut c = open(db)?;
        // One WAL transaction hides even a new workspace until the worker's
        // terminal count and file stamp agree. Drop/abort rolls back every frame,
        // including the full-text index. Existing readers retain the old snapshot.
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        revision(&tx, &json!({"dbId":db_id}))?;
        check(task)?;
        let workspace: i64 = tx.query_row(
            "INSERT INTO workspaces(root_path,path_key) VALUES(?1,?2)
             ON CONFLICT(path_key) DO UPDATE SET root_path=excluded.root_path WHERE enabled=1 RETURNING id",
            params![path, k], |r| r.get(0),
        ).optional()?.ok_or("此拆分库已停用，请先在「来源与表头」中启用")?;
        let (file, old): (i64, Option<i64>) = tx.query_row(
            "INSERT INTO files(workspace_id,file_path,path_key,file_name) VALUES(?1,?2,?3,?4)
             ON CONFLICT(path_key) DO UPDATE SET file_path=excluded.file_path,file_name=excluded.file_name
             WHERE workspace_id=excluded.workspace_id RETURNING id,active_version_id",
            params![workspace, path, k, name], |r| Ok((r.get(0)?,r.get(1)?)),
        )?;
        tx.execute(
            "INSERT INTO file_versions(file_id,state,mtime_ns,size_bytes,rules_revision,built_ms)
             VALUES(?1,'staging',?2,?3,2,?4)",
            params![file,mtime,size,now()],
        )?;
        let version = tx.last_insert_rowid();
        let mut writer = Writer { c: &tx, task, version, sheet: None, width: 0, total: 0, written: 0 };
        let reported = stream(&mut |frame| {
            writer.receive(frame).map_err(err)?;
            progress(writer.written, writer.total);
            check(task).map_err(err)
        })?;
        check(task)?;
        let count: usize = tx.query_row(
            "SELECT count(*) FROM rows WHERE sheet_id=?1",
            [writer.sheet.ok_or(INVALID)?], |r| r.get(0),
        )?;
        if count != writer.total || count != writer.written || count != reported {
            return Err(INVALID.into());
        }
        let stamp = now();
        publish_version(&tx, file, old, version, stamp)?;
        tx.execute(
            "UPDATE workspaces SET state='online',last_scan_ms=?2,error_msg=NULL WHERE id=?1",
            params![workspace,stamp],
        )?;
        bump(&tx)?;
        let stats = Stats { updated: 1, ..summary(&tx)? };
        if key(&canonical_path(source)?) != key(&canonical) || signature(actual)? != (mtime, size) {
            return Err("读取期间拆分库已变化，请重新加载".into());
        }
        check(task)?;
        tx.commit()?;
        // Retired rows are unreachable now. If cleanup fails, init() retries it
        // next launch. Never report a failed refresh after committing a new one.
        if let Some(previous) = old {
            let _ = c.execute("DELETE FROM file_versions WHERE id=?1 AND state='retired'", [previous]);
        }
        Ok(stats)
    })().map_err(err)?;
    invalidate_alignment(db);
    redis_cache::invalidate(db);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import(db: &Path, id: &str, source: &Path, rows: Value) -> Res<Stats> {
        let n = list(&rows).len();
        index_split_source(
            db,
            id,
            source,
            |send| {
                send(json!({"source":{"headers":["CRM 机会点编码","客户名称"],"total":n}}))?;
                for row in list(&rows) {
                    send(json!({"chunk":[row]}))?;
                }
                Ok(n)
            },
            |_, _| {},
        )
    }

    #[test]
    fn split_source_works_on_either_side_and_only_in_query_scope() -> Res<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let db = tmp.path().join("快速查询.db");
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        // A normal workspace can contain the source file, even if the
        // workspace's own name happens to end with .duckdb.
        let root = tmp.path().join("临时表.duckdb");
        fs::create_dir(&root).map_err(err)?;
        fs::write(
            root.join("机会.csv"),
            "机会点编码,区域\nOP-001,北区\nOP-002,南区\n",
        )
        .map_err(err)?;
        let source = root.join(".").join("客户.duckdb");
        fs::write(&source, b"unchanged").map_err(err)?;
        let fresh = import(
            &db,
            &id,
            &source,
            json!([
                ["OP-001", "甲公司"],
                ["OP-001", "乙公司"],
                ["OP-003", "丙公司"]
            ]),
        )?;
        assert_eq!(fresh.rows, 3);
        assert_eq!(fresh.roots[0].path, source.to_str().unwrap());
        assert!(fresh.roots[0].split_source && fresh.roots[0].last_scan_ms > 0);
        let wid = fresh.roots[0].id;
        let stats = sync(&db, Some(&root), |_, _, _| {})?;
        assert_eq!((stats.updated, stats.rows), (1, 5));
        assert_eq!(rebuild(&db, |_, _, _| {})?.updated, 1);
        init(&db)?;
        let desc = command(&db, "workspaces", json!({}))?;
        assert_eq!(desc["roots"][0]["splitSource"], true);
        assert_eq!(desc["roots"][1]["splitSource"], false);
        assert_eq!(desc["files"][0]["splitSource"], true);
        let cat = command(&db, "catalog", json!({}))?;
        let mut split = cat[0].clone();
        let mut temp = cat[1].clone();
        assert_eq!(split["file"], "客户.duckdb");
        assert_eq!(split["path"], json!(source));
        assert_eq!(split["sheet"], "拆分明细（只读）");
        assert_eq!(split["splitSource"], true);
        assert_eq!(split["lastScanMs"], fresh.roots[0].last_scan_ms);
        assert_eq!(temp["splitSource"], false);
        assert_eq!(list(&command(&db, "version_catalog", json!({}))?).len(), 1);
        split["column"] = "CRM 机会点编码".into();
        temp["column"] = "机会点编码".into();
        for (left, right, expected) in [(&split, &temp, 1), (&temp, &split, 2)] {
            let linked = command(
                &db,
                "search",
                json!({"linkedCell":{
                "source":left,"column":left["column"],"value":"OP-001","matchMode":"exact"
            },"sheetScope":[right]}),
            )?;
            assert_eq!(linked["total"], expected);
            assert_eq!(linked["items"][0]["fileId"], right["fileId"]);
            let cmp = command(&db, "align", json!({"source":left,"target":right}))?;
            assert_eq!(cmp["none"], 1);
            assert_eq!(cmp["details"], 2);
            assert_eq!(cmp["total"], 3);
            assert_eq!(cmp["many"], if expected == 2 { 1 } else { 0 });
        }
        let batch = command(
            &db,
            "batch",
            json!({"entries":["OP-001","OP-002"],"sheetScope":[split],"matchMode":"exact"}),
        )?;
        assert_eq!(batch["total"], 2);
        assert_eq!(batch["unmatchedKeywords"], json!(["OP-002"]));
        for op in ["retry", "preview", "review", "rules", "keys"] {
            assert_eq!(
                command(&db, op, json!({"fileId":split["fileId"]})).unwrap_err(),
                READ_ONLY
            );
        }
        assert_eq!(
            command(&db, "relocate", json!({"id":wid,"path":tmp.path()})).unwrap_err(),
            READ_ONLY
        );
        command(&db, "toggle", json!({"id":wid,"enabled":false}))?;
        let alias = root.join("客户.duckdb");
        assert!(
            index_split_source(&db, &id, &alias, |_| panic!("disabled source"), |_, _| {})
                .unwrap_err()
                .contains("停用")
        );
        assert_eq!(search(&db, "OP-001", 0, 20)?.items.len(), 1);
        assert_eq!(list(&command(&db, "catalog", json!({}))?).len(), 1);
        assert!(command(&db, "align", json!({"source":temp,"target":split})).is_err());
        command(&db, "toggle", json!({"id":wid,"enabled":true}))?;
        assert_eq!(search(&db, "OP-001", 0, 20)?.items.len(), 3);
        assert_eq!(remove(&db, wid)?.rows, 2);
        assert_eq!(fs::read(&source).map_err(err)?, b"unchanged");
        assert!(search(&db, "甲公司", 0, 20)?.items.is_empty());
        Ok(())
    }

    #[test]
    fn split_source_survives_encrypted_restart_across_chunk_boundary() -> Res<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let db = tmp.path().join("加密查询.db");
        let source = tmp.path().join("订单.duckdb");
        fs::write(&source, b"unchanged").map_err(err)?;
        crate::database::unlock(&db, "test-only".into());
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let progress = std::cell::RefCell::new(Vec::new());
        let rows = (1..=256)
            .map(|n| vec![format!("HT-{n:06}"), "北区".to_owned()])
            .collect::<Vec<_>>();
        let got = index_split_source(
            &db,
            &id,
            &source,
            |send| {
                send(json!({"source":{"headers":["订单编号","分区"],"total":257}}))?;
                send(json!({"chunk":rows}))?;
                send(json!({"chunk":[["HT-000257","南区"]]}))?;
                Ok(257)
            },
            |done, total| progress.borrow_mut().push((done, total)),
        )?;
        assert_eq!(got.rows, 257);
        assert_eq!(progress.into_inner(), [(0, 257), (256, 257), (257, 257)]);
        crate::database::lock(&db);
        crate::database::unlock(&db, "test-only".into());
        init(&db)?;
        let last = search(&db, "HT-000257", 0, 10)?.items;
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].row, 257);
        assert_eq!(last[0].values[0], "HT-000257");
        crate::database::lock(&db);
        Ok(())
    }

    #[test]
    fn split_source_rejects_partial_or_stale_streams_without_publication() -> Res<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let db = tmp.path().join("索引.db");
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let source = tmp.path().join("客户.duckdb");
        fs::write(&source, b"first").map_err(err)?;
        let header = json!({"source":{"headers":["客户"],"total":1}});
        let chunk = json!({"chunk":[["新数据"]]});
        assert!(index_split_source(
            &db,
            "wrong",
            &source,
            |_| panic!("wrong library"),
            |_, _| {}
        )
        .is_err());
        for frames in [
            vec![],
            vec![chunk.clone()],
            vec![header.clone()],
            vec![header.clone(), header.clone()],
            vec![header.clone(), json!({"chunk":[["x","y"]]})],
            vec![header.clone(), json!({"chunk":[[12]]})],
            vec![header.clone(), chunk.clone(), chunk.clone()],
            vec![json!({"source":{"headers":["客户"],"total":0}})],
            vec![json!({"source":{"headers":["客户","客户"],"total":1}})],
        ] {
            assert!(index_split_source(
                &db,
                &id,
                &source,
                |send| {
                    for frame in frames {
                        send(frame)?;
                    }
                    Ok(1)
                },
                |_, _| {}
            )
            .is_err());
            assert!(stats(&db)?.roots.is_empty());
        }
        import(&db, &id, &source, json!([["001", "旧数据"]]))?;
        let before = command(&db, "workspaces", json!({}))?;
        for failure in ["interrupted", "invalid-count", "source-changed"] {
            let result = index_split_source(
                &db,
                &id,
                &source,
                |send| {
                    send(header.clone())?;
                    send(chunk.clone())?;
                    assert_eq!(search(&db, "旧数据", 0, 10)?.items.len(), 1);
                    assert!(search(&db, "新数据", 0, 10)?.items.is_empty());
                    match failure {
                        "interrupted" => Err("任务已取消".into()),
                        "invalid-count" => Ok(2),
                        _ => {
                            fs::write(&source, b"changed externally").map_err(err)?;
                            Ok(1)
                        }
                    }
                },
                |_, _| {},
            );
            assert!(result.is_err());
            assert_eq!(command(&db, "workspaces", json!({}))?, before);
            let c = open(&db).map_err(err)?;
            for table in ["files", "file_versions", "sheets", "rows", "rows_fts"] {
                let count: i64 = c
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .map_err(err)?;
                assert_eq!(count, 1, "{table}");
            }
        }
        Ok(())
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn p03_pin_uses_authorized_alias_but_never_a_same_named_library() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let db = root.join("查询.db");
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let source = root.join("real").join("客户.duckdb");
        let other = root.join("other").join("客户.duckdb");
        let alias = root.join("alias").join("客户.duckdb");
        for path in [&source, &other] {
            fs::create_dir(path.parent().unwrap())?;
            fs::write(path, b"same size")?;
        }
        // File name, size, timestamp and row content are all insufficient proof.
        fs::OpenOptions::new()
            .write(true)
            .open(&other)?
            .set_modified(fs::metadata(&source)?.modified()?)?;
        assert_eq!(signature(&source)?, signature(&other)?);

        #[cfg(unix)]
        let link = |target: &str| -> Fallible<()> {
            fs::create_dir_all(root.join("alias"))?;
            std::os::unix::fs::symlink(root.join(target).join("客户.duckdb"), &alias)?;
            Ok(())
        };
        #[cfg(unix)]
        let unlink = || fs::remove_file(&alias);
        #[cfg(windows)]
        let link = |target: &str| -> Fallible<()> {
            // A directory junction does not require developer mode or elevation.
            let status = std::process::Command::new("cmd.exe")
                .current_dir(root)
                .args(["/d", "/c", "mklink", "/J", "alias", target])
                .status()?;
            assert!(status.success());
            Ok(())
        };
        #[cfg(windows)]
        let unlink = || fs::remove_dir(root.join("alias"));

        let rows = json!([["001", "甲公司"]]);
        link("real")?;
        let initial = import(&db, &id, &alias, rows.clone())?;
        let hit = search(&db, "甲公司", 0, 1)?.items.remove(0);
        pin(&db, hit.id)?;
        let pin = &pins(&db)?[0];
        command(&db, "edit", json!({"id":pin.id,"note":"保留原路径"}))?;
        let verify = || command(&db, "check", json!({"ids":[pin.id]}));
        assert_eq!(verify()?[0]["status"], "unchanged");
        assert!(command(&db, "snapshot_candidates", json!({"id":pin.id})).is_err());

        unlink()?;
        link("other")?;
        assert_eq!(verify()?[0]["status"], "unverified");
        let separate = import(&db, &id, &other, rows.clone())?;
        assert_eq!(separate.files, 2);
        let wrong = command(&db, "search", json!({"workspaceId":separate.roots[1].id}))?;
        assert!(!yes(&wrong["items"][0]["pinned"]));
        assert!(command(
            &db,
            "refresh",
            json!({"id":pin.id,"manual":true,
            "candidateId":wrong["items"][0]["id"]})
        )
        .is_err());

        let refreshed = import(&db, &id, &source, rows.clone())?;
        assert_eq!(refreshed.files, 2);
        assert_eq!(refreshed.roots[0].id, initial.roots[0].id);
        unlink()?;
        import(&db, &id, &source, rows)?;
        let report = verify()?;
        assert_eq!(report[0]["status"], "unchanged");
        assert_eq!(report[0]["candidates"][0]["path"], json!(source));
        assert_eq!(report[0]["candidates"][0]["fileId"], hit.file_id);
        assert_eq!(report[0]["candidates"][0]["pinId"], pin.id);
        assert!(!pins(&db)?[0].stale);
        import(
            &db,
            &id,
            &source,
            json!([["002", "乙公司"], ["001", "甲公司"]]),
        )?;
        let moved = verify()?;
        assert_eq!(moved[0]["status"], "moved");
        command(
            &db,
            "refresh",
            json!({"id":pin.id,"candidateId":moved[0]["candidates"][0]["id"]}),
        )?;
        let saved = &pins(&db)?[0];
        assert_eq!(saved.path, alias.to_str().unwrap());
        assert_eq!(saved.note, "保留原路径");
        assert_eq!(saved.row, 2);
        assert_eq!(verify()?[0]["status"], "unchanged");
        remove(&db, initial.roots[0].id)?;
        assert_eq!(verify()?[0]["status"], "unverified");
        assert!(pins(&db)?[0].stale);
        Ok(())
    }

    #[test]
    fn split_source_reuses_file_identity_but_pins_never_follow_an_ordinal() -> Res<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let db = tmp.path().join("索引.db");
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let source = tmp.path().join("客户.duckdb");
        let second = tmp.path().join("另一库.duckdb");
        fs::write(&source, b"first").map_err(err)?;
        fs::write(&second, b"second").map_err(err)?;
        import(&db, &id, &source, json!([["001", "甲公司"]]))?;
        let hit = search(&db, "甲公司", 0, 10)?.items.remove(0);
        assert_eq!(hit.row, 1);
        assert_eq!(hit.meta["splitSource"], true);
        pin(&db, hit.id)?;
        pin(&db, hit.id)?;
        let saved = pins(&db)?;
        assert_eq!(saved.len(), 1);
        let verify = || command(&db, "check", json!({"ids":[saved[0].id]}));
        assert_eq!(verify()?[0]["status"], "unchanged");
        import(&db, &id, &second, json!([["003", "丙公司"]]))?;
        let refreshed = import(
            &db,
            &id,
            &source,
            json!([["002", "乙公司"], ["001", "甲公司"]]),
        )?;
        assert_eq!((refreshed.files, refreshed.rows), (2, 3));
        let updated = search(&db, "甲公司", 0, 10)?.items.remove(0);
        assert_eq!(updated.file_id, hit.file_id);
        assert_eq!(updated.row, 2);
        assert_eq!(verify()?[0]["status"], "moved");
        import(&db, &id, &source, json!([["002", "乙公司"]]))?;
        assert_eq!(verify()?[0]["status"], "unverified");
        assert!(search(&db, "甲公司", 0, 10)?.items.is_empty());
        assert_eq!(remove(&db, hit.workspace_id)?.rows, 1);
        let saved = pins(&db)?;
        assert!(saved[0].stale);
        assert_eq!(saved[0].values, hit.values);
        assert_eq!(fs::read(&source).map_err(err)?, b"first");
        Ok(())
    }
}
