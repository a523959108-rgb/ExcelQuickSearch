//! Compare published blocks in the order selected by the user. Never use an
//! intermediate, retired, unavailable or stale file version for a comparison.
use super::*;
use std::sync::Mutex;

static COMPARISON: Mutex<()> = Mutex::new(());
const MAX_ROWS: usize = 500_000;
const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_VERSIONS: usize = 20;
const TOO_LARGE: &str = "版本对比最多读取 50 万行、128 MiB 单元格数据，请减少版本数或拆分表格";
const PUBLISHED: &str = "FROM files f JOIN workspaces w ON w.id=f.workspace_id
    JOIN file_versions v ON v.id=f.active_version_id AND v.file_id=f.id
    JOIN sheets s ON s.version_id=v.id
    WHERE w.enabled=1 AND w.state='online' AND f.state='ok' AND v.state='ready'";

fn catalog(c: &Connection, task: u64) -> Fallible<Value> {
    let mut query = c.prepare(&format!("SELECT f.id,w.id,f.file_name,f.file_path,s.sheet_name,
        s.block_key,s.headers_json,s.key_columns_json,(SELECT count(*) FROM rows WHERE sheet_id=s.id),
        v.mtime_ns/1000000 {PUBLISHED} ORDER BY v.mtime_ns,f.file_path,s.id"))?;
    let mut blocks = Vec::new();
    let mut created = HashMap::new();
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        check(task)?;
        let get = |i| row.get::<_, String>(i);
        let file_id = row.get::<_, i64>(0)?;
        let path = get(3)?;
        // Creation time is a property of the local copy, not the document
        // content. Some filesystems don't expose it, so never invent a date.
        let created_ms = *created.entry(file_id).or_insert_with(|| {
            fs::metadata(&path)
                .ok()?
                .created()
                .ok()?
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis() as i64)
        });
        blocks.push(json!({
            "fileId":file_id, "workspaceId":row.get::<_,i64>(1)?,
            "file":get(2)?, "path":path, "sheet":get(4)?, "block":get(5)?,
            "headers":serde_json::from_str::<Value>(&get(6)?)?,
            "keyColumns":serde_json::from_str::<Value>(&get(7)?)?,
            "rows":row.get::<_,usize>(8)?, "modifiedMs":row.get::<_,i64>(9)?, "createdMs":created_ms
        }));
    }
    Ok(Value::Array(blocks))
}

struct Source {
    id: i64,
    width: usize,
    // Index in the actual source row for each field in the union.
    columns: Vec<Option<usize>>,
    keys: Vec<Option<usize>>,
    // Only these cells can have changed since the preceding version.
    shared: Vec<(usize, usize, usize)>,
    schema_changed: bool,
}

