//! Version-bound results. Indexes select candidate rows. Cell-level checks precede pagination.
pub(super) mod accelerated;
mod alignment;
mod browse;
mod column_filter;
mod layout;
mod linked;
#[cfg(test)]
mod scan_tests;
mod source_filter;
pub(super) mod split_page;
use super::*;
pub(super) use alignment::{align, preview as align_preview, visit as visit_alignment};
pub(super) use linked::{linked_preview, linked_targets};
use source_filter::{Choices, SourceFilter};
use std::cmp::Ordering as Cmp;
use std::rc::Rc;
use std::time::Instant;
static REQUEST: AtomicU64 = AtomicU64::new(1);

const FIELDS: &str = concat!(
    "a.row_id,a.file_path,a.file_name,a.sheet_name,a.block_key,a.excel_row_num,a.first_column_num,a.headers_json,
 a.values_json,a.cell_meta_json,a.schema_hash,a.file_id,a.workspace_id,a.file_state,a.workspace_state,a.key_columns_json,
 (SELECT CASE count(*) WHEN 0 THEN 0 WHEN 1 THEN min(p.id) ELSE -1 END FROM snapshots p WHERE p.kind='pin' AND ",
    include_str!("snapshot/matches.sql"),
    "),a.sheet_id"
);
pub(super) fn fetch(
    c: &Connection,
    clause: &str,
    params: impl rusqlite::Params,
) -> Fallible<Vec<Hit>> {
    let mut q = c.prepare(&format!(
        "SELECT {FIELDS} FROM active_rows a WHERE {clause}"
    ))?;
    let mut rows = q.query(params)?;
    let mut hits = vec![];
    while let Some(row) = rows.next()? {
        hits.push(read(row, false)?);
    }
    Ok(hits)
}
// Keep physical indices stable for source references and union projection.
// Filtering out hidden matches alone still leaks their values through whole-row
// copies, detail pages, summaries, primary comparisons and snapshots.
pub(super) fn mask_hidden(h: &mut Hit) {
    let hidden = numbers(&h.meta["hiddenCols"]);
    if !hidden.is_empty() {
        h.meta["visibleOnly"] = true.into();
    }
    for col in hidden {
        let Ok(i) = usize::try_from(col) else {
            continue;
        };
        if let Some(value) = h.values.get_mut(i) {
            value.clear();
        }
        if let Some(kind) = h.types.get_mut(i) {
            *kind = "empty".into();
        }
        for (name, blank) in [
            ("raw", Value::Null),
            ("types", json!("empty")),
            ("formulas", json!("")),
            ("units", json!("")),
        ] {
            if let Some(cell) = h.meta.get_mut(name).and_then(|values| values.get_mut(i)) {
                *cell = blank;
            }
        }
    }
}

fn read_scoped(row: &rusqlite::Row<'_>, by_source: bool, visible: bool) -> Fallible<Hit> {
    let mut h = read(row, by_source)?;
    if visible && h.meta["hiddenCols"].is_array() {
        mask_hidden(&mut h);
    }
    Ok(h)
}

fn read(row: &rusqlite::Row<'_>, by_source: bool) -> Fallible<Hit> {
    let get = |i: usize| row.get::<_, String>(i);
    let meta: Value = serde_json::from_slice(row.get_ref(9)?.as_bytes()?)?;
    let schema = get(10)?;
    let file_id = row.get(11)?;
    let sheet = get(3)?;
    let block = get(4)?;
    let state = if get(14)? != "online" {
        "offline".to_owned()
    } else {
        get(13)?
    };
    let headers: Vec<String> = serde_json::from_slice(row.get_ref(7)?.as_bytes()?)?;
    let mut types = strings(&meta["types"]);
    types.resize_with(headers.len(), || "text".into());
    Ok(Hit {
        id: row.get(0)?,
        path: get(1)?,
        file: get(2)?,
        sheet: sheet.clone(),
        block: block.clone(),
        row: row.get(5)?,
        first_col: row.get(6)?,
        headers,
        values: serde_json::from_slice(row.get_ref(8)?.as_bytes()?)?,
        types,
        meta,
        group: if by_source {
            json!([file_id, sheet, block]).to_string()
        } else {
            schema.clone()
        },
        schema,
        file_id,
        workspace_id: row.get(12)?,
        stale: state != "ok",
        state,
        key_columns: serde_json::from_slice(row.get_ref(15)?.as_bytes()?)?,
        pinned: row.get::<_, i64>(16)? != 0,
        pin_id: Some(row.get::<_, i64>(16)?).filter(|id| *id > 0),
        ..Hit::default()
    })
}

fn value<'a>(h: &'a Hit, column: &str) -> &'a str {
    h.headers
        .iter()
        .position(|s| s == column)
        .map(|i| h.values[i].as_str())
        .unwrap_or_default()
}
// Retain a short sort key, never all source values or cell metadata, for a sorted page.
type Source = Rc<(String, String, String)>;
struct Rank {
    field: SortField,
    source: Source,
    row: u32,
    id: i64,
}
impl Rank {
    fn new(h: &Hit, sort: &Value, source: Source) -> Self {
        Self {
            field: SortField::new(value(h, text(&sort["column"])), sort),
            source,
            row: h.row,
            id: h.id,
        }
    }
    fn compare(&self, other: &Self, desc: bool) -> Cmp {
        self.field.compare(&other.field, desc).then_with(|| {
            (&self.source, self.row, self.id).cmp(&(&other.source, other.row, other.id))
        })
    }
}

// The in-memory and external sort must agree, including on mixed columns,
// negative zero, strings with thousands separators, and blanks in DESC.
struct SortField {
    value: String,
    numeric: Option<f64>,
}
impl SortField {
    fn new(raw: &str, sort: &Value) -> Self {
        let value = raw.trim().to_owned();
        let numeric = if matches!(text(&sort["type"]), "date" | "text") {
            None
        } else {
            if value.contains(',') {
                value.replace(',', "").parse::<f64>()
            } else {
                value.parse::<f64>()
            }
            .ok()
            .filter(|x| x.is_finite())
        };
        Self { value, numeric }
    }
    fn compare(&self, other: &Self, desc: bool) -> Cmp {
        let empty = self.value.is_empty().cmp(&other.value.is_empty());
        if !empty.is_eq() {
            return empty;
        }
        let mut by_field = match (self.numeric, other.numeric) {
            (Some(l), Some(r)) => l.total_cmp(&r),
            (Some(_), None) => Cmp::Less,
            (None, Some(_)) => Cmp::Greater,
            _ => self.value.cmp(&other.value),
        };
        if desc {
            by_field = by_field.reverse()
        }
        by_field
    }
}

type GroupInfo = (Vec<String>, Vec<bool>, usize, String, String);

fn read_values(row: &rusqlite::Row<'_>, hit: &mut Hit) -> Fallible<()> {
    replace_values(row.get_ref(8)?.as_bytes()?, hit)
}

