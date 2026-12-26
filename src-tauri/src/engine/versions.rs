//! Compare published blocks in the order selected by the user. Never use an
//! intermediate, retired, unavailable or stale file version for a comparison.
use super::*;
use changes::{CellChanges, FieldChanges, Selection};
use std::sync::Mutex;
mod changes;
mod private;
mod report;
pub use private::{clear_private, unlock_private};
pub(crate) use report::export;

static COMPARISON: Mutex<()> = Mutex::new(());
const MAX_ROWS: usize = 500_000;
const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_VERSIONS: usize = 20;
const TOO_LARGE: &str = "版本对比最多读取 50 万行、128 MiB 单元格数据，请减少版本数或拆分表格";
const PUBLISHED: &str = "FROM files f JOIN workspaces w ON w.id=f.workspace_id
    JOIN file_versions v ON v.id=f.active_version_id AND v.file_id=f.id
    JOIN sheets s ON s.version_id=v.id
    WHERE w.enabled=1 AND w.state='online' AND f.state='ok' AND v.state='ready'
    AND w.path_key NOT GLOB 'eqs:split:*'";

fn block_range(left: u32, top: u32, right: u32, bottom: u32) -> String {
    format!(
        "{}{top}:{}{bottom}",
        parser::letters(left),
        parser::letters(right)
    )
}
fn catalog(c: &Connection, task: u64, a: &Value) -> Fallible<Value> {
    let mut query = c.prepare(&format!("SELECT f.id,w.id,f.file_name,f.file_path,s.sheet_name,
        s.block_key,s.headers_json,s.key_columns_json,(SELECT count(*) FROM rows WHERE sheet_id=s.id),
        v.mtime_ns/1000000,s.first_column_num,s.header_row_num,s.last_column_num,s.last_row_num,
        coalesce(json_extract(s.meta_json,'$.hiddenSheet'),0) {PUBLISHED}
        AND (?1 OR NOT coalesce(json_extract(s.meta_json,'$.hiddenSheet'),0)) ORDER BY v.mtime_ns,f.file_path,s.id"))?;
    let mut blocks = Vec::new();
    let mut created = HashMap::new();
    let mut rows = query.query([yes(&a["includeHidden"])])?;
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
            "range":block_range(row.get(10)?,row.get(11)?,row.get(12)?,row.get(13)?),
            "hidden":row.get::<_,bool>(14)?,
            "headers":serde_json::from_str::<Value>(&get(6)?)?,
            "keyColumns":serde_json::from_str::<Value>(&get(7)?)?,
            "rows":row.get::<_,usize>(8)?, "modifiedMs":row.get::<_,i64>(9)?, "createdMs":created_ms
        }));
    }
    private::begin(c, a, &mut blocks)?;
    Ok(Value::Array(blocks))
}

enum Origin {
    Published(i64),
    Unlocked(private::Rows),
}
struct PublishedFile {
    path: String,
    signature: (i64, i64),
}

struct Source {
    file: Option<PublishedFile>,
    origin: Origin,
    width: usize,
    // Index in the actual source row for each field in the union.
    columns: Vec<Option<usize>>,
    keys: Vec<Option<usize>>,
    // Only these cells can have changed since the preceding version.
    shared: Vec<(usize, usize, usize)>,
}