fn sources(c: &Connection, a: &Value) -> Fallible<(Vec<Source>, Vec<String>)> {
    let requested = list(&a["sources"]);
    if !(2..=MAX_VERSIONS).contains(&requested.len()) {
        return Err("请选择 2 至 20 个版本进行对比".into());
    }
    let keys = strings(&a["keys"]);
    if (!a["keys"].is_null() && !a["keys"].is_array())
        || keys.len() != list(&a["keys"]).len()
        || keys.iter().any(|k| k.trim().is_empty())
        || keys.iter().collect::<HashSet<_>>().len() != keys.len()
    {
        return Err("请检查对比主字段，列名不能为空或重复".into());
    }
    let mut q = c.prepare(&format!(
        "SELECT s.id,s.headers_json {PUBLISHED}
        AND f.id=?1 AND s.sheet_name=?2 AND s.block_key=?3"
    ))?;
    let mut distinct = HashSet::new();
    let mut union = vec![];
    let mut known = HashSet::new();
    let mut blocks = vec![];
    for spec in requested {
        let (id, raw): (i64, String) = q
            .query_row(
                params![
                    number(&spec["fileId"])?,
                    text(&spec["sheet"]),
                    text(&spec["block"])
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or("所选版本或表块已不可用，请刷新后重新选择")?;
        if !distinct.insert(id) {
            return Err("不能重复选择同一个表块".into());
        }
        let headers: Vec<String> = serde_json::from_str(&raw)?;
        let mut positions = HashMap::new();
        for (pos, name) in headers.into_iter().enumerate() {
            if known.insert(name.clone()) {
                union.push(name.clone());
            }
            positions.insert(name, pos);
        }
        blocks.push((id, positions));
    }
    if keys.iter().any(|k| !known.contains(k)) {
        return Err("主字段已失效，请重新选择".into());
    }
    let mut sources: Vec<Source> = vec![];
    for (id, positions) in blocks {
        let columns: Vec<_> = union.iter().map(|k| positions.get(k).copied()).collect();
        let mut shared = vec![];
        let mut schema_changed = false;
        if let Some(prev) = sources.last() {
            for (col, (&old, &new)) in prev.columns.iter().zip(&columns).enumerate() {
                if let (Some(i), Some(j)) = (old, new) {
                    shared.push((col, i, j));
                } else if old != new {
                    schema_changed = true;
                }
            }
        }
        sources.push(Source {
            id,
            width: positions.len(),
            columns,
            keys: keys.iter().map(|k| positions.get(k).copied()).collect(),
            shared,
            schema_changed,
        });
    }
    Ok((sources, union))
}

struct Row {
    version: usize,
    number: u32,
    raw: Box<str>,
}

struct Group {
    ambiguous: bool,
    rows: Vec<Row>,
}

fn key_parts<'a>(source: &Source, values: &'a [String]) -> Vec<&'a str> {
    source
        .keys
        .iter()
        .map(|idx| idx.and_then(|i| values.get(i)).map_or("", |v| v.trim()))
        .collect()
}

fn groups(c: &Connection, sources: &[Source], task: u64) -> Fallible<Vec<Group>> {
    // Retain one compact JSON string per row, not a rectangular matrix of
    // all versions. Decode only the keys and then one group at a time.
    let mut groups: Vec<Group> = vec![];
    let mut positions = HashMap::new();
    let mut size = 0usize;
    let mut count = 0usize;
    let mut statement = c.prepare(
        "SELECT excel_row_num,values_json FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num",
    )?;
    for (version, source) in sources.iter().enumerate() {
        let mut input = statement.query([source.id])?;
        while let Some(record) = input.next()? {
            check(task)?;
            let number = record.get::<_, u32>(0)?;
            let raw = record.get_ref(1)?.as_str()?;
            count += 1;
            size += raw.len();
            if count > MAX_ROWS || size > MAX_BYTES {
                return Err(TOO_LARGE.into());
            }
            let identity = if source.keys.is_empty() {
                Some(number.to_string())
            } else {
                let values: Vec<String> = serde_json::from_str(raw)?;
                let parts = key_parts(source, &values);
                // Serialize an array, not a delimiter-joined string: keys may
                // themselves contain punctuation or the visual separator.
                if parts.contains(&"") {
                    None
                } else {
                    Some(serde_json::to_string(&parts)?)
                }
            };
            let missing = identity.is_none();
            let index = identity
                .map(|key| *positions.entry(key).or_insert(groups.len()))
                .unwrap_or(groups.len());
            let row = Row {
                version,
                number,
                raw: raw.into(),
            };
            if index == groups.len() {
                groups.push(Group {
                    ambiguous: missing,
                    rows: vec![row],
                });
            } else {
                let group = &mut groups[index];
                // A duplicate in any version invalidates this identity across
                // the entire timeline. Never pick an arbitrary representative.
                group.ambiguous |= group.rows.last().is_some_and(|r| r.version == version);
                group.rows.push(row);
            }
        }
    }
    Ok(groups)
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Delta {
    changed_cells: usize,
    added: usize,
    removed: usize,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    changed_cells: usize,
    changes: usize,
    added: usize,
    removed: usize,
    ambiguous: usize,
    by_version: Vec<Delta>,
}

struct Page<'a> {
    sources: &'a [Source],
    filter: String,
    changes_only: bool,
    offset: usize,
    limit: usize,
    stats: Stats,
    total: usize,
    rows: Vec<Value>,
}