fn replace_values(bytes: &[u8], hit: &mut Hit) -> Fallible<()> {
    let mut data = serde_json::Deserializer::from_slice(bytes);
    Deserialize::deserialize_in_place(&mut data, &mut hit.values)?;
    data.end()?;
    Ok(())
}

#[derive(Default)]
struct Groups {
    index: HashMap<String, usize>,
    groups: Vec<GroupInfo>,
    union_indices: HashMap<String, Vec<usize>>,
    union_base: Vec<String>,
}
impl Groups {
    fn push(&mut self, h: &Hit, source: bool) {
        self.observe(h, source, 1);
    }
    fn observe(&mut self, h: &Hit, source: bool, rows: usize) {
        let i = match self.index.get(&h.group) {
            Some(i) => *i,
            None => {
                let i = self.groups.len();
                self.index.insert(h.group.clone(), i);
                let title = if h.group == "union" {
                    "全部合并".into()
                } else if source
                    && h.sheet == "拆分明细（只读）"
                    && h.file.to_ascii_lowercase().ends_with(".duckdb")
                {
                    format!("{} · {}", h.file, h.sheet)
                } else if source {
                    format!("{} · {} · {}", h.file, h.sheet, h.block)
                } else {
                    h.sheet.clone()
                };
                let headers = if h.group == "union" && !self.union_base.is_empty() {
                    std::mem::take(&mut self.union_base)
                } else {
                    h.headers.clone()
                };
                let empty = vec![true; headers.len()];
                self.groups
                    .push((headers, empty, 0, title, h.group.clone()));
                i
            }
        };
        let (headers, empty, n, _, _) = &mut self.groups[i];
        if h.group == "union" {
            // Track the union by field name in a single streaming pass. Only
            // the visible page needs to materialize the rectangular rows.
            let indices = self
                .union_indices
                .entry(h.schema.clone())
                .or_insert_with(|| {
                    h.headers
                        .iter()
                        .map(|col| {
                            headers.iter().position(|k| k == col).unwrap_or_else(|| {
                                headers.push(col.clone());
                                empty.push(true);
                                headers.len() - 1
                            })
                        })
                        .collect()
                });
            for (&idx, v) in indices.iter().zip(&h.values) {
                empty[idx] &= v.trim().is_empty();
            }
        } else {
            for (flag, v) in empty.iter_mut().zip(&h.values) {
                *flag &= v.trim().is_empty()
            }
        }
        *n += rows;
    }
    fn add_page(&mut self, sample: &Hit, source: bool, rows: usize, empty: Vec<bool>) {
        // The sample supplies the schema, but it need not itself be a
        // matching row. Merge only the masks of the actual matches.
        if let Some(&i) = self.index.get(&sample.group) {
            let (_, current, n, ..) = &mut self.groups[i];
            *n += rows;
            for (flag, part) in current.iter_mut().zip(empty) {
                *flag &= part;
            }
        } else {
            self.observe(sample, source, rows);
            self.groups.last_mut().unwrap().1 = empty;
        }
    }
    // The first accepted row established the schema and any union mapping.
    // For adjacent off-page rows only the still-empty columns can change.
    fn count_adjacent(&mut self, prior: &mut Hit, row: &rusqlite::Row<'_>) -> Fallible<()> {
        let (_, empty, n, _, _) = &mut self.groups[self.index[&prior.group]];
        if !empty.contains(&true) {
            *n += 1;
            return Ok(());
        }
        read_values(row, prior)?;
        self.push(prior, false);
        Ok(())
    }
    fn render(self, complete: bool) -> Value {
        Value::Array(
            self.groups
                .into_iter()
                .map(|(headers, flags, count, title, key)| {
                    let empty: Vec<_> = headers
                        .iter()
                        .zip(flags)
                        .filter(|(_, f)| complete && *f)
                        .map(|(k, _)| k)
                        .collect();
                    json!({"headers":headers,"empty":empty,"count":count,"title":title,"key":key})
                })
                .collect(),
        )
    }
}

fn project(h: &mut Hit, columns: &[String]) -> Fallible<()> {
    if h.headers == columns {
        return Ok(());
    }
    reindex(h, columns, false)
}