fn verify(file: &PublishedFile) -> Fallible<()> {
    if signature(Path::new(&file.path)).ok() != Some(file.signature) {
        return Err(format!("来源有变化，先同步再对比。请检查 {}", file.path).into());
    }
    Ok(())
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
        "SELECT s.id,s.headers_json,f.file_path,v.mtime_ns,v.size_bytes {PUBLISHED}
        AND f.id=?1 AND s.sheet_name=?2 AND s.block_key=?3
        AND (?4 OR NOT coalesce(json_extract(s.meta_json,'$.hiddenSheet'),0))"
    ))?;
    let mut distinct = HashSet::new();
    let mut union = vec![];
    let mut known = HashSet::new();
    let mut blocks = vec![];
    for spec in requested {
        let file_id = number(&spec["fileId"])?;
        if !distinct.insert(file_id) {
            return Err("同一工作簿只能作为一个版本，请选择不同的文件".into());
        }
        let (origin, headers, file) = if yes(&spec["memoryOnly"]) {
            let (rows, headers) = private::source(c, a, spec)?;
            (Origin::Unlocked(rows), headers, None)
        } else {
            let (id, raw, file): (i64, String, PublishedFile) = q
                .query_row(
                    params![
                        file_id,
                        text(&spec["sheet"]),
                        text(&spec["block"]),
                        yes(&a["includeHidden"])
                    ],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            PublishedFile {
                                path: r.get(2)?,
                                signature: (r.get(3)?, r.get(4)?),
                            },
                        ))
                    },
                )
                .optional()?
                .ok_or("所选版本或表块已不可用，请刷新后重新选择")?;
            verify(&file)?;
            (
                Origin::Published(id),
                serde_json::from_str(&raw)?,
                Some(file),
            )
        };
        // Align differently named fields to the chosen canonical key names.
        // A mapping must be one-to-one; never overwrite an unrelated column.
        let actual = if spec["mappedKeys"].is_null() {
            keys.clone()
        } else {
            serde_json::from_value::<Vec<String>>(spec["mappedKeys"].clone())?
        };
        if actual.len() != keys.len()
            || actual.iter().collect::<HashSet<_>>().len() != keys.len()
            || actual.iter().any(|name| !headers.contains(name))
        {
            return Err("请为每个版本指定存在且不重复的对应列".into());
        }
        let mut positions = HashMap::new();
        for (pos, name) in headers.into_iter().enumerate() {
            let name = actual
                .iter()
                .position(|k| k == &name)
                .map_or(name, |i| keys[i].clone());
            if known.insert(name.clone()) {
                union.push(name.clone());
            }
            if positions.insert(name, pos).is_some() {
                return Err("对应列与现有同名列冲突，请重新选择".into());
            }
        }
        blocks.push((origin, positions, file));
    }
    if keys.iter().any(|k| !known.contains(k)) {
        return Err("主字段已失效，请重新选择".into());
    }
    let mut sources: Vec<Source> = vec![];
    let key_names: HashSet<_> = keys.iter().collect();
    for (origin, positions, file) in blocks {
        let columns: Vec<_> = union.iter().map(|k| positions.get(k).copied()).collect();
        let mut shared = vec![];

        if let Some(prev) = sources.last() {
            for (col, (&old, &new)) in prev.columns.iter().zip(&columns).enumerate() {
                // A matched record already has equal trimmed key components.
                // Keep the source strings for inspection, but don't turn key
                // padding into a value change or a timeline event.
                if key_names.contains(&union[col]) {
                    continue;
                }
                if let (Some(i), Some(j)) = (old, new) {
                    shared.push((col, i, j));
                }
            }
        }
        sources.push(Source {
            origin,
            width: positions.len(),
            columns,
            keys: keys.iter().map(|k| positions.get(k).copied()).collect(),
            shared,
            file,
        });
    }
    Ok((sources, union))
}

