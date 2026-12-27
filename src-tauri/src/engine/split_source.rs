//! A split source is a read-only, manually refreshed snapshot. Only the query
//! database is opened here. The splitter owns authorization and the DuckDB reader.
use super::*;
pub(super) mod facets;
mod full_text;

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

// Publish by swapping the active pointer once. Until then a first-time
// workspace is disabled and has no scan date. On refresh the previous version
// and spelling of the source remain visible, including during recovery.
const BATCH_ROWS: usize = 8192;
const BATCH_BYTES: usize = 4 * 1024 * 1024;

fn begin(c: &Connection) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)
}

// Retire a split workspace before draining it. Readers see either the complete
// snapshot or no source, even if the application exits during reclamation.
pub(super) fn detach(tx: &rusqlite::Transaction<'_>, workspace: i64) -> Fallible<Vec<i64>> {
    if tx.execute(
        "UPDATE workspaces SET enabled=0,last_scan_ms=NULL,error_msg=NULL
         WHERE id=?1 AND path_key GLOB 'eqs:split:*'",
        [workspace],
    )? == 0
    {
        return Ok(Vec::new());
    }
    tx.execute(
        "UPDATE files SET active_version_id=NULL WHERE workspace_id=?1",
        [workspace],
    )?;
    let versions = tx
        .prepare(
            "UPDATE file_versions SET state='retired'
         WHERE file_id IN (SELECT id FROM files WHERE workspace_id=?1) RETURNING id",
        )?
        .query_map([workspace], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<i64>>>()?;
    Ok(versions)
}

// Foreign-key cascades alone would put an entire 10M-row snapshot and its
// FTS tombstones in one WAL transaction. Only drain an unpublished version,
// rechecking ownership under the write lock on each pass.
pub(super) fn discard(c: &Connection, version: i64) -> Fallible<()> {
    let mut first = true;
    let mut drain = full_text::Drain::Normal;
    loop {
        let tx = begin(c)?;
        let owner: Option<i64> = tx.query_row(
            "SELECT v.file_id FROM file_versions v JOIN files f ON f.id=v.file_id
             WHERE v.id=?1 AND v.state IN ('staging','retired') AND f.active_version_id IS NOT v.id",
            [version], |r| r.get(0),
        ).optional()?;
        let Some(file) = owner else { return Ok(()) };
        if first
            && crate::database::compact_index(&tx)?
            && tx.query_row(
                "SELECT path_key GLOB 'eqs:split:*' FROM files WHERE id=?1",
                [file],
                |r| r.get::<_, bool>(0),
            )?
        {
            drain = full_text::retire(&tx, version)?;
        }
        first = false;
        let removed = drain.batch(&tx, version)?;
        if removed < BATCH_ROWS {
            tx.execute("DELETE FROM file_versions WHERE id=?1", [version])?;
            tx.execute(
                "DELETE FROM workspaces WHERE enabled=0 AND last_scan_ms IS NULL
                 AND path_key GLOB 'eqs:split:*' AND id=(SELECT workspace_id FROM files WHERE id=?1)
                 AND NOT EXISTS(SELECT 1 FROM files f JOIN file_versions v ON v.file_id=f.id
                                WHERE f.workspace_id=workspaces.id)",
                [file],
            )?;
            tx.commit()?;
            return Ok(());
        }
        tx.commit()?;
    }
}

pub(super) fn recover(c: &Connection) -> Fallible<()> {
    let abandoned = c
        .prepare("SELECT id FROM file_versions WHERE state IN ('staging','retired')")?
        .query_map([], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in abandoned {
        discard(c, id)?;
    }
    Ok(())
}

struct Writer<'a> {
    c: &'a Connection,
    replacement: Option<&'a str>,
    task: u64,
    version: i64,
    sheet: Option<i64>,
    width: usize,
    total: usize,
    written: usize,
    bytes: usize,
    present: Vec<bool>,
    pending: Vec<usize>,
    facets: facets::Builder,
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
                self.present = vec![false; self.width];
                self.pending = (0..self.width).collect();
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
                self.facets = facets::Builder::start(self.c, self.width, self.total)?;
            }
            Frame::Chunk(rows) => {
                let sheet = self.sheet.ok_or(INVALID)?;
                if !(1..=256).contains(&rows.len())
                    || rows.len() > self.total - self.written
                    || rows.iter().any(|r| r.len() != self.width)
                {
                    return Err(INVALID.into());
                }
                self.facets.push(self.c, sheet, &rows)?;
                // Precompute column presence for the *complete* snapshot.
                // A normally empty column should not force 10M JSON parses
                // each time a user selects the source in the tree.
                self.pending.retain(|&i| {
                    self.present[i] = rows.iter().any(|row| !row[i].trim().is_empty());
                    !self.present[i]
                });
                self.bytes += rows.iter().flatten().map(|v| v.len() + 3).sum::<usize>();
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
                self.written +=
                    write_chunk(self.c, sheet, &[], &mut buffer, self.task, self.replacement)?;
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
        let c = open(db)?;
        let tx = begin(&c)?;
        let (_, rev) = revision(&tx, &json!({"dbId":db_id}))?;
        check(task)?;
        let (workspace, was_enabled): (i64,bool) = tx.query_row(
            "INSERT INTO workspaces(root_path,path_key,enabled) VALUES(?1,?2,0)
             ON CONFLICT(path_key) DO UPDATE SET path_key=excluded.path_key WHERE enabled=1
             RETURNING id,enabled",
            params![path, k], |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional()?.ok_or("此拆分库已停用，请先在「来源与表头」中启用")?;
        let (file, old): (i64, Option<i64>) = tx.query_row(
            "INSERT INTO files(workspace_id,file_path,path_key,file_name) VALUES(?1,?2,?3,?4)
             ON CONFLICT(path_key) DO UPDATE SET path_key=excluded.path_key
             WHERE workspace_id=excluded.workspace_id RETURNING id,active_version_id",
            params![workspace, path, k, name], |r| Ok((r.get(0)?,r.get(1)?)),
        )?;
        tx.execute(
            "INSERT INTO file_versions(file_id,state,mtime_ns,size_bytes,rules_revision,built_ms)
             VALUES(?1,'staging',?2,?3,?5,?4)",
            params![file,mtime,size,now(),query::INDEX_RULES],
        )?;
        let version = tx.last_insert_rowid();
        let mut staged = false;
        let job = (|| -> Fallible<Stats> {
            let replacement = full_text::Replacement::start(&tx, old, version)?;
            let mut writer = Writer { c: &c, task, version, sheet: None, width: 0, total: 0, written: 0, bytes: 0, present: vec![], pending: vec![], facets: facets::Builder::default(),
                replacement: replacement.as_ref().map(|r| r.target()) };
            let mut start = 0;
            // Take/replace the transaction on batch boundaries. An error drops
            // the pending tail before we reclaim any previously committed pages.
            let mut window = Some(tx);
            let reported = stream(&mut |frame| {
                writer.receive(frame).map_err(err)?;
                if writer.written < writer.total &&
                   (writer.written - start >= BATCH_ROWS || writer.bytes >= BATCH_BYTES) {
                    window.take().ok_or(INVALID)?.commit().map_err(err)?;
                    staged = true;
                    start = writer.written;
                    writer.bytes = 0;
                    if fs2::available_space(db).is_ok_and(|n| n < 128 * 1024 * 1024) {
                        return Err("查询资料库所在磁盘剩余空间不足，请释放空间后重试".into());
                    }
                    window = Some(begin(&c).map_err(err)?);
                }
                progress(writer.written, writer.total);
                check(task).map_err(err)
            })?;
            check(task)?;
            let tx = window.take().ok_or(INVALID)?;
            revision(&tx, &json!({"dbId":db_id,"revision":rev}))?;
            // Record the actual envelope, including holes. Never infer an
            // FTS rowid from Excel row numbers, sheet order or the source path.
            let (count, lo, hi): (usize, i64, i64) = tx.query_row(
                "SELECT count(*),coalesce(min(id),0),coalesce(max(id),0) FROM rows WHERE sheet_id=?1",
                [writer.sheet.ok_or(INVALID)?], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
            )?;
            if count != writer.total || count != writer.written || count != reported {
                return Err(INVALID.into());
            }
            writer.facets.finish(&tx, writer.sheet.ok_or(INVALID)?)?;
            let stamp = now();
            let bits: String = writer.present.iter().map(|&v| if v { '1' } else { '0' }).collect();
            tx.execute("UPDATE file_versions SET fingerprint=?1 WHERE id=?2 AND state='staging'",
                       params![format!("split-columns-v2:{lo}:{hi}:{bits}"),version])?;
            if let Some(index) = replacement {
                index.publish(&tx, count)?;
            }
            publish_version(&tx, file, old, version, stamp)?;
            if tx.execute(
                "UPDATE workspaces SET enabled=1,root_path=?2,state='online',last_scan_ms=?3,error_msg=NULL
                 WHERE id=?1 AND enabled=?4 AND path_key=?5",
                params![workspace,path,stamp,was_enabled,k],
            )? != 1 || tx.execute(
                "UPDATE files SET file_path=?2,file_name=?3 WHERE id=?1 AND workspace_id=?4 AND path_key=?5",
                params![file,path,name,workspace,k],
            )? != 1 {
                return Err("来源已更新，请重试".into());
            }
            bump(&tx)?;
            let stats = Stats { updated: 1, ..summary(&tx)? };
            if key(&canonical_path(source)?) != key(&canonical) || signature(actual)? != (mtime, size) {
                return Err("读取期间拆分库已变化，请重新加载".into());
            }
            check(task)?;
            tx.commit()?;
            Ok(stats)
        })();
        // init() retries a failed cleanup. A successful pointer swap is final.
        match job {
            Ok(_) => if let Some(previous) = old { let _ = discard(&c, previous); },
            Err(_) if staged => { let _ = discard(&c, version); },
            Err(_) => {}
        }
        job
    })().map_err(err)?;
    invalidate_alignment(db);
    redis_cache::invalidate(db);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows(send: &mut dyn FnMut(Value) -> Res<()>) -> Res<()> {
        send(json!({"source":{"headers":["编号","全空","末行才有"],"total":BATCH_ROWS+1}}))?;
        let block = json!({"chunk":vec![["新快照","  ",""];256]});
        for _ in 0..BATCH_ROWS / 256 {
            send(block.clone())?;
        }
        Ok(())
    }

    fn counts(db: &Path, expected: usize) -> Fallible<()> {
        let c = open(db)?;
        for table in ["rows", "rows_fts"] {
            let n: usize =
                c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
            assert_eq!(n, expected, "{table}");
        }
        Ok(())
    }

    #[test]
    fn windows_are_private_until_complete_and_cleanup_is_recoverable() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("查询.db");
        let source = tmp.path().join("保留.duckdb");
        fs::write(&source, b"original")?;
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        // Simulate process exit after the first durable window without
        // executing the usual error cleanup. No pending source may leak out.
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            index_split_source(
                &db,
                &id,
                &source,
                |send| {
                    windows(send)?;
                    panic!("simulated interrupted process");
                },
                |_, _| {},
            )
        }));
        assert!(crashed.is_err());
        counts(&db, BATCH_ROWS)?;
        assert_eq!(stats(&db)?.rows, 0);
        assert_eq!(command(&db, "workspaces", json!({}))?["roots"], json!([]));
        assert_eq!(command(&db, "catalog", json!({}))?, json!([]));
        assert_eq!(
            command(&db, "search", json!({"query":"新快照"}))?["total"],
            0
        );
        init(&db)?;
        counts(&db, 0)?;
        let previous = import(&db, &id, &source, json!([["旧快照", "客户"]]))?;
        let root = previous.roots[0].id;
        let rev = command(&db, "get", json!({}))?["revision"].clone();
        let failed = index_split_source(
            &db,
            &id,
            &source,
            |send| {
                windows(send)?;
                assert_eq!(stats(&db)?.rows, 1);
                assert_eq!(
                    command(&db, "search", json!({"query":"旧快照"}))?["total"],
                    1
                );
                assert_eq!(
                    command(&db, "search", json!({"query":"新快照"}))?["total"],
                    0
                );
                Err("手动取消".into())
            },
            |_, _| {},
        );
        assert_eq!(failed.err().as_deref(), Some("手动取消"));
        counts(&db, 1)?;
        assert_eq!(command(&db, "get", json!({}))?["revision"], rev);
        let current = index_split_source(
            &db,
            &id,
            &source,
            |send| {
                windows(send)?;
                send(json!({"chunk":[["尾部","","有值"]]}))?;
                Ok(BATCH_ROWS + 1)
            },
            |_, _| {},
        )?;
        assert_eq!(current.rows, BATCH_ROWS + 1);
        assert_eq!(current.roots[0].id, root);
        counts(&db, BATCH_ROWS + 1)?;
        let scope = command(&db, "catalog", json!({}))?;
        let last = command(
            &db,
            "search",
            json!({"sheetScope":scope,"offset":BATCH_ROWS,"limit":2}),
        )?;
        assert_eq!(last["total"], BATCH_ROWS + 1);
        assert_eq!(last["items"][0]["values"], json!(["尾部", "", "有值"]));
        assert_eq!(last["groups"][0]["empty"], json!(["全空"]));
        assert_eq!(
            command(&db, "search", json!({"query":"旧快照"}))?["total"],
            0
        );
        // The active pointer must win over any stale cleanup call.
        let c = open(&db)?;
        let active: i64 = c.query_row("SELECT active_version_id FROM files", [], |r| r.get(0))?;
        discard(&c, active)?;
        counts(&db, BATCH_ROWS + 1)?;
        assert_eq!(remove(&db, root)?.rows, 0);
        counts(&db, 0)?;
        assert_eq!(
            c.query_row("SELECT count(*) FROM workspaces", [], |r| r
                .get::<_, i64>(0))?,
            0
        );
        assert_eq!(fs::read(source)?, b"original");
        Ok(())
    }

    #[test]
    fn large_replacement_rolls_back_recovers_and_preserves_independent_sources() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("日更.db");
        crate::database::unlock(&db, "encrypted daily data".into());
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let root = tmp.path().join("临时");
        fs::create_dir(&root)?;
        let csv = root.join("客户.csv");
        fs::write(&csv, "机会点编码,名称\nTEMP01,临时甲\nTEMP02,临时乙\n")?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let second = tmp.path().join("其他.duckdb");
        fs::write(&second, b"also read-only")?;
        let other = import(&db, &id, &second, json!([["OTHER01", "另一库"]]))?
            .roots
            .into_iter()
            .find(|r| r.split_source)
            .unwrap()
            .id;
        let source = tmp.path().join("日更.duckdb");
        fs::write(&source, b"read-only")?;
        let n = full_text::MIN_BULK;
        let load = |last: &str| {
            index_split_source(
                &db,
                &id,
                &source,
                |send| {
                    send(json!({"source":{"headers":["编号","名称"],"total":n+1}}))?;
                    let chunk = json!({"chunk":vec![["编号","客户"];256]});
                    for _ in 0..n / 256 {
                        send(chunk.clone())?;
                    }
                    send(json!({"chunk":[[last,"尾行"]]}))?;
                    Ok(n + 1)
                },
                |_, _| {},
            )
        };
        let hit = |q: &str| -> Fallible<u64> {
            Ok(command(&db, "search", json!({"query":q}))?["total"]
                .as_u64()
                .unwrap())
        };
        let shadows = || -> Fallible<i64> {
            Ok(open(&db)?.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name GLOB 'eqs_split_fts_*'",
                [],
                |r| r.get(0),
            )?)
        };
        let stats = load("OLD999")?;
        let wid = stats
            .roots
            .iter()
            .find(|r| r.split_source && r.id != other)
            .unwrap()
            .id;
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            index_split_source(
                &db,
                &id,
                &source,
                |send| {
                    windows(send)?;
                    panic!("forced exit after committing a private FTS window")
                },
                |_, _| {},
            )
        }));
        assert!(crashed.is_err());
        assert!(shadows()? > 0);
        assert_eq!(hit("OLD999")?, 1);
        assert_eq!(hit("新快照")?, 0);
        crate::database::lock(&db);
        crate::database::unlock(&db, "encrypted daily data".into());
        init(&db)?;
        assert_eq!(shadows()?, 0);
        counts(&db, n + 4)?;
        // Reject the publication *after* the index has been renamed.
        open(&db)?.execute_batch(
            "CREATE TRIGGER stop_publication BEFORE UPDATE OF state ON file_versions
            WHEN NEW.state='ready' BEGIN SELECT RAISE(ABORT,'fail publication'); END;",
        )?;
        let failed = import(&db, &id, &source, json!([["FAIL999", "不要发布"]]));
        open(&db)?.execute_batch("DROP TRIGGER stop_publication")?;
        assert!(
            matches!(failed,Err(ref e) if e.contains("fail publication")),
            "{failed:?}"
        );
        assert_eq!(shadows()?, 0);
        assert_eq!(hit("OLD999")?, 1);
        assert_eq!(hit("FAIL999")?, 0);
        // Disabled sources must remain indexed through swaps and removals.
        open(&db)?.execute("UPDATE workspaces SET enabled=0 WHERE id=?1", [other])?;
        load("NEW999")?;
        crate::database::lock(&db);
        crate::database::unlock(&db, "encrypted daily data".into());
        init(&db)?;
        assert_eq!(shadows()?, 0);
        assert_eq!(hit("OLD999")?, 0);
        assert_eq!(hit("NEW999")?, 1);
        assert_eq!(hit("TEMP02")?, 1);
        counts(&db, n + 4)?;
        remove(&db, wid)?;
        init(&db)?;
        counts(&db, 3)?;
        open(&db)?.execute("UPDATE workspaces SET enabled=1 WHERE id=?1", [other])?;
        assert_eq!(hit("OTHER01")?, 1);
        assert_eq!(hit("TEMP01")?, 1);
        assert_eq!(hit("NEW999")?, 0);
        fs::write(&csv, "机会点编码,名称\nTEMP12345,新客户\n")?;
        sync(&db, None, |_, _, _| {})?;
        assert_eq!(hit("TEMP02")?, 0);
        assert_eq!(hit("TEMP12345")?, 1);
        counts(&db, 2)?;
        assert_eq!(fs::read(source)?, b"read-only");
        open(&db)?.execute(
            "INSERT INTO rows_fts(rows_fts,rank) VALUES('integrity-check',1)",
            [],
        )?;
        crate::database::lock(&db);
        Ok(())
    }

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
    fn indexed_regions_choices_and_legacy_pages_match_the_full_scan() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("地区.db");
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let src = tmp.path().join("测试.duckdb");
        fs::write(&src, b"original")?;
        let n = 8192 + 7;
        let load = |reversed: bool| {
            index_split_source(
                &db,
                &id,
                &src,
                |send| {
                    send(
                        json!({"source":{"headers":["分区","层级","客户","币种","南区字段","全空"],"total":n}}),
                    )?;
                    for start in (0..n).step_by(256) {
                        let chunk = (start..(start + 256).min(n))
                            .map(|i| {
                                let north = (i % 2 == 0) != reversed;
                                json!([
                                    if north { "北区" } else { "南区" },
                                    (["a", "Ａ", " A ", "B", ""][i % 5]),
                                    if i == 8197 {
                                        "客户08197北区".to_owned()
                                    } else {
                                        format!("客户{i:05}")
                                    },
                                    if i % 4 == 1 { "USD" } else { "CNY" },
                                    if north { "" } else { "仅南区" },
                                    ""
                                ])
                            })
                            .collect::<Vec<_>>();
                        send(json!({"chunk":chunk}))?;
                    }
                    Ok(n)
                },
                |_, _| {},
            )
        };
        load(false)?;
        let tab = &command(&db, "catalog", json!({}))?[0];
        let cache = coverage::Cache::default();
        let run = |op: &str, mut args: Value| -> Fallible<Value> {
            for k in ["sheet", "fileId", "block"] {
                args[k] = tab[k].clone();
            }
            args["groupBy"] = "sheet".into();
            let c = open(&db)?;
            let a = result::run_with(&c, &args, op, None, Some(&cache))?.0;
            let b = result::run(&c, &args, op)?.0;
            if op == "profile_values" {
                assert_eq!(a, b, "profile {args}");
            }
            for k in ["items", "groups", "total", "hasMore", "sheetCounts"] {
                assert_eq!(a[k], b[k], "{k}, {args}");
            }
            Ok(a)
        };
        let north = json!({"column":"分区","values":["北区"]});
        let south = json!({"column":"分区","values":["南区"]});
        let level = json!({"column":"层级","values":[" a ",""]});
        let client = json!({"column":"客户","values":["客户00000","客户00001","客户08198"]});
        let req = json!({"sourceFilters":[north],"limit":20,"offset":4080});
        let page = run("search", req.clone())?;
        assert_eq!(page["total"], 4100);
        assert_eq!(page["groups"][0]["empty"], json!(["南区字段", "全空"]));
        assert_eq!(
            run("search", json!({"sourceFilters":[south]}))?["total"],
            4099
        );
        assert_eq!(
            run("search", json!({"sourceFilters":[north,client]}))?["total"],
            2
        );
        run(
            "search",
            json!({"sourceFilters":[north,level],"offset":550,"limit":20}),
        )?;
        run("search", json!({"sourceFilters":[level]}))?;
        run("search", json!({"query":"层级:a","offset":4000}))?;
        run("search", json!({"query":"分区:北区","limit":50}))?;
        run("search", json!({"query":"南区","limit":12}))?;
        run("search", json!({"query":"未匹配","limit":12}))?;
        run("search", json!({"query":"客户:南区","limit":12}))?;
        run("search", json!({"query":"客户:北区","limit":12}))?;
        // A matching high-cardinality field in a 南区 row must survive even
        // if the region dictionary proves the other 4,100 matches.
        assert_eq!(
            run("search", json!({"query":"北区","offset":4098,"limit":8}))?["total"],
            4101
        );
        assert_eq!(
            run("search", json!({"query":"北区","sourceFilters":[south]}))?["total"],
            1
        );
        for word in ["客户", "层级:a", "分区:南区", "客户:户006", "币种:USD"] {
            for off in [0, 1_997] {
                run(
                    "search",
                    json!({"query":word,"sourceFilters":[south],"limit":23,"offset":off}),
                )?;
                run(
                    "search",
                    json!({"query":word,"sourceFilters":[level,north],"limit":23,"offset":off}),
                )?;
            }
        }
        let g = &page["items"][0]["group"];
        // Compare streamed export with the original materialized contract.
        // Include disjoint rectangles, deep ranks and a filtered selection.
        let selected_id = page["items"][0]["id"].as_i64().unwrap();
        let mut cols = json!({});
        cols[text(g)] = json!(["币种", "客户", "分区"]);
        let range = json!({"ids":[],"columns":cols,"ranges":[
            {"group":g,"first":23,"last":21,"columns":["客户"]},
            {"group":g,"first":22,"last":26,"columns":["币种"]},
            {"group":g,"first":4088,"last":4112,"columns":["分区"]}]});
        let mut cells = json!({});
        cells[selected_id.to_string()] = json!(["客户"]);
        for (sort, selection, filter) in [
            (
                json!({"column":"客户","desc":true}),
                range.clone(),
                json!([north]),
            ),
            (json!({"column":"层级"}), range.clone(), json!([])),
            (Value::Null, range.clone(), json!([north])),
            (
                json!({"column":"客户"}),
                json!({"all":true,"except":[selected_id],"columns":cols,"cells":cells}),
                json!([client]),
            ),
            (
                json!({"column":"分区"}),
                json!({"all":true,"columns":cols}),
                json!([client]),
            ),
        ] {
            let a = json!({"fileId":tab["fileId"],"sheet":tab["sheet"],"block":tab["block"],"groupBy":"sheet",
                "sort":sort,"selection":selection,"sourceFilters":filter,"limit":1});
            let c = open(&db)?;
            let expected = result::run(&c, &a, "select")?.1;
            assert!(!expected.is_empty());
            let mut actual = Vec::new();
            let left = result::run_with(
                &c,
                &a,
                "select",
                Some(&mut |h| {
                    actual.push(h);
                    Ok(())
                }),
                Some(&cache),
            )?
            .1;
            assert!(left.is_empty(), "unexpected materialization");
            assert_eq!(actual.len(), expected.len());
            for (received, reference) in actual.iter().zip(expected.iter()) {
                assert_eq!(json!(received), json!(reference));
            }
            if !selection["ranges"].is_null() && !sort.is_null() {
                let summary = result::run_with(&c, &a, "summarize", None, Some(&cache))?.0;
                assert_eq!(summary, result::run(&c, &a, "summarize")?.0);
            }
            let mut received = 0;
            assert!(visit_selected(&db, &a, &mut |_| {
                received += 1;
                Err("取消".into())
            })
            .is_err());
            assert_eq!(received, 1);
        }
        for cond in [
            json!({"column":"层级","exact":true,"value":"Ａ","group":g}),
            json!({"column":"层级","value":" A ","group":g}),
            json!({"column":"层级","values":["b",""],"group":g}),
            json!({"column":"层级","missing":true,"group":g}),
            json!({"column":"不存在","missing":true,"group":g}),
            json!({"column":"分区","values":["南区"],"group":"different"}),
            json!({"column":"客户","value":"户081"}),
        ] {
            run(
                "search",
                json!({"filters":[north,cond],"offset":2,"limit":11}),
            )?;
            run(
                "search",
                json!({"filters":[cond],"query":"分区:北区","limit":10}),
            )?;
            run(
                "profile_values",
                json!({"column":"币种","group":g,"filters":[cond,south]}),
            )?;
        }
        for col in ["分区", "层级", "客户", "南区字段", "全空", "无此列"] {
            for desc in [false, true] {
                let sort = json!({"column":col,"desc":desc});
                for off in [0, 7974, 8198] {
                    run("search", json!({"sort":sort,"limit":16,"offset":off}))?;
                }
                run(
                    "search",
                    json!({"sort":sort,"limit":12,"offset":800,"query":"币种:USD","sourceFilters":[level]}),
                )?;
                run(
                    "search",
                    json!({"sort":sort,"limit":12,"offset":23,"filters":[north]}),
                )?;
                run(
                    "search",
                    json!({"sort":sort,"limit":12,"offset":1,"sourceFilters":[client]}),
                )?;
            }
        }
        for col in ["客户", "层级", "南区字段", "无此列"] {
            for q in ["", "户081", "Ａ"] {
                run(
                    "profile_values",
                    json!({"column":col,"group":g,"searchValue":q,"filters":[level,south]}),
                )?;
            }
        }
        run("search", json!({"filters":[north],"quick":true,"limit":23}))?;
        run(
            "search",
            json!({"filters":[south],"offset":4070,"limit":23}),
        )?;
        let choices = run(
            "lookup_values",
            json!({"column":"层级","sourceFilters":[south,level]}),
        )?;
        assert!(list(&choices["items"])
            .iter()
            .any(|x| x["label"] == "Ａ" && x["key"] == "a"));
        run(
            "lookup_values",
            json!({"column":"客户","searchValue":"客户08198","sourceFilters":[north]}),
        )?;
        run(
            "lookup_values",
            json!({"column":"层级","sourceFilters":[client]}),
        )?;
        run(
            "lookup_values",
            json!({"column":"客户","sourceFilters":[south]}),
        )?;
        let c = open(&db)?;
        c.execute_batch("DROP TABLE split_facets_v1; UPDATE file_versions SET fingerprint='split-columns-v1:111110', rules_revision=2;")?;
        drop(c);
        run(
            "lookup_values",
            json!({"column":"客户","searchValue":"户081","sourceFilters":[north]}),
        )?;
        run(
            "search",
            json!({"sourceFilters":[north,level],"offset":660}),
        )?;
        run("search", json!({"query":"分区:北区"}))?;
        run(
            "profile_values",
            json!({"column":"客户","group":g,"searchValue":"户081","filters":[north]}),
        )?;
        run("search", json!({"filters":[level,north],"offset":88}))?;
        load(true)?;
        assert_eq!(run("search", req)?["total"], 4099);
        assert_eq!(fs::read(&src)?, b"original");
        Ok(())
    }

    #[test]
    fn disjoint_snapshots_share_one_page_without_losing_masks_or_source_order() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("查询.db");
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_owned();
        let cache = coverage::Cache::default();
        let load = |name: &str, col: &str, n: usize| -> Fallible<()> {
            let src = tmp.path().join(name);
            fs::write(&src, b"original")?;
            index_split_source(
                &db,
                &id,
                &src,
                |send| {
                    send(
                        json!({"source":{"headers":["分区",col,"仅首表","仅次表","空白"],"total":n}}),
                    )?;
                    for start in (0..n).step_by(256) {
                        let chunk = (start..(start + 256).min(n))
                            .map(|i| {
                                let north = i % 3 != 0;
                                json!([
                                    if north { "北区" } else { "南区" },
                                    format!("{name}-{i:05}"),
                                    if !north || name == "甲.duckdb" {
                                        "有"
                                    } else {
                                        ""
                                    },
                                    if !north || name == "乙.duckdb" {
                                        "有"
                                    } else {
                                        ""
                                    },
                                    if north {
                                        ""
                                    } else {
                                        "样本不代表匹配行"
                                    }
                                ])
                            })
                            .collect::<Vec<_>>();
                        send(json!({"chunk":chunk}))?;
                    }
                    Ok(n)
                },
                |_, _| {},
            )?;
            Ok(())
        };
        load("甲.duckdb", "客户", 8193)?;
        load("乙.duckdb", "客户", 8193)?;
        let verify = |query: &str, offset: usize, by: &str, scope: Value| -> Fallible<Value> {
            let args =
                json!({"query":query,"offset":offset,"limit":7,"groupBy":by,"sheetScope":scope});
            let c = open(&db)?;
            let a = result::run_with(&c, &args, "search", None, Some(&cache))?.0;
            let b = result::run(&c, &args, "search")?.0;
            for k in ["items", "groups", "total", "hasMore", "sheetCounts"] {
                assert_eq!(a[k], b[k], "{k}, {args}");
            }
            Ok(a)
        };
        for by in ["sheet", "schema"] {
            for (query, offset) in [
                ("北区", 0),
                ("分区:北区", 5459),
                ("北区", 10918),
                ("分区:北区", 10925),
                ("分区:西区", 0),
            ] {
                let out = verify(query, offset, by, Value::Null)?;
                if offset == 5459 {
                    assert_eq!(out["total"], 10924);
                    assert_eq!(
                        out["groups"].as_array().unwrap().len(),
                        if by == "sheet" { 2 } else { 1 }
                    );
                }
            }
        }
        load("甲.duckdb", "合同", 8193)?;
        verify("北区", 5459, "schema", command(&db, "catalog", json!({}))?)?;
        verify("分区:北区", 5459, "sheet", Value::Null)?;
        // Unsupported small windows must fall back with no partial output.
        load("丙.duckdb", "合同", 42)?;
        verify("北区", 10921, "sheet", Value::Null)?;
        Ok(())
    }

    #[test]
    fn single_link_bitmap_matches_uncached_pages_and_invalidates_on_refresh() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("查询.db");
        init(&db)?;
        let id = command(&db, "get", json!({}))?["dbId"]
            .as_str()
            .unwrap()
            .to_string();
        let a = tmp.path().join("A.duckdb");
        let b = tmp.path().join("B.duckdb");
        fs::write(&a, b"a")?;
        fs::write(&b, b"b")?;
        import(&db, &id, &a, json!([["NA", "北区"]]))?;
        let fill = |change: bool| {
            index_split_source(
                &db,
                &id,
                &b,
                |send| {
                    send(
                        json!({"source":{"headers":["分区","备注","只在南区有","最后一条","空白","序号"],"total":2089}}),
                    )?;
                    for begin in (0..2089).step_by(128) {
                        let chunk = (begin..(begin + 128).min(2089))
                            .map(|i| {
                                let north = (i % 2 == 0) != change;
                                json!([
                                    if north { "北区" } else { "南区" },
                                    "北区",
                                    if north { "" } else { "有" },
                                    if i == 2088 { "末" } else { "" },
                                    " ",
                                    format!("{i:06}")
                                ])
                            })
                            .collect::<Vec<_>>();
                        send(json!({"chunk":chunk}))?;
                    }
                    Ok(2089)
                },
                |_, _| {},
            )
        };
        fill(false)?;
        let tabs = command(&db, "catalog", json!({}))?;
        let mut request = json!({"linkedCell":{"source":tabs[0],"column":"分区","value":"北区","matchMode":"exact"},
                              "sheetScope":[tabs[1]],"groupBy":"sheet","limit":19,"quick":true});
        let cache = coverage::Cache::default();
        let run = |args: &Value| -> Fallible<Value> {
            let c = open(&db)?;
            let got = result::run_with(&c, args, "search", None, Some(&cache))?.0;
            let expected = result::run(&c, args, "search")?.0;
            for field in ["items", "total", "hasMore", "groups", "sheetCounts"] {
                assert_eq!(got[field], expected[field], "{field}");
            }
            Ok(got)
        };
        assert!(run(&request)?["total"].is_null());
        assert!(cache.split_page.lock().unwrap().is_none());
        request["quick"] = false.into();
        let first = run(&request)?;
        assert_eq!(first["total"], 1045);
        assert_eq!(first["groups"][0]["empty"], json!(["只在南区有", "空白"]));
        assert!(cache.split_page.lock().unwrap().is_some());
        request["group"] = first["groups"][0]["key"].clone();
        for offset in [65, 516, 1026, 1045, 1100] {
            request["offset"] = offset.into();
            for quick in [true, false] {
                request["quick"] = quick.into();
                run(&request)?;
            }
        }
        // The same bitmap slot may be reused in standard mode. Bare terms
        // can also match the note, unlike a field-qualified search or link.
        for (term, count) in [
            ("北区", 2089),
            ("分区:北区", 1045),
            ("分区:南区", 1044),
            ("备注:北区", 2089),
            ("备注:南区", 0),
            ("分区:南区 | 序号:002088", 1045),
        ] {
            let mut standard = request.clone();
            standard["linkedCell"] = Value::Null;
            standard["query"] = term.into();
            standard["quick"] = false.into();
            standard["offset"] = 0.into();
            assert_eq!(run(&standard)?["total"], count, "{term}");
            for offset in [516, 1030, 2080] {
                standard["quick"] = true.into();
                standard["offset"] = offset.into();
                run(&standard)?;
            }
        }
        request["offset"] = 0.into();
        request["linkedCell"]["value"] = "南区".into();
        assert_eq!(run(&request)?["total"], 1044);
        request["linkedCell"]["value"] = "北区".into();
        run(&request)?;
        fill(true)?;
        request["sheetScope"] = json!([command(&db, "catalog", json!({}))?[1]]);
        request["group"] = Value::Null;
        let changed = run(&request)?;
        assert_eq!(changed["total"], 1044);
        assert_eq!(changed["items"][0]["values"][5], "000001");
        request["sheetScope"] = json!([]);
        assert_eq!(run(&request)?["total"], 0);
        Ok(())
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