impl Page<'_> {
    fn ingest(&mut self, group: &[Row], ambiguous: bool) -> Fallible<()> {
        let mut values: Vec<Option<Vec<String>>> = vec![None; self.sources.len()];
        let mut numbers = vec![None; self.sources.len()];
        for row in group {
            numbers[row.version] = Some(row.number);
            let data: Vec<String> = serde_json::from_str(&row.raw)?;
            if data.len() != self.sources[row.version].width {
                return Err("表格列数与索引中的表头不一致，请重新索引后再对比".into());
            }
            values[row.version] = Some(data);
        }
        let first = &group[0];
        let source = &self.sources[first.version];
        let key = if source.keys.is_empty() {
            format!("第 {} 行", first.number)
        } else {
            key_parts(source, values[first.version].as_deref().unwrap_or_default())
                .into_iter()
                .map(|s| if s.is_empty() { "(缺失)" } else { s })
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let mut counts = HashMap::<usize, usize>::new();
        let mut changed = false;
        let status = if ambiguous {
            self.stats.ambiguous += 1;
            "ambiguous"
        } else {
            for (i, pair) in values.windows(2).enumerate() {
                let delta = &mut self.stats.by_version[i + 1];
                match (&pair[0], &pair[1]) {
                    (None, None) => {}
                    (None, Some(_)) => {
                        delta.added += 1;
                        self.stats.added += 1;
                        changed = true;
                    }
                    (Some(_), None) => {
                        delta.removed += 1;
                        self.stats.removed += 1;
                        changed = true;
                    }
                    (Some(old), Some(new)) => {
                        let source = &self.sources[i + 1];
                        changed |= source.schema_changed;
                        for &(col, l, r) in &source.shared {
                            if old[l] != new[r] {
                                *counts.entry(col).or_default() += 1;
                                self.stats.changes += 1;
                                delta.changed_cells += 1;
                            }
                        }
                    }
                }
            }
            self.stats.changed_cells += counts.len();
            if values[0].is_none() && values[values.len() - 1].is_some() {
                "added"
            } else if values[0].is_some() && values[values.len() - 1].is_none() {
                "removed"
            } else if changed || !counts.is_empty() {
                "changed"
            } else {
                "same"
            }
        };
        if (self.changes_only && status == "same")
            || (!self.filter.is_empty()
                && !query::fold(&key).contains(&self.filter)
                && !values
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|s| query::fold(s).contains(&self.filter)))
        {
            return Ok(());
        }
        self.total += 1;
        if self.total <= self.offset || self.rows.len() >= self.limit {
            return Ok(());
        }
        if (self.rows.len() + 1) * self.sources.len() * source.columns.len() > 1_000_000 {
            return Err("当前页超过 100 万个版本单元格，请减少每页行数或对比版本数".into());
        }
        let cells = (0..source.columns.len())
            .map(|col| {
                let series: Vec<_> = self
                    .sources
                    .iter()
                    .zip(&values)
                    .map(|(s, row)| s.columns[col].and_then(|k| row.as_ref()?.get(k)))
                    .collect();
                json!({"count":counts.get(&col).copied().unwrap_or_default(),"values":series})
            })
            .collect::<Vec<_>>();
        let mut record = json!({"key":key,"status":status,"rowNumbers":numbers});
        record["cells"] = Value::Array(cells);
        self.rows.push(record);
        Ok(())
    }
}