// Pack ordinary rows into bounded chunks. Avoid up to 500,000 individual
// heap strings, and refer to unlocked cells in place instead of copying them.
#[derive(Default)]
struct TextPool(Vec<String>);
impl TextPool {
    fn put(&mut self, text: &str) -> (u32, u32, u32) {
        if self
            .0
            .last()
            .is_none_or(|s| s.capacity() - s.len() < text.len())
        {
            self.0
                .push(String::with_capacity(text.len().max(256 * 1024)));
        }
        let index = self.0.len() - 1;
        let s = &mut self.0[index];
        let start = s.len();
        s.push_str(text);
        (index as u32, start as u32, s.len() as u32)
    }
}
struct Row {
    version: usize,
    number: u32,
    location: (u32, u32, u32),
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

fn groups(
    c: &Connection,
    sources: &[Source],
    task: u64,
    pool: &mut TextPool,
) -> Fallible<Vec<Group>> {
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
        let mut add = |number: u32, raw: &str, private_index: Option<u32>| -> Fallible<()> {
            check(task)?;
            count += 1;
            size += raw.len();
            if count > MAX_ROWS || size > MAX_BYTES {
                return Err(TOO_LARGE.into());
            }
            let identity = if source.keys.is_empty() {
                Some(number.to_string().into_boxed_str())
            } else {
                let values: Vec<String> = serde_json::from_str(raw)?;
                let parts = key_parts(source, &values);
                // Serialize an array, not a delimiter-joined string: keys may
                // themselves contain punctuation or the visual separator.
                if parts.contains(&"") {
                    None
                } else {
                    Some(serde_json::to_string(&parts)?.into_boxed_str())
                }
            };
            let missing = identity.is_none();
            let index = identity
                .map(|key| *positions.entry(key).or_insert(groups.len()))
                .unwrap_or(groups.len());
            let row = Row {
                version,
                number,
                location: private_index.map_or_else(|| pool.put(raw), |i| (i, 0, 0)),
            };
            if index == groups.len() {
                let mut rows = Vec::with_capacity(2);
                rows.push(row);
                groups.push(Group {
                    ambiguous: missing,
                    rows,
                });
            } else {
                let group = &mut groups[index];
                // A duplicate in any version invalidates this identity across
                // the entire timeline. Never pick an arbitrary representative.
                group.ambiguous |= group.rows.last().is_some_and(|r| r.version == version);
                group.rows.push(row);
            }
            Ok(())
        };
        match &source.origin {
            Origin::Published(id) => {
                let mut input = statement.query([id])?;
                while let Some(record) = input.next()? {
                    add(record.get(0)?, record.get_ref(1)?.as_str()?, None)?;
                }
            }
            Origin::Unlocked(rows) => {
                for (i, (number, raw)) in rows.iter().enumerate() {
                    add(*number, raw, Some(i as u32))?;
                }
            }
        }
    }
    Ok(groups)
}

#[derive(Default, Serialize)]
struct Coverage {
    total: usize,
    duplicate: usize,
    missing: usize,
    pending: usize,
}
fn coverage(groups: &[Group], n: usize) -> Vec<Coverage> {
    let mut counts: Vec<_> = (0..n).map(|_| Coverage::default()).collect();
    for group in groups {
        for run in group.rows.chunk_by(|a, b| a.version == b.version) {
            let stat = &mut counts[run[0].version];
            stat.total += run.len();
            if group.ambiguous {
                stat.pending += run.len();
                if group.rows.len() == 1 {
                    stat.missing += 1;
                } else if run.len() > 1 {
                    stat.duplicate += run.len();
                }
            }
        }
    }
    counts
}

#[derive(Serialize)]
struct Structure<'a> {
    version: usize,
    field: &'a str,
    added: bool,
}
fn structure<'a>(sources: &[Source], headers: &'a [String]) -> Vec<Structure<'a>> {
    let mut out = Vec::new();
    for (index, pair) in sources.windows(2).enumerate() {
        for (column, (old, new)) in pair[0].columns.iter().zip(&pair[1].columns).enumerate() {
            if old.is_some() != new.is_some() {
                out.push(Structure {
                    version: index + 1,
                    field: &headers[column],
                    added: new.is_some(),
                });
            }
        }
    }
    out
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
    report: Option<&'a mut report::Report>,
    headers: &'a [String],
    sources: &'a [Source],
    selection: Selection,
    field_changes: Vec<FieldChanges>,
    matched_details: usize,
    offset: usize,
    limit: usize,
    stats: Stats,
    total: usize,
    rows: Vec<Value>,
}