// Move the cell metadata together with each displayed field. A missing field
// in a union is a blank cell, never an alias for another source column.
fn reindex(h: &mut Hit, columns: &[String], fill_missing: bool) -> Fallible<()> {
    let by_name = h
        .headers
        .iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect::<HashMap<_, _>>();
    let ids = columns
        .iter()
        .map(|s| {
            let id = by_name.get(s).copied();
            if !fill_missing && id.is_none() {
                return Err(format!("选择的列「{s}」已失效"));
            }
            Ok(id)
        })
        .collect::<Res<Vec<_>>>()?;
    for (name, blank) in [
        ("raw", Value::Null),
        ("types", json!("empty")),
        ("formulas", json!("")),
        ("units", json!("")),
    ] {
        if let Some(values) = h.meta[name].as_array() {
            h.meta[name] = Value::Array(
                ids.iter()
                    .map(|id| id.and_then(|i| values.get(i)).unwrap_or(&blank).clone())
                    .collect(),
            )
        }
    }
    for name in ["hiddenCols", "inherited"] {
        if h.meta[name].is_array() {
            let marked = numbers(&h.meta[name]);
            h.meta[name] = json!(ids
                .iter()
                .enumerate()
                .filter(|(_, old)| old.is_some_and(|i| marked.contains(&(i as i64))))
                .map(|(i, _)| i)
                .collect::<Vec<_>>())
        }
    }
    h.types = ids
        .iter()
        .map(|id| {
            id.and_then(|i| h.types.get(i))
                .cloned()
                .unwrap_or_else(|| "empty".into())
        })
        .collect();
    h.values = ids
        .iter()
        .map(|id| {
            id.and_then(|i| h.values.get(i))
                .cloned()
                .unwrap_or_default()
        })
        .collect();
    h.headers = columns.to_vec();
    Ok(())
}
fn numbers(v: &Value) -> HashSet<i64> {
    list(v).iter().filter_map(Value::as_i64).collect()
}
struct Selection<'a> {
    sel: &'a Value,
    ids: HashSet<i64>,
    except: HashSet<i64>,
    positions: HashMap<String, usize>,
}
impl<'a> Selection<'a> {
    fn new(a: &'a Value) -> Self {
        let sel = &a["selection"];
        Self {
            sel,
            ids: numbers(&sel["ids"]),
            except: numbers(&sel["except"]),
            positions: HashMap::new(),
        }
    }
    fn includes(&mut self, h: &mut Hit) -> bool {
        let sel = self.sel;
        let ranges = list(&sel["ranges"]);
        let i = if ranges.is_empty() {
            0
        } else {
            let pos = self.positions.entry(h.group.clone()).or_default();
            *pos += 1;
            *pos - 1
        };
        if self.except.contains(&h.id) {
            return false;
        }
        let mut include = yes(&sel["all"])
            || (sel["ids"].is_null() && ranges.is_empty())
            || self.ids.contains(&h.id);
        let mut fields = Vec::new();
        for r in ranges {
            if text(&r["group"]) != h.group {
                continue;
            }
            let first = r["first"].as_u64().unwrap_or_default() as usize;
            let last = r["last"].as_u64().unwrap_or_default() as usize;
            if (first.min(last)..=first.max(last)).contains(&i) {
                include = true;
                fields.extend(strings(&r["columns"]));
            }
        }
        if !include {
            return false;
        }
        if sel["cells"].is_object() {
            let cells = strings(&sel["cells"][h.id.to_string()]);
            if !cells.is_empty() {
                fields = cells;
            }
        }
        h.projection = self
            .ordered(h)
            .into_iter()
            .filter(|s| fields.is_empty() || fields.contains(s))
            .collect();
        true
    }
    fn ordered(&self, h: &Hit) -> Vec<String> {
        let cols = &self.sel["columns"][&h.group];
        if cols.is_array() {
            strings(cols)
        } else {
            h.headers.clone()
        }
    }
    fn finish(&mut self, hits: &mut Vec<Hit>, mode: &str, pin: bool) -> Fallible<()> {
        hits.retain_mut(|h| self.includes(h));
        if mode == "add" {
            for hit in hits.iter_mut() {
                hit.projection.retain(|name| hit.headers.contains(name));
                if pin && hit.projection.is_empty() && hit.group == "union" {
                    hit.projection.clone_from(&hit.headers);
                }
            }
        }
        if mode == "add" && hits.is_empty() {
            return Err("原行已更新或未选中任何行，请重新查询".into());
        }
        if hits.iter().any(|h| h.projection.is_empty()) {
            return Err("请至少选择一列".into());
        }
        if mode == "add" || mode == "ids" {
            return Ok(());
        }
        let rectangles = self.sel["cells"].as_object().is_some_and(|v| !v.is_empty())
            || !list(&self.sel["ranges"]).is_empty();
        let mut unions = HashMap::<String, HashSet<String>>::new();
        if rectangles {
            for h in hits.iter() {
                unions
                    .entry(h.group.clone())
                    .or_default()
                    .extend(h.projection.iter().cloned());
            }
        }
        for h in hits {
            self.project_hit(h, unions.get(&h.group))?;
        }
        Ok(())
    }
    fn project_hit(&self, h: &mut Hit, union: Option<&HashSet<String>>) -> Fallible<()> {
        if h.projection.is_empty() {
            return Err("请至少选择一列".into());
        }
        if let Some(union) = union {
            let ordered: Vec<_> = self
                .ordered(h)
                .into_iter()
                .filter(|s| union.contains(s))
                .collect();
            project(h, &ordered)?;
            // Rectangles do not authorize unselected cells within their bounding box.
            for (i, s) in h.headers.iter().enumerate() {
                if h.projection.contains(s) {
                    continue;
                }
                h.values[i].clear();
                h.types[i] = "empty".into();
                for (k, blank) in [
                    ("types", json!("empty")),
                    ("raw", Value::Null),
                    ("formulas", json!("")),
                    ("units", json!("")),
                ] {
                    if h.meta[k].is_array() {
                        h.meta[k][i] = blank
                    }
                }
            }
        } else {
            project(h, &h.projection.clone())?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Summary {
    rows: usize,
    sources: HashSet<(i64, String, String)>,
    nonempty: usize,
    numeric: usize,
    tally: BTreeMap<String, (f64, usize)>,
}
impl Summary {
    fn ingest(&mut self, h: &Hit) {
        self.rows += 1;
        self.sources
            .insert((h.file_id, h.sheet.clone(), h.block.clone()));
        for (i, v) in h.values.iter().enumerate() {
            if v.trim().is_empty() {
                continue;
            }
            self.nonempty += 1;
            if !matches!(h.types[i].as_str(), "number" | "percent")
                || ["编号", "编码", "证件", "单号", "手机号"]
                    .iter()
                    .any(|s| h.headers[i].contains(s))
            {
                continue;
            }
            if let Ok(n) = h.meta["raw"][i]
                .as_str()
                .unwrap_or(v)
                .replace(',', "")
                .parse::<f64>()
            {
                if !n.is_finite() {
                    continue;
                }
                let name = &h.headers[i];
                let unit = h.meta["units"][i]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| {
                        name.split_once(['(', '（'])
                            .map(|(_, tail)| tail.trim_end_matches([')', '）']))
                    })
                    .unwrap_or(name);
                let entry = self.tally.entry(unit.to_string()).or_default();
                entry.0 += n;
                entry.1 += 1;
                self.numeric += 1;
            }
        }
    }
    fn render(self) -> Value {
        let by_unit=self.tally.into_iter().map(|(unit,(sum,count))|json!({"unit":unit,"count":count,"sum":sum,"average":sum/(count as f64)})).collect::<Vec<_>>();
        json!({"rows":self.rows,"sources":self.sources.len(),"nonEmpty":self.nonempty,"numericCount":self.numeric,"byUnit":by_unit})
    }
}

pub(super) fn run(c: &Connection, a: &Value, op: &str) -> Fallible<(Value, Vec<Hit>)> {
    run_with(c, a, op, None, None)
}

// Only an unqualified positive substring can be verified from cell values
// alone. Keep full query evaluation for every visible row and advanced query.
fn simple_term(query: &Query) -> Option<&str> {
    match query {
        Query::And(items) | Query::Or(items) if items.len() == 1 => simple_term(&items[0]),
        Query::Term {
            field,
            value,
            exact: false,
        } if field.is_empty() => Some(value),
        _ => None,
    }
}

fn may_index_formula(row: &rusqlite::Row<'_>) -> Fallible<bool> {
    let meta = row.get_ref(9)?.as_str()?;
    // Escaped JSON keys also need the full metadata parser.
    Ok(meta.contains("indexFormula") || meta.contains('\\'))
}

fn split_columns(s: &str) -> Option<&str> {
    s.strip_prefix("split-columns-v1:")
        .or_else(|| s.strip_prefix("split-columns-v2:")?.splitn(3, ':').nth(2))
}

// Only target whole published blocks here. A sheet filter alone happens
// *after* FTS enumeration. A common value such as 北区 could otherwise make
// opening B read millions of candidates belonging only to A. A missing or
// old envelope disables pruning. Keep all original predicates in the scan.
struct SplitWindow {
    lo: i64,
    hi: i64,
    sheet: i64,
    flags: String,
}
struct SplitEnvelope {
    lo: i64,
    hi: i64,
    windows: Vec<SplitWindow>,
}
const MAX_WINDOWS: usize = 8;
fn fts_window(
    c: &Connection,
    clauses: &[String],
    params: &[String],
    global: bool,
) -> Fallible<Option<SplitEnvelope>> {
    let scope = if clauses.is_empty() {
        if !global {
            return Ok(None);
        }
        // Do not turn an unscoped search into a walk of a large catalogue.
        format!("1 LIMIT {}", MAX_WINDOWS + 1)
    } else {
        clauses.join(" AND ")
    };
    let sql = format!(
        "SELECT a.path_key,a.fingerprint,a.sheet_id FROM
          (SELECT f.id file_id,f.path_key,v.fingerprint,s.id sheet_id,s.sheet_name,s.block_key
           FROM files f JOIN file_versions v ON v.id=f.active_version_id
           JOIN sheets s ON s.version_id=v.id) a
         WHERE {scope}"
    );
    let mut stmt = c.prepare(&sql)?;
    let mut blocks = stmt.query(rusqlite::params_from_iter(params))?;
    let mut bounds = SplitEnvelope {
        lo: i64::MAX,
        hi: 0,
        windows: vec![],
    };
    while let Some(row) = blocks.next()? {
        if !row.get_ref(0)?.as_str()?.starts_with("eqs:split:") {
            return Ok(None);
        }
        let fingerprint: Option<String> = row.get(1)?;
        let Some(fingerprint) = fingerprint.as_deref() else {
            return Ok(None);
        };
        let (lo, hi, flags) = if let Some(data) = fingerprint.strip_prefix("split-columns-v2:") {
            let mut parts = data.splitn(3, ':');
            let (Some(lo), Some(hi), Some(flags)) = (
                parts.next().and_then(|s| s.parse::<i64>().ok()),
                parts.next().and_then(|s| s.parse::<i64>().ok()),
                parts.next(),
            ) else {
                return Ok(None);
            };
            (lo, hi, flags)
        } else if let Some(flags) = fingerprint.strip_prefix("split-columns-v1:") {
            // The previous writer used the same monotonic sequence. Resolve
            // its endpoints with two indexed seeks, without rebuilding it.
            let (Some(lo),Some(hi))=c.query_row(
                "SELECT (SELECT id FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num LIMIT 1),
                        (SELECT id FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num DESC LIMIT 1)",
                [row.get::<_,i64>(2)?], |r|Ok((r.get::<_,Option<i64>>(0)?,r.get::<_,Option<i64>>(1)?)))?
                else {return Ok(None)};
            (lo, hi, flags)
        } else {
            return Ok(None);
        };
        if lo <= 0 || hi < lo {
            return Ok(None);
        }
        if bounds.windows.len() <= MAX_WINDOWS {
            bounds.windows.push(SplitWindow {
                lo,
                hi,
                sheet: row.get(2)?,
                flags: flags.to_owned(),
            });
        }
        bounds.lo = bounds.lo.min(lo);
        bounds.hi = bounds.hi.max(hi);
    }
    if bounds.windows.len() > MAX_WINDOWS {
        if clauses.is_empty() {
            return Ok(None);
        }
        bounds.windows.clear();
    }
    // FTS enumeration follows rowid, which can differ from file creation
    // order when a previously imported source has just been refreshed.
    bounds.windows.sort_unstable_by_key(|w| w.lo);
    if bounds
        .windows
        .windows(2)
        .any(|pair| pair[0].hi >= pair[1].lo)
    {
        return Ok(None);
    }
    Ok((bounds.hi > 0).then_some(bounds))
}

fn sheet_scope_sql(sheet_id: &str) -> String {
    format!(
        "{sheet_id} IN (SELECT s.id FROM json_each(?) j
        JOIN files f ON f.id=json_extract(j.value,'$.fileId')
        JOIN sheets s ON s.version_id=f.active_version_id
         AND s.sheet_name=json_extract(j.value,'$.sheet'))"
    )
}

// ORDER BY on a filtered view can sort every projected row in a temporary
// B-tree, including repeated headers, values and metadata, even for page 1.
// Drive the scan with the existing (sheet_id,excel_row_num) covering index
// in import order, then fetch by rowid through the visibility-checked view.
// FTS and short ID lists already supply their own ordered rowid streams.
fn scan_sql(view: &str, restrictions: &[String], fts: bool, by_id: bool) -> String {
    let (source, order) = if fts {
        (
            format!("rows_fts CROSS JOIN {view} a ON rows_fts.rowid=a.row_id"),
            "rows_fts.rowid",
        )
    } else if restrictions.is_empty() {
        (format!("{view} a"), "a.row_id")
    } else {
        (
            format!("rows seq CROSS JOIN {view} a ON seq.id=a.row_id"),
            if by_id {
                "seq.id"
            } else {
                "seq.sheet_id,seq.excel_row_num"
            },
        )
    };
    let mut sql = format!("SELECT {FIELDS} FROM {source}");
    if !restrictions.is_empty() {
        sql.push_str(&format!(" WHERE {}", restrictions.join(" AND ")))
    }
    sql.push_str(&format!(" ORDER BY {order}"));
    sql
}

pub(super) fn run_with(
    c: &Connection,
    a: &Value,
    op: &str,
    mut visitor: Option<&mut dyn FnMut(Hit) -> Res<()>>,
    coverage: Option<&coverage::Cache>,
) -> Fallible<(Value, Vec<Hit>)> {
    let started = Instant::now();
    let task = ticket();
    let screen = if matches!(op, "search" | "batch" | "profile_values" | "lookup_values") {
        a["screenId"].as_u64().unwrap_or_default()
    } else {
        0
    };
    let ensure_current = || -> Fallible<()> {
        if screen != 0 && STOPPED[screen as usize % STOPPED.len()].load(Ordering::Acquire) == screen
        {
            return Err("查询已取消".into());
        }
        check(task)
    };
    ensure_current()?;
    let (db, rev) = revision(c, a)?;
    let pref = manage::prefs(c)?;
    let mut profile = (op == "profile_values")
        .then(|| column_filter::Profile::new(a))
        .transpose()?;
    let rules = column_filter::Rule::parse(a, profile.is_some())?;
    let mut choices = (op == "lookup_values")
        .then(|| Choices::new(a))
        .transpose()?;
    let filters = SourceFilter::parse(a, choices.as_ref().map(|v| v.column))?;
    let mut linked = linked::LinkedCell::parse(a)?;
    let mut batch = if a["entries"].is_array() {
        Some(batch::Batch::new(a)?)
    } else {
        None
    };
    // Batch keywords and the optional row restriction are different predicates.
    // Keep older batches (without withinQuery) independent of the search bar.
    let q = Query::parse(if batch.is_some() {
        text(&a["withinQuery"])
    } else if linked.is_some() {
        ""
    } else {
        text(&a["query"])
    })?;
    let extended = !matches!(q, Query::All) && !list(&a["enhancements"]).is_empty();
    let by_source = text(&a["groupBy"]) == "sheet";
    let visible = yes(&a["visibleOnly"]);
    let mut layout = layout::Layout::new(a)?;
    let display = matches!(op, "search" | "batch");
    let special = matches!(text(&a["part"]), "main" | "detail");
    let simple_union = layout.union
        && !special
        && !layout.needs_order()
        && (display || profile.is_some() || op == "ids");
    let sorted = profile.is_none() && !text(&a["sort"]["column"]).is_empty();
    // Detail paging and streaming expand the same ordered source IDs for
    // each input position. Sorting after expansion would mix those positions.
    let planned = layout.needs_order()
        || (layout.union && !simple_union)
        || (sorted && text(&a["part"]) == "detail" && batch.is_some());
    let sort = sorted && !planned;
    let quick = display && !planned && yes(&a["quick"]) && !sort && batch.is_none() && !extended;
    let rectangles = a["selection"]["cells"]
        .as_object()
        .is_some_and(|v| !v.is_empty())
        || !list(&a["selection"]["ranges"]).is_empty();
    let direct = visitor.is_some() && !rectangles;
    let stream = !special
        && ((!sort && (op == "ids" || direct))
            || (op == "summarize" && (!sort || list(&a["selection"]["ranges"]).is_empty())));
    let rank_only = sort && !special && (display || (op == "ids" && a["selection"].is_null()));
    let visit_detail = visitor.is_some() && batch.is_some() && text(&a["part"]) == "detail";
    let detail_page = (display || visit_detail) && batch.is_some() && text(&a["part"]) == "detail";
    let only_main = batch.is_some() && text(&a["part"]) == "main";
    // A group page only consumes source rows. Its parent already owns the
    // complete batch summary, while special exports still need their own rows.
    let collect_batch = special || (display && !yes(&a["itemsOnly"]));
    let mut batch_page = batch::Budget::default();
    let materialize = !rank_only && !detail_page && (sort || !display || special);
    let mut sources = HashMap::<i64, Source>::new();
    let mut ranks = vec![];
    let mut selection = Selection::new(a);
    let mut summary = Summary::default();
    let mut result_ids = Vec::new();
    let offset = a["offset"].as_u64().unwrap_or_default() as usize;
    let limit = a["limit"].as_u64().unwrap_or(200).clamp(1, 1000) as usize;
    // A first pass gathers exact matching keys across *all* pages, without
    // retaining row payloads. The second pass observes the same transaction,
    // source scopes and column filters, including for export and selection.
    let expand = yes(&a["expandPrimary"])
        && !list(&a["primaryFields"]).is_empty()
        && !matches!(q, Query::All)
        && batch.is_none()
        && linked.is_none();
    let mut seed_pass = expand;
    let mut keys = HashSet::new();
    let mut supplement_count = 0;
    // A selected workspace may still contain v1/v2 rows. Never apply a
    // newer mandatory gram to an older snapshot. Scope the feature check by
    // the very same file IDs that the query filters below.
    let scope = &a["sheetScope"];
    let index_rules = if expand
        || (linked.is_none()
            && (extended
                || yes(&a["searchFormulas"])
                || (batch.is_none() && matches!(q, Query::All))))
    {
        0
    } else if list(scope).is_empty() {
        c.query_row(
            "SELECT coalesce(min(rules_revision),0) FROM file_versions WHERE state='ready'",
            [],
            |r| r.get::<_, i64>(0),
        )?
    } else {
        c.query_row(
            "SELECT coalesce(min(rules_revision),0) FROM file_versions WHERE state='ready'
             AND file_id IN (SELECT json_extract(value,'$.fileId') FROM json_each(?))",
            [scope.to_string()],
            |r| r.get::<_, i64>(0),
        )?
    };
    let extended_grams = index_rules >= query::INDEX_RULES;
    let grams = if index_rules < 2 {
        None
    } else if let Some(cell) = &linked {
        cell.fts(c, scope, extended_grams)?
    } else if let Some(b) = &batch {
        b.fts(extended_grams)
    } else {
        q.fts(extended_grams)
    };
    let view = if yes(&a["history"]) {
        "published_rows"
    } else {
        "active_rows"
    };
    let mut restrictions = vec![];
    let mut params = vec![];
    if let Some(g) = grams {
        restrictions.push("rows_fts MATCH ?1".to_string());
        params.push(g)
    }
    let fts = !params.is_empty();
    let sheet_id = if fts { "a.sheet_id" } else { "seq.sheet_id" };
    let mut source_filters = vec![];
    for (key, column) in [("fileId", "f.id"), ("workspaceId", "f.workspace_id")] {
        if !a[key].is_null() && number(&a[key])? != 0 {
            source_filters.push(format!("{column}=?"));
            params.push(number(&a[key])?.to_string());
        }
    }
    for (key, column) in [("sheet", "s.sheet_name"), ("block", "s.block_key")] {
        if !text(&a[key]).is_empty() {
            source_filters.push(format!("{column}=?"));
            params.push(text(&a[key]).to_owned());
        }
    }
    if !source_filters.is_empty() {
        restrictions.push(format!("{sheet_id} IN (SELECT s.id FROM files f JOIN sheets s ON s.version_id=f.active_version_id WHERE {})", source_filters.join(" AND ")));
    }
    if let Some(cell) = &linked {
        cell.restrict(c, &a["sheetScope"], &mut restrictions, &mut params)?;
    }
    // Resolve file and sheet as a pair. Equal names in different workbooks
    // are distinct even when several files are being searched at once.
    if !list(&a["sheetScope"]).is_empty() {
        restrictions.push(sheet_scope_sql(sheet_id));
        params.push(a["sheetScope"].to_string());
    }
    let group = text(&a["group"]);
    if !planned && !layout.union && !group.is_empty() {
        if by_source {
            let parts: Value = serde_json::from_str(group)?;
            restrictions.push(format!("{sheet_id} IN (SELECT s.id FROM files f JOIN sheets s ON s.version_id=f.active_version_id WHERE f.id=? AND s.sheet_name=? AND s.block_key=?)"));
            params.extend([
                number(&parts[0])?.to_string(),
                text(&parts[1]).to_owned(),
                text(&parts[2]).to_owned(),
            ]);
        } else {
            restrictions.push(format!(
                "{sheet_id} IN (SELECT id FROM sheets WHERE schema_hash=?)"
            ));
            params.push(group.to_owned());
        }
    }
    // A sorted selection or rectangular range normally needs all matches
    // before projection. One split sheet can instead walk the cached order.
    let deliver = (visitor.is_some() && op == "select" && (sort || rectangles))
        || (op == "summarize" && sort && !list(&a["selection"]["ranges"]).is_empty());
    let master = matches!(q, Query::All)
        && linked.is_none()
        && batch.is_none()
        && (!filters.is_empty()
            || choices.is_some()
            || !rules.is_empty()
            || profile.is_some()
            || sort
            || deliver)
        && (matches!(op, "search" | "lookup_values" | "profile_values") || deliver);
    let envelope = if fts {
        fts_window(
            c,
            &restrictions[1..],
            &params[1..],
            coverage.is_some() && op == "search",
        )?
    } else if master {
        let scope = restrictions
            .iter()
            .map(|s| s.replace("seq.sheet_id", "a.sheet_id"))
            .collect::<Vec<_>>();
        fts_window(c, &scope, &params, false)?
    } else {
        None
    };
    if let Some(bounds) = envelope.as_ref().filter(|_| fts) {
        restrictions
            .push("rows_fts.rowid BETWEEN CAST(? AS INTEGER) AND CAST(? AS INTEGER)".into());
        params.extend([bounds.lo.to_string(), bounds.hi.to_string()]);
    }
    let ids = list(&a["selection"]["ids"]);
    let by_id = !planned
        && profile.is_none()
        && !display
        && batch.is_none()
        && !yes(&a["selection"]["all"])
        && list(&a["selection"]["ranges"]).is_empty()
        && !ids.is_empty()
        && ids.len() < 1001;
    if by_id {
        let numbers = ids
            .iter()
            .map(|n| number(n).map(|n| n.to_string()))
            .collect::<Fallible<Vec<_>>>()?;
        let row_id = if fts { "a.row_id" } else { "seq.id" };
        restrictions.push(format!("{row_id} IN ({})", numbers.join(",")));
    }
    // A sequential browse rarely reuses data pages. Bound the private cache
    // of each concurrent reader. engine::open resets it on every pool checkout.
    if display && !planned && (!sort || envelope.as_ref().is_some_and(|w| w.windows.len() == 1)) {
        c.execute_batch("PRAGMA cache_size=-8192")?;
    }
    let mut groups = Groups::default();
    if simple_union {
        groups.union_base = layout.take_union_base();
    }
    let mut sheet_counts = BTreeMap::<i64, BTreeMap<String, usize>>::new();
    let mut count_sheet = |h: &Hit, rows: usize| {
        let counts = sheet_counts.entry(h.file_id).or_default();
        if let Some(n) = counts.get_mut(&h.sheet) {
            *n += rows;
        } else {
            counts.insert(h.sheet.clone(), rows);
        }
    };
    // Reuse the schema for off-page rows in the same block. A nonempty
    // query always has to be verified per cell, including FTS candidates.
    let term = if !extended && !yes(&a["searchFormulas"]) {
        simple_term(&q)
    } else {
        None
    };
    // Neither Unicode lowercase nor width folding can map a non-Han
    // character to a Han character, so those searches need no allocation.
    let han = term.is_some_and(|v| v.chars().all(|c| ('\u{3400}'..='\u{9fff}').contains(&c)));
    // A conservative rejection test for noisy numeric candidates in wide
    // rows, including older indexes. Escapes, formulas or full-width numbers
    // require the normal parser. Always verify matches in individual cells.
    let raw_probe = term.filter(|s| {
        !expand
            && !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_digit() || ('\u{3400}'..='\u{9fff}').contains(&c))
    });
    let single_scope = !extended
        && !yes(&a["searchFormulas"])
        && !yes(&a["visibleOnly"])
        && !special
        && !planned
        && !simple_union
        && batch.is_none()
        && !expand
        && !by_id
        && (op == "search" || master || deliver);
    let browsing = (display || profile.is_some())
        && !expand
        && !planned
        && !sort
        && !special
        && (linked.is_none() || op == "search")
        && batch.is_none()
        && (matches!(q, Query::All) || term.is_some())
        && filters.is_empty()
        && (profile.is_some() || rules.is_empty())
        && !yes(&a["visibleOnly"]);
    // The importer writes one whole block at a time in increasing source
    // order. The tree, the home screen and group pages can all skip complete
    // blocks. A quick first page should never wait for coverage scans.
    let mut blocks =
        (browsing && linked.is_none() && op == "search" && matches!(q, Query::All) && !quick)
            .then(|| browse::Reader::new(c, view, a, offset, limit, rev, coverage))
            .transpose()?;
    let sql = if blocks.is_some() {
        browse::block_sql(&restrictions)
    } else {
        scan_sql(view, &restrictions, fts, by_id)
    };
    let mut stmt = c.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(&params))?;
    let mut adjacent: Option<(i64, Hit)> = None;
    let mut hits = vec![];
    let mut suggestions = vec![];
    let mut count = 0usize;
    let mut n_suggest = 0usize;
    let mut complete = true;
    let approved = numbers(&a["confirmedSuggestionIds"]);
    // Ordinary searches preserve the original fast streaming path. Global
    // alignment, comparison, and de-duplication need the entire matched set
    // before taking an offset, a selection, or an individual group's page.
    let mut gathering = planned;
    let mut ordered = None;
    let mut lookup = planned
        .then(|| c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1")))
        .transpose()?;
    let mut send = |h: Hit| -> Fallible<()> {
        if let Some(visit) = visitor.as_mut() {
            visit(h)?;
        } else {
            summary.ingest(&h);
        }
        Ok(())
    };
    let mut ready_pages = if single_scope {
        match (coverage, &envelope) {
            (Some(cache), Some(set)) if !set.windows.is_empty() => {
                let req = split_page::Request {
                    c,
                    a,
                    rev,
                    pref: &pref,
                    view,
                    cache,
                    bounds: &set.windows[0],
                    terms: if fts { Some(&params[0]) } else { None },
                    offset,
                    limit,
                    quick,
                    by_source,
                    rules: &rules,
                };
                if set.windows.len() > 1 {
                    if fts && !sort && !quick && linked.is_none() && op == "search" {
                        req.across(&set.windows, &q, &filters, &ensure_current)?
                    } else {
                        None
                    }
                } else {
                    req.run(
                        linked.as_mut(),
                        &q,
                        &filters,
                        choices
                            .as_mut()
                            .map(|v| v as &mut dyn source_filter::ValueMenu)
                            .or_else(|| {
                                profile
                                    .as_mut()
                                    .map(|p| p as &mut dyn source_filter::ValueMenu)
                            }),
                        deliver.then_some(split_page::Output {
                            rectangles,
                            send: &mut send,
                        }),
                        &ensure_current,
                    )?
                    .map(|page| vec![page])
                }
            }
            _ => None,
        }
    } else {
        None
    };
    if deliver && ready_pages.is_some() {
        ensure_current()?;
        return Ok((
            if op == "summarize" {
                summary.render()
            } else {
                Value::Null
            },
            vec![],
        ));
    }
    loop {
        ensure_current()?;
        if let Some(pages) = ready_pages.take() {
            for page in pages {
                count += page.count;
                complete &= page.complete;
                hits.extend(page.hits);
                if page.count > 0 {
                    count_sheet(&page.sample, page.count);
                    groups.add_page(&page.sample, by_source, page.count, page.empty);
                }
            }
            break;
        }
        if let Some(reader) = &mut blocks {
            let Some(block) = rows.next()? else { break };
            if let Some((sample, len)) =
                reader.collect(block, count, &mut groups, &mut hits, &ensure_current)?
            {
                count_sheet(&sample, len);
                count += len;
            }
            continue;
        }
        let mut original_digest = None;
        let (mut h, sheet_id): (Hit, i64) =
            if let Some(ref mut ids) = ordered {
                let Some(id) = Iterator::next(ids) else { break };
                let mut fetch = lookup.as_mut().ok_or("检索上下文已失效")?.query([id])?;
                let row = fetch.next()?.ok_or("所选行已更新")?;
                let mut h = read_scoped(row, by_source, visible)?;
                if display || op == "select" {
                    layout.compare(&mut h);
                }
                (h, row.get(17)?)
            } else if let Some(row) = rows.next()? {
                if let Some(word) = raw_probe {
                    let raw = row.get_ref(8)?.as_str()?;
                    if !raw.contains(word)
                        && !raw.contains('\\')
                        && (han || !raw.chars().any(|c| ('\u{ff10}'..='\u{ff19}').contains(&c)))
                        && !may_index_formula(row)?
                    {
                        continue;
                    }
                }
                let sheet_id = row.get(17)?;
                if let Some((prev, h)) = adjacent.as_mut() {
                    if sheet_id == *prev
                        && (profile.is_some() || count < offset || hits.len() >= limit)
                        && (term.is_none() || !may_index_formula(row)?)
                    {
                        if let Some(cell) = &mut linked {
                            let matches = match cell.off_page(h, row)? {
                                Some(ok) => ok,
                                None => {
                                    read_values(row, h)?;
                                    h.matched_columns.clear();
                                    cell.accepts(h, &pref, a)
                                }
                            };
                            if !matches {
                                continue;
                            }
                        }
                        if let Some(word) = term {
                            read_values(row, h)?;
                            if !h.values.iter().any(|v| {
                                v.contains(word) || (!han && query::fold(v).contains(word))
                            }) {
                                continue;
                            }
                        }
                        if let Some(stats) = &mut profile {
                            if term.is_none() {
                                read_values(row, h)?;
                            }
                            if rules.iter().all(|rule| rule.accepts(h, &pref, a)) {
                                stats.add(h, &pref, a);
                            }
                            continue;
                        }
                        if quick && count >= offset.saturating_add(limit) {
                            complete = false;
                            break;
                        }
                        if term.is_some() {
                            groups.push(h, false);
                        } else {
                            groups.count_adjacent(h, row)?;
                        }
                        count_sheet(h, 1);
                        count += 1;
                        continue;
                    }
                }
                let mut h = read(row, by_source)?;
                if visible && h.meta["hiddenCols"].is_array() {
                    // Only row identity considers hidden values. Mask before
                    // matching, sorting, primary-key comparison or output.
                    if gathering && !seed_pass {
                        original_digest = layout.dedup_key(&h);
                    }
                    mask_hidden(&mut h);
                }
                (h, sheet_id)
            } else if seed_pass {
                seed_pass = false;
                drop(rows);
                rows = stmt.query(rusqlite::params_from_iter(&params))?;
                continue;
            } else if gathering {
                gathering = false;
                ordered = Some(layout.finish(&a["sort"]));
                if batch.is_some() {
                    batch = Some(batch::Batch::new(a)?);
                }
                continue;
            } else {
                break;
            };
        if layout.union {
            h.group = "union".into();
        }
        if !gathering && !group.is_empty() && group != h.group {
            continue;
        }
        if ordered.is_none() {
            if !query::in_scope(&h, a)
                || (h.stale && yes(&a["onlineOnly"]))
                || (yes(&a["visibleOnly"])
                    && (yes(&h.meta["hidden"]) || yes(&h.meta["hiddenSheet"])))
            {
                continue;
            }
            if !filters.iter().all(|filter| filter.accepts(&h, &pref, a)) {
                continue;
            }
            if !rules.iter().all(|r| r.accepts(&h, &pref, a)) {
                continue;
            }
        }
        if seed_pass {
            if q.accepts(&mut h, &pref, a, false) {
                if let Some(key) = layout.key(&h) {
                    keys.insert(key);
                }
            }
            continue;
        }
        if let Some(b) = &mut batch {
            if !matches!(q, Query::All) {
                if !q.accepts(&mut h, &pref, a, false) {
                    continue;
                }
                h.matched_columns.clear();
                h.reasons.clear();
            }
            let reference = if detail_page { h.id as usize } else { count };
            if !b.accepts(&mut h, a, &pref, reference, !gathering && collect_batch)?
                || (!gathering && (detail_page || only_main))
            {
                continue;
            }
        } else if let Some(cell) = &mut linked {
            if !cell.accepts(&mut h, &pref, a) {
                continue;
            }
        } else if !q.accepts(&mut h, &pref, a, false) {
            h.matched_columns.clear();
            h.reasons.clear();
            if expand
                && layout.key(&h).is_some_and(|key| keys.contains(&key))
                && q.allows_related(&mut h, &pref, a)
            {
                h.meta["supplemented"] = true.into();
                h.reasons.push("按相同主字段补入，未直接命中关键词".into());
                if !gathering {
                    supplement_count += 1;
                }
            } else if !extended || !q.accepts(&mut h, &pref, a, true) {
                continue;
            } else if ordered.is_none()
                && !(op == "add" && text(&a["kind"]) == "collection" && approved.contains(&h.id))
            {
                if n_suggest >= offset && suggestions.len() < limit {
                    suggestions.push(h);
                }
                n_suggest += 1;
                continue;
            }
        }
        if let Some(options) = &mut choices {
            options.add(&h, &pref, a);
            continue;
        }
        if gathering {
            layout.collect(&h, sheet_id, &a["sort"], original_digest);
            continue;
        }
        if let Some(stats) = &mut profile {
            stats.add(&h, &pref, a);
            if browsing {
                adjacent = Some((sheet_id, h));
            }
            continue;
        }
        if quick && count >= offset.saturating_add(limit) {
            complete = false;
            break;
        }
        if !simple_union {
            layout.align(&mut h, op)?;
        }
        if display {
            count_sheet(&h, 1);
        }
        if rank_only {
            if display {
                groups.push(&h, by_source);
            }
            let source = sources
                .entry(sheet_id)
                .or_insert_with(|| Rc::new((h.path.clone(), h.sheet.clone(), h.block.clone())));
            ranks.push(Rank::new(&h, &a["sort"], source.clone()));
            count += 1;
            continue;
        }
        if stream {
            if op == "ids" && a["selection"].is_null() {
                result_ids.push(h.id.into());
            } else if selection.includes(&mut h) {
                if op == "ids" {
                    result_ids.push(h.id.into());
                } else {
                    if h.projection.is_empty() {
                        return Err("请至少选择一列".into());
                    }
                    let projection = h.projection.clone();
                    project(&mut h, &projection)?;
                    if let Some(visit) = visitor.as_mut() {
                        visit(h)?;
                    } else {
                        summary.ingest(&h);
                    }
                }
            }
            continue;
        }
        if !display
            && !special
            && !yes(&a["selection"]["all"])
            && !a["selection"]["ids"].is_null()
            && list(&a["selection"]["ranges"]).is_empty()
            && !selection.ids.contains(&h.id)
        {
            continue;
        }
        if !materialize {
            groups.push(&h, by_source);
        }
        if materialize || (count >= offset && hits.len() < limit) {
            if batch.is_some() && (display || special) {
                batch_page.hit(&h)?;
            }
            hits.push(h);
        } else if browsing {
            adjacent = Some((sheet_id, h));
        }
        count += 1;
    }
    if let Some(stats) = profile {
        ensure_current()?;
        return Ok((stats.finish(), vec![]));
    }
    if let Some(options) = choices {
        ensure_current()?;
        return Ok((options.finish(), vec![]));
    }
    if stream {
        ensure_current()?;
        return Ok((
            if op == "ids" {
                Value::Array(result_ids)
            } else {
                summary.render()
            },
            vec![],
        ));
    }
    let mut reply = json!({});
    if let Some(b) = batch.filter(|_| collect_batch) {
        if visit_detail {
            let mut page =
                c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1"))?;
            let visit = visitor.take().ok_or("缺少导出目标")?;
            b.visit_detail(|id, index, word| {
                ensure_current()?;
                let mut rows = page.query([id])?;
                let mut h = read_scoped(rows.next()?.ok_or("明细已更新")?, by_source, visible)?;
                layout.align(&mut h, op)?;
                h.input_row = Some(index);
                h.matched_keywords = vec![word.to_owned()];
                if selection.includes(&mut h) {
                    if h.projection.is_empty() {
                        return Err("请至少选择一列".into());
                    }
                    let projection = h.projection.clone();
                    project(&mut h, &projection)?;
                    visit(h)?;
                }
                Ok(())
            })?;
            return Ok((Value::Null, vec![]));
        }
        let n = b.finish(
            &mut reply,
            &mut hits,
            a,
            detail_page.then_some((offset, limit)),
        )?;
        if detail_page {
            count = n;
            let mut page =
                c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1"))?;
            let mut recheck = batch::Batch::new(a)?;
            for stub in &mut hits {
                ensure_current()?;
                let mut rows = page.query([stub.id])?;
                let mut h = read_scoped(rows.next()?.ok_or("明细已更新")?, by_source, visible)?;
                recheck.accepts(&mut h, a, &pref, 0, false)?;
                layout.align(&mut h, op)?;
                h.input_row = stub.input_row;
                h.matched_keywords = std::mem::take(&mut stub.matched_keywords);
                batch_page.hit(&h)?;
                groups.push(&h, by_source);
                *stub = h;
            }
        }
    }
    if rank_only {
        let desc = yes(&a["sort"]["desc"]);
        ranks.sort_unstable_by(|l, r| l.compare(r, desc));
        ensure_current()?;
        if !display {
            return Ok((
                Value::Array(ranks.into_iter().map(|r| r.id.into()).collect()),
                vec![],
            ));
        }
        // Same read transaction: a concurrent publication cannot swap these row IDs.
        let mut page = c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1"))?;
        let mut recheck = if a["entries"].is_array() {
            Some(batch::Batch::new(a)?)
        } else {
            None
        };
        for item in ranks.into_iter().skip(offset).take(limit) {
            ensure_current()?;
            let mut rows = page.query([item.id])?;
            let mut h = read_scoped(rows.next()?.ok_or("所选行已更新")?, by_source, visible)?;
            if let Some(b) = &mut recheck {
                b.accepts(&mut h, a, &pref, 0, false)?;
                batch_page.hit(&h)?;
            } else if let Some(cell) = &mut linked {
                cell.accepts(&mut h, &pref, a);
            } else {
                q.accepts(&mut h, &pref, a, false);
            }
            hits.push(h);
        }
    } else if sort && !special {
        let desc = yes(&a["sort"]["desc"]);
        let mut indexed: Vec<_> = hits
            .into_iter()
            .map(|h| {
                let source = Rc::new((h.path.clone(), h.sheet.clone(), h.block.clone()));
                (Rank::new(&h, &a["sort"], source), h)
            })
            .collect();
        indexed.sort_unstable_by(|l, r| l.0.compare(&r.0, desc));
        hits = indexed.into_iter().map(|(_, h)| h).collect();
    }
    if !display {
        selection.finish(&mut hits, op, text(&a["kind"]) == "pin")?;
        let out = match op {
            "ids" => json!(hits.iter().map(|h| h.id).collect::<Vec<_>>()),
            "summarize" => {
                for h in &hits {
                    summary.ingest(h)
                }
                summary.render()
            }
            _ => Value::Null,
        };
        ensure_current()?;
        return Ok((out, hits));
    }
    if materialize {
        count = hits.len();
        for h in &hits {
            groups.push(h, by_source);
        }
        hits = hits.into_iter().skip(offset).take(limit).collect();
    }
    if simple_union {
        if let Some((headers, ..)) = groups.groups.first() {
            layout.set_columns(headers);
            // Union alignment can add many empty columns after the first pass.
            let mut aligned_page = batch::Budget::default();
            for h in &mut hits {
                layout.align(h, op)?;
                if a["entries"].is_array() {
                    aligned_page.hit(h)?;
                }
            }
        }
    }
    let warnings=c.query_row("SELECT EXISTS(SELECT 1 FROM workspaces w LEFT JOIN files f ON w.id=f.workspace_id WHERE w.enabled=1 AND (w.state!='online' OR f.state NOT IN ('ok','missing')))",[],|r|r.get::<_,bool>(0))?;
    let total = complete.then_some(count);
    let sheet_counts: Vec<_> = sheet_counts
        .into_iter()
        .flat_map(|(file, counts)| {
            counts
                .into_iter()
                .map(move |(sheet, n)| json!({"fileId":file,"sheet":sheet,"count":n}))
        })
        .collect();
    let response = json!({"supplementCount":supplement_count,"sheetCounts":sheet_counts,"duplicates":layout.duplicates,"items":hits,"total":total,"hasMore":!complete||count>offset.saturating_add(limit),
     "revision":rev,"dbId":db,"queryId":format!("{db}-{rev}-{}",REQUEST.fetch_add(1,Ordering::Relaxed)),
     "groups":groups.render(complete && !detail_page),"suggestions":suggestions,"suggestionCount":n_suggest,
     "warnings":if warnings{vec!["仅在已读取范围内查询，部分来源不可用或正在更新"]}else{vec![]},
     "tookMs":started.elapsed().as_millis()});
    if let Value::Object(fields) = response {
        reply.as_object_mut().unwrap().extend(fields);
    }
    ensure_current()?;
    Ok((reply, vec![]))
}