pub(super) fn dispatch(c: &Connection, op: &str, a: &Value) -> Fallible<Value> {
    let task = ticket();
    if op == "version_catalog" {
        revision(c, a)?;
        return catalog(c, task);
    }
    // A page needs the entire comparison to compute row matches and totals.
    // Serialize these loads before the first read in this deferred transaction,
    // so queued requests neither multiply the memory budget nor pin old snapshots.
    let _guard = COMPARISON.lock().unwrap_or_else(|e| e.into_inner());
    check(task)?;
    let (_, revision) = revision(c, a)?;
    let (sources, headers) = sources(c, a)?;
    let mut page = Page {
        sources: &sources,
        filter: query::fold(text(&a["filter"]).trim()),
        changes_only: yes(&a["changesOnly"]),
        offset: a["offset"].as_u64().unwrap_or(0) as usize,
        limit: a["limit"].as_u64().unwrap_or(100).clamp(1, 1000) as usize,
        stats: Stats {
            by_version: sources.iter().map(|_| Delta::default()).collect(),
            ..Stats::default()
        },
        rows: vec![],
        total: 0,
    };
    for group in groups(c, &sources, task)? {
        check(task)?;
        if group.ambiguous {
            for row in group.rows {
                check(task)?;
                page.ingest(&[row], true)?;
            }
        } else {
            page.ingest(&group.rows, false)?;
        }
    }
    let mut reply =
        json!({"revision":revision,"headers":headers,"total":page.total,"stats":page.stats});
    reply["rows"] = Value::Array(page.rows);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(data: &[&str]) -> Res<(tempfile::TempDir, PathBuf, Value)> {
        let dir = tempfile::tempdir().map_err(err)?;
        let root = dir.path().join("source");
        fs::create_dir(&root).map_err(err)?;
        for (i, raw) in data.iter().enumerate() {
            fs::write(root.join(format!("{i}.csv")), raw).map_err(err)?;
        }
        let db = dir.path().join("local.db");
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let mut catalog = command(&db, "version_catalog", json!({}))?;
        let blocks = catalog.as_array_mut().unwrap();
        blocks.sort_by(|a, b| text(&a["file"]).cmp(text(&b["file"])));
        assert_eq!(blocks.len(), data.len());
        for block in blocks {
            let created = fs::metadata(text(&block["path"]))
                .map_err(err)?
                .created()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis());
            assert_eq!(block.get("createdMs"), Some(&json!(created)));
            assert!(block["modifiedMs"].is_number());
        }
        Ok((dir, db, catalog))
    }

    #[test]
    fn exclude_stale_snapshots_from_catalog_and_comparison_until_reindexed() -> Res<()> {
        let (dir, db, blocks) = fixture(&["编号,金额\nA,10\n", "编号,金额\nA,15\n"])?;
        let args = json!({"sources":blocks,"keys":["编号"]});
        let catalog = || command(&db, "version_catalog", json!({}));
        let compare = || command(&db, "versions", args.clone());
        let root = dir.path().join("source");
        let away = dir.path().join("offline");
        fs::rename(&root, &away).map_err(err)?;
        sync(&db, None, |_, _, _| {})?;
        assert!(list(&catalog()?).is_empty());
        assert!(compare().is_err());
        fs::rename(&away, &root).map_err(err)?;
        sync(&db, None, |_, _, _| {})?;
        assert_eq!(compare()?["stats"]["changes"], 1);

        // Indexing and read errors preserve the older active_version_id for
        // ordinary search, but that snapshot must not represent this file here.
        let id = blocks[0]["fileId"].as_i64().unwrap();
        let mut c = open(&db).map_err(err)?;
        c.execute("UPDATE files SET state='pending' WHERE id=?1", [id])
            .map_err(err)?;
        assert_eq!(catalog()?, json!([blocks[1]]));
        assert!(compare().is_err());
        fail(&mut c, id, "文件读取失败").map_err(err)?;
        assert_eq!(catalog()?, json!([blocks[1]]));
        assert!(compare().is_err());
        fs::write(root.join("0.csv"), "编号,金额\nA,150\n").map_err(err)?;
        sync(&db, None, |_, _, _| {})?;
        assert_eq!(list(&catalog()?).len(), 2);
        assert_eq!(
            compare()?["rows"][0]["cells"][1]["values"],
            json!(["150", "15"])
        );
        Ok(())
    }

    #[test]
    fn compare_adjacent_versions_only_and_track_gaps() -> Res<()> {
        let (_dir, db, blocks) = fixture(&[
            "编号,金额,备注\nA,10,a\nB,20,b\nC,30,c\nD,40,d\n",
            "金额,编号,备注\n20,B,b\n15,A,a\n55,E,e\n",
            "编号,金额,备注\nA,10,a\nB,20,b\nC,99,c\nE,55,e\n",
        ])?;
        let mut args = json!({"sources":blocks,"keys":["编号"]});
        let page = command(&db, "versions", args.clone())?;
        assert_eq!(page["total"], 5);
        assert_eq!(
            page["stats"],
            json!({
                "changedCells":1,"changes":2,"added":2,"removed":2,"ambiguous":0,
                "byVersion":[{"changedCells":0,"added":0,"removed":0},
                    {"changedCells":1,"added":1,"removed":2},{"changedCells":1,"added":1,"removed":0}]
            })
        );
        let rows = list(&page["rows"]);
        assert_eq!(rows[0]["rowNumbers"], json!([2, 3, 2]));
        assert_eq!(
            rows[0]["cells"][1],
            json!({"count":2,"values":["10","15","10"]})
        );
        assert_eq!(rows[1]["status"], "same");
        assert_eq!(rows[2]["status"], "changed");
        assert_eq!(
            rows[2]["cells"][1],
            json!({"count":0,"values":["30",null,"99"]})
        );
        assert_eq!(rows[3]["status"], "removed");
        assert_eq!(rows[4]["status"], "added");
        args["filter"] = "１５".into();
        let filtered = command(&db, "versions", args)?;
        assert_eq!(filtered["total"], 1);
        assert_eq!(filtered["stats"], page["stats"]);
        assert_eq!(filtered["rows"], json!([rows[0]]));
        Ok(())
    }

    #[test]
    fn composite_keys_do_not_collide_and_blank_components_never_pair() -> Res<()> {
        let (_dir, db, blocks) = fixture(&[
            "区域,编号,金额\nA · B,C,10\nA,B · C,20\nD,,30\n",
            "区域,编号,金额\nA,B · C,20\nA · B,C,11\nD,,40\n",
        ])?;
        let args = json!({"sources":blocks,"keys":["区域","编号"]});
        let page = command(&db, "versions", args)?;
        assert_eq!(page["total"], 4);
        assert_eq!(page["stats"]["ambiguous"], 2);
        assert_eq!(page["stats"]["changes"], 1);
        assert_eq!(page["stats"]["added"], 0);
        assert_eq!(page["stats"]["removed"], 0);
        let rows = list(&page["rows"]);
        assert_eq!(rows[0]["rowNumbers"], json!([2, 3]));
        assert_eq!(rows[1]["rowNumbers"], json!([3, 2]));
        assert_eq!(rows[2]["rowNumbers"], json!([4, null]));
        assert_eq!(rows[3]["rowNumbers"], json!([null, 4]));
        assert!(rows[2..].iter().all(|r| r["status"] == "ambiguous"));
        Ok(())
    }

    #[test]
    fn reject_invalid_selections_and_respect_the_users_version_order() -> Res<()> {
        let (_dir, db, blocks) = fixture(&[
            "合同编号,金额\nHT-001,12\nHT-002,34\n",
            "合同编号,金额\nHT-001,56\nHT-002,78\n",
        ])?;
        let mut args = json!({"sources":[blocks[1],blocks[0]],"keys":["合同编号"]});
        let page = command(&db, "versions", args.clone())?;
        assert_eq!(page["rows"][0]["cells"][1]["values"], json!(["56", "12"]));
        for bad in [
            json!(["  "]),
            json!(["不存在"]),
            json!(["金额", "金额"]),
            json!(["金额", null]),
        ] {
            args["keys"] = bad;
            assert!(command(&db, "versions", args.clone()).is_err());
        }
        args["keys"] = json!([]);
        for bad in [
            json!([blocks[0]]),
            json!([blocks[0], blocks[0]]),
            json!([blocks[0],{"fileId":-1}]),
        ] {
            args["sources"] = bad;
            assert!(command(&db, "versions", args.clone()).is_err());
        }
        Ok(())
    }
}