impl Page<'_> {
    fn ingest(&mut self, group: &[Row], ambiguous: bool, pool: &TextPool) -> Fallible<()> {
        let mut values: Vec<Option<Vec<String>>> = vec![None; self.sources.len()];
        let mut numbers = vec![None; self.sources.len()];
        for row in group {
            numbers[row.version] = Some(row.number);
            let (index, start, end) = row.location;
            let raw: &str = match &self.sources[row.version].origin {
                Origin::Published(_) => &pool.0[index as usize][start as usize..end as usize],
                Origin::Unlocked(rows) => &rows[index as usize].1,
            };
            let data: Vec<String> = serde_json::from_str(raw)?;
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
        let mut counts = HashMap::<usize, CellChanges>::new();
        let matches = self.selection.matches_text(&key, &values);
        // A report doesn't return global statistics. Skip nonmatching rows
        // before allocating any state for their transitions.
        if self.report.is_some() && !matches {
            return Ok(());
        }
        let rows_selected = matches && self.selection.includes_rows();
        let mut details = 0;
        let mut changed = false;
        let status = if ambiguous {
            if matches && self.selection.includes_pending() {
                details += 1;
                if let Some(book) = self.report.as_mut() {
                    let row = values[first.version].as_ref().unwrap();
                    let missing = key_parts(source, row).contains(&"");
                    book.pending(&key, first, row, missing)?;
                }
            }
            self.stats.ambiguous += 1;
            "ambiguous"
        } else {
            for (i, pair) in values.windows(2).enumerate() {
                let delta = &mut self.stats.by_version[i + 1];
                match (&pair[0], &pair[1]) {
                    (None, None) => {}
                    (None, Some(row)) => {
                        if rows_selected {
                            details += 1;
                            if let Some(book) = self.report.as_mut() {
                                book.row(&key, i, true, numbers[i + 1].unwrap(), row)?;
                            }
                        }
                        delta.added += 1;
                        self.stats.added += 1;
                        changed = true;
                    }
                    (Some(row), None) => {
                        if rows_selected {
                            details += 1;
                            if let Some(book) = self.report.as_mut() {
                                book.row(&key, i, false, numbers[i].unwrap(), row)?;
                            }
                        }
                        delta.removed += 1;
                        self.stats.removed += 1;
                        changed = true;
                    }
                    (Some(old), Some(new)) => {
                        let source = &self.sources[i + 1];

                        for &(col, l, r) in &source.shared {
                            if old[l] != new[r] {
                                if self.report.is_some() && !self.selection.includes_column(col) {
                                    continue;
                                }
                                let summary = self.field_changes.get_mut(col);
                                let cell = counts.entry(col).or_insert_with(|| {
                                    self.selection.cell(col, self.sources, &values, summary)
                                });
                                cell.count += 1;
                                if let Some(field) = self.field_changes.get_mut(col) {
                                    field.changes += 1;
                                }
                                if matches && cell.selected {
                                    details += 1;
                                    if let Some(book) = self.report.as_mut() {
                                        book.change(
                                            &key,
                                            i,
                                            &self.headers[col],
                                            &old[l],
                                            &new[r],
                                            numbers[i].unwrap(),
                                            numbers[i + 1].unwrap(),
                                        )?;
                                    }
                                }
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
        if self.report.is_some()
            || !matches
            || (details == 0 && !self.selection.includes_unchanged())
        {
            return Ok(());
        }
        self.matched_details += details;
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
                let change = counts.get(&col);
                let mut cell = json!({"count":change.map_or(0,|c| c.count),"values":series});
                if change.is_some_and(|c| !c.selected) {
                    cell["excluded"] = true.into();
                }
                cell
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
        return catalog(c, task, a);
    }
    compare(c, a, task, None)
}
fn compare(
    c: &Connection,
    a: &Value,
    task: u64,
    mut report: Option<&mut report::Report>,
) -> Fallible<Value> {
    // A page needs the entire comparison to compute row matches and totals.
    // Serialize these loads before the first read in this deferred transaction,
    // so queued requests neither multiply the memory budget nor pin old snapshots.
    let _guard = COMPARISON.lock().unwrap_or_else(|e| e.into_inner());
    check(task)?;
    let (_, revision) = revision(c, a)?;
    let (sources, headers) = sources(c, a)?;
    let filtered_export = report.is_some() && a["exportScope"] == "filtered";
    let selection =
        if (report.is_some() && !filtered_export) || (report.is_none() && yes(&a["previewKeys"])) {
            // Preserve legacy exports, even if a client passes its entire page
            // request (including a search, row filters or page offset).
            Selection::default()
        } else {
            Selection::parse(a, &headers)?
        };
    let changes = structure(&sources, &headers);
    if filtered_export && selection.includes_unchanged() && text(&a["filter"]).trim().is_empty() {
        return Err("请先设置记录或字段筛选，再导出筛选差异".into());
    }
    let mut pool = TextPool::default();
    let groups = groups(c, &sources, task, &mut pool)?;
    let coverage = coverage(&groups, sources.len());
    let ensure_current = || -> Fallible<()> {
        if sources
            .iter()
            .any(|s| matches!(s.origin, Origin::Unlocked(_)))
        {
            private::ensure_active(c, a)?;
        }
        for file in sources.iter().filter_map(|s| s.file.as_ref()) {
            verify(file)?;
        }
        Ok(())
    };
    if let Some(book) = report.as_mut() {
        let scope = filtered_export.then(|| selection.describe(&headers, a));
        book.setup(a, &sources, &headers, &changes, scope.as_deref())?;
    } else if yes(&a["previewKeys"]) {
        ensure_current()?;
        return Ok(json!({"revision":revision,"coverage":coverage}));
    }
    let mut page = Page {
        headers: &headers,
        sources: &sources,
        selection,
        field_changes: if report.is_some() {
            vec![]
        } else {
            (0..headers.len())
                .map(|column| FieldChanges {
                    column,
                    ..Default::default()
                })
                .collect()
        },
        report,
        matched_details: 0,
        offset: a["offset"].as_u64().unwrap_or(0) as usize,
        limit: a["limit"].as_u64().unwrap_or(100).clamp(1, 1000) as usize,
        stats: Stats {
            by_version: sources.iter().map(|_| Delta::default()).collect(),
            ..Stats::default()
        },
        rows: vec![],
        total: 0,
    };
    for group in groups {
        check(task)?;
        if group.ambiguous {
            for row in group.rows {
                check(task)?;
                page.ingest(&[row], true, &pool)?;
            }
        } else {
            page.ingest(&group.rows, false, &pool)?;
        }
    }
    ensure_current()?;
    if page.report.is_some() {
        return Ok(Value::Null);
    }
    page.field_changes.retain(|f| f.changed_cells > 0);
    let mut reply = json!({"revision":revision,"headers":headers,"total":page.total,"stats":page.stats,"coverage":coverage,"structure":changes,
        "fieldChanges":page.field_changes,"matchedDetails":page.matched_details});
    reply["rows"] = Value::Array(page.rows);
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    pub(super) fn fixture(data: &[&str]) -> Res<(tempfile::TempDir, PathBuf, Value)> {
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
    #[test]
    fn hidden_is_opt_in_and_same_file_cannot_be_two_versions() -> Res<()> {
        let (dir, db, _) = fixture(&["编号,金额\nA,10\n"])?;
        let root = dir.path().join("source");
        let mut wb = rust_xlsxwriter::Workbook::new();
        for name in ["明细", "备份", "隐藏"] {
            let ws = wb.add_worksheet();
            ws.set_name(name).unwrap().set_hidden(name == "隐藏");
            ws.write_string(1, 1, "编号")
                .unwrap()
                .write_string(1, 2, "金额")
                .unwrap();
            ws.write_string(2, 1, "A")
                .unwrap()
                .write_string(2, 2, "15")
                .unwrap();
        }
        wb.save(root.join("台账.xlsx")).map_err(err)?;
        sync(&db, None, |_, _, _| {})?;
        let file_key: String = open(&db)
            .map_err(err)?
            .query_row(
                "SELECT path_key FROM files WHERE file_name='台账.xlsx'",
                [],
                |r| r.get(0),
            )
            .map_err(err)?;
        save_rules(&db, &file_key, &json!({"includeHidden":true,"blocks":[]}))?;
        let catalog = command(&db, "version_catalog", json!({}))?;
        assert_eq!(list(&catalog).len(), 3);
        assert!(!list(&catalog).iter().any(|s| s["hidden"] == true));
        let full = command(&db, "version_catalog", json!({"includeHidden":true}))?;
        let books: Vec<_> = list(&full)
            .iter()
            .filter(|s| s["file"] == "台账.xlsx")
            .collect();
        assert_eq!(books.len(), 3);
        assert_eq!(books[0]["range"], "B2:C3");
        assert!(command(&db, "versions", json!({"sources":[books[0],books[1]]})).is_err());
        let hidden = books.iter().find(|s| s["hidden"] == true).unwrap();
        let ordinary = list(&catalog)
            .iter()
            .find(|s| s["file"] == "0.csv")
            .unwrap();
        let mut args = json!({"sources":[ordinary,hidden],"keys":["编号"]});
        assert!(command(&db, "versions", args.clone()).is_err());
        args["includeHidden"] = true.into();
        assert_eq!(command(&db, "versions", args)?["stats"]["changes"], 1);
        Ok(())
    }

    #[test]
    fn protected_workbook_is_scoped_to_the_dialog_and_never_indexed() -> Res<()> {
        let (dir, db, ordinary) = fixture(&["编号,金额\nA,10\n"])?;
        let file = dir.path().join("source").join("加密.xlsx");
        fs::write(&file, [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]).map_err(err)?;
        sync(&db, None, |_, _, _| {})?;
        let mut args = json!({"session":"dialog-one"});
        let catalog = command(&db, "version_catalog", args.clone())?;
        let locked = list(&catalog).iter().find(|s| s["locked"] == true).unwrap();
        args["id"] = locked["fileId"].clone();
        assert!(unlock_private(&db, &args, |_| Err("已取消".into())).is_err());
        let read = |path: &str| {
            assert_eq!(
                Path::new(path).canonicalize().unwrap(),
                file.canonicalize().unwrap()
            );
            let cells = [
                (1, 1, "编号"),
                (1, 2, "金额"),
                (2, 1, "A"),
                (2, 2, "更改后"),
            ];
            Ok(Vec::from(
                cells.map(|(r, c, t)| ("明细".to_owned(), r, c, t.to_owned())),
            ))
        };
        let ephemeral = unlock_private(&db, &args, read)?;
        assert_eq!(ephemeral[0]["memoryOnly"], true);
        assert_eq!(ephemeral[0]["range"], "A1:B2");
        assert!(!ephemeral.to_string().contains("更改后"));
        let compare =
            json!({"session":"dialog-one","sources":[ordinary[0],ephemeral[0]],"keys":["编号"]});
        let result = command(&db, "versions", compare.clone())?;
        assert_eq!(
            result["rows"][0]["cells"][1]["values"],
            json!(["10", "更改后"])
        );
        assert_eq!(list(&command(&db, "version_catalog", json!({}))?).len(), 1);
        assert!(search(&db, "更改后", 0, 10)?.items.is_empty());
        let mut wrong = compare.clone();
        wrong["session"] = "another-dialog".into();
        assert!(command(&db, "versions", wrong).is_err());
        clear_private(Some("another-dialog"));
        assert!(command(&db, "versions", compare.clone()).is_ok());
        clear_private(Some("dialog-one"));
        assert!(command(&db, "versions", compare.clone()).is_err());
        command(&db, "version_catalog", args.clone())?;
        assert!(unlock_private(&db, &args, |p| {
            clear_private(None);
            read(p)
        })
        .is_err());
        command(&db, "version_catalog", args.clone())?;
        unlock_private(&db, &args, read)?;
        fs::write(&file, b"changed").map_err(err)?;
        assert!(command(&db, "versions", compare).is_err());
        clear_private(None);
        Ok(())
    }
    #[test]
    fn unsynced_edits_block_comparing_and_export_even_with_a_valid_index_revision() -> Res<()> {
        let (dir, db, sources) = fixture(&[
            "合同编号,客户,金额\nHT-1,甲,100\nHT-2,乙,200\n",
            "合同编号,客户,金额\nHT-1,甲,100\nHT-2,乙,200\n",
        ])?;
        let status = command(&db, "get", json!({}))?;
        let args = json!({"dbId":status["dbId"],"revision":status["revision"],"sources":sources,"keys":["合同编号"]});
        let run = || command(&db, "versions", args.clone());
        assert_eq!(run()?["stats"]["changes"], 0);
        fs::write(
            dir.path().join("source/1.csv"),
            "合同编号,客户,金额\nHT-2,乙,200\nHT-1,甲,99999\n",
        )
        .map_err(err)?;
        assert!(run().unwrap_err().contains("来源有变化"));
        let output = dir.path().join("stale.xlsx");
        assert!(crate::output::export_book(
            &db,
            &output,
            json!({"format":"xlsx","versionDiff":args})
        )
        .is_err());
        assert!(!output.exists());
        sync(&db, None, |_, _, _| {})?;
        let page = command(
            &db,
            "versions",
            json!({"sources":sources,"keys":["合同编号"]}),
        )?;
        assert_eq!(page["stats"]["changes"], 1);
        assert_eq!(page["rows"][0]["rowNumbers"], json!([2, 3]));
        Ok(())
    }

    #[test]
    fn key_mapping_survives_row_and_column_reordering_and_separates_structural_changes() -> Res<()>
    {
        let (_dir, db, mut sources) = fixture(&[
            "CRM 机会点编码,客户,金额\nA,甲,100\nB,乙,200\n",
            "金额,机会点编码,客户,经办组\n200,B,乙,北\n100,A,甲,南\n",
        ])?;
        let run = |blocks: &Value| {
            command(
                &db,
                "versions",
                json!({"sources":blocks,"keys":["CRM 机会点编码"]}),
            )
        };
        assert!(run(&sources).is_err());
        sources[1]["mappedKeys"] = json!(["机会点编码"]);
        let page = run(&sources)?;
        assert_eq!(page["stats"]["changes"], 0);
        assert_eq!(page["stats"]["ambiguous"], 0);
        assert_eq!(
            page["structure"],
            json!([{"field":"经办组","version":1,"added":true}])
        );
        assert!(list(&page["rows"]).iter().all(|r| r["status"] == "same"));
        assert_eq!(page["rows"][0]["rowNumbers"], json!([2, 3]));
        sources[0]["mappedKeys"] = json!(["客户"]);
        assert!(run(&sources).is_err());
        Ok(())
    }

    #[test]
    fn preview_and_export_include_unpaired_rows_and_every_transition_across_pages() -> Res<()> {
        use calamine::Reader;
        let (dir, db, sources) = fixture(&[
            "合同编号,期次,金额\nA,1,100\nB,1,200\nC,1,300\nC,2,400\n",
            "合同编号,期次,金额,备注\nA,1,120,一\nD,1,500,二\nC,1,300,三\nC,2,400,四\n",
            "合同编号,期次,金额,备注\nA,1,100,一\nD,1,500,二\nC,1,300,三\nC,2,410,四\n",
        ])?;
        let status = command(&db, "get", json!({}))?;
        let mut args = json!({"dbId":status["dbId"],"revision":status["revision"],"sources":sources,"keys":["合同编号"],"previewKeys":true});
        let preview = command(&db, "versions", args.clone())?;
        assert!(preview["rows"].is_null());
        assert_eq!(list(&preview["coverage"]).len(), 3);
        assert!(list(&preview["coverage"])
            .iter()
            .all(|c| c == &json!({"total":4,"missing":0,"duplicate":2,"pending":2})));
        args["previewKeys"] = false.into();
        args["limit"] = 1.into();
        args["offset"] = 30.into();
        args["filter"] = "不命中".into();
        let output = dir.path().join("diff.xlsx");
        let request = json!({"format":"xlsx","versionDiff":args});
        assert_eq!(
            crate::output::export_book(&db, &output, request.clone())?,
            11
        );
        assert!(crate::output::export_book(&db, &output, request).is_err());
        let mut book = calamine::open_workbook_auto(&output).map_err(err)?;
        assert_eq!(
            book.sheet_names(),
            ["版本来源", "字段修改", "整行增删", "结构变化", "待核对"]
        );
        for (sheet, count) in [
            ("版本来源", 3),
            ("字段修改", 2),
            ("整行增删", 2),
            ("结构变化", 1),
            ("待核对", 6),
        ] {
            assert_eq!(
                book.worksheet_range(sheet).map_err(err)?.height(),
                count + 1
            );
        }
        let changed = book.worksheet_range("字段修改").map_err(err)?;
        assert_eq!(changed[(1, 5)].to_string(), "100");
        assert_eq!(changed[(2, 5)].to_string(), "120");
        args["keys"] = json!(["合同编号", "期次"]);
        args["previewKeys"] = true.into();
        assert!(list(&command(&db, "versions", args.clone())?["coverage"])
            .iter()
            .all(|c| c["pending"] == 0));
        args["previewKeys"] = false.into();
        assert_eq!(command(&db, "versions", args)?["stats"]["changes"], 3);
        Ok(())
    }
}

#[cfg(test)]
mod filter_tests;
