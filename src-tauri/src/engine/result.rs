//! Version-bound results. Indexes select candidate rows. Cell-level checks precede pagination.
mod layout;
mod linked;
mod source_filter;
use super::*;
pub(super) use linked::linked_targets;
use source_filter::{Choices, SourceFilter};
use std::cmp::Ordering as Cmp;
use std::rc::Rc;
use std::time::Instant;
static REQUEST: AtomicU64 = AtomicU64::new(1);

const FIELDS:&str="a.row_id,a.file_path,a.file_name,a.sheet_name,a.block_key,a.excel_row_num,a.first_column_num,a.headers_json,
 a.values_json,a.cell_meta_json,a.schema_hash,a.file_id,a.workspace_id,a.file_state,a.workspace_state,a.key_columns_json,
 EXISTS(SELECT 1 FROM snapshots p WHERE p.kind='pin' AND p.path_key=a.path_key AND p.sheet_name=a.sheet_name AND p.block_key=a.block_key
 AND p.excel_row_num=a.excel_row_num AND p.row_digest=a.row_digest AND p.schema_hash=a.schema_hash),a.sheet_id";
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
fn read(row: &rusqlite::Row<'_>, by_source: bool) -> Fallible<Hit> {
    let get = |i: usize| row.get::<_, String>(i);
    let meta: Value = serde_json::from_str(&get(9)?)?;
    let schema = get(10)?;
    let file_id = row.get(11)?;
    let sheet = get(3)?;
    let block = get(4)?;
    let state = if get(14)? != "online" {
        "offline".to_owned()
    } else {
        get(13)?
    };
    let headers: Vec<String> = serde_json::from_str(&get(7)?)?;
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
        values: serde_json::from_str(&get(8)?)?,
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
        key_columns: serde_json::from_str(&get(15)?)?,
        pinned: row.get(16)?,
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
    value: String,
    numeric: Option<f64>,
    source: Source,
    row: u32,
    id: i64,
}
impl Rank {
    fn new(h: &Hit, sort: &Value, source: Source) -> Self {
        let value = value(h, text(&sort["column"])).trim().to_string();
        let numeric = if matches!(text(&sort["type"]), "date" | "text") {
            None
        } else {
            value
                .replace(',', "")
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
        };
        Self {
            value,
            numeric,
            source,
            row: h.row,
            id: h.id,
        }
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
        by_field.then_with(|| {
            (&self.source, self.row, self.id).cmp(&(&other.source, other.row, other.id))
        })
    }
}

type GroupInfo = (Vec<String>, Vec<bool>, usize, String, String);
#[derive(Default)]
struct Groups {
    index: HashMap<String, usize>,
    groups: Vec<GroupInfo>,
    union_indices: HashMap<String, Vec<usize>>,
}
impl Groups {
    fn push(&mut self, h: &Hit, source: bool) {
        let i = match self.index.get(&h.group) {
            Some(i) => *i,
            None => {
                let i = self.groups.len();
                self.index.insert(h.group.clone(), i);
                let title = if h.group == "union" {
                    "全部合并".into()
                } else if source {
                    format!("{} · {} · {}", h.file, h.sheet, h.block)
                } else {
                    h.sheet.clone()
                };
                self.groups.push((
                    h.headers.clone(),
                    vec![true; h.headers.len()],
                    0,
                    title,
                    h.group.clone(),
                ));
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
        *n += 1;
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
            if rectangles {
                let union = &unions[&h.group];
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
    run_with(c, a, op, None)
}

pub(super) fn run_with(
    c: &Connection,
    a: &Value,
    op: &str,
    mut visitor: Option<&mut dyn FnMut(Hit) -> Res<()>>,
) -> Fallible<(Value, Vec<Hit>)> {
    let started = Instant::now();
    let task = ticket();
    let (db, rev) = revision(c, a)?;
    let pref = manage::prefs(c)?;
    let mut choices = (op == "lookup_values")
        .then(|| Choices::new(a))
        .transpose()?;
    let filters = SourceFilter::parse(a, choices.as_ref().map(|v| v.column))?;
    let linked = linked::LinkedCell::parse(a)?;
    let mut batch = if a["entries"].is_array() {
        Some(batch::Batch::new(a)?)
    } else {
        None
    };
    let q = Query::parse(if batch.is_some() || linked.is_some() {
        ""
    } else {
        text(&a["query"])
    })?;
    let extended = batch.is_none() && linked.is_none() && !list(&a["enhancements"]).is_empty();
    let by_source = text(&a["groupBy"]) == "sheet";
    let mut layout = layout::Layout::new(a)?;
    let display = matches!(op, "search" | "batch");
    let special = matches!(text(&a["part"]), "main" | "detail");
    let simple_union =
        layout.union && !special && !layout.needs_order() && (display || op == "ids");
    let planned = layout.needs_order() || (layout.union && !simple_union);
    let sort = !planned && !text(&a["sort"]["column"]).is_empty();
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
    let materialize = !rank_only && !detail_page && (sort || !display || special);
    let mut sources = HashMap::<i64, Source>::new();
    let mut ranks = vec![];
    let mut selection = Selection::new(a);
    let mut summary = Summary::default();
    let mut result_ids = Vec::new();
    let offset = a["offset"].as_u64().unwrap_or_default() as usize;
    let limit = a["limit"].as_u64().unwrap_or(200).clamp(1, 1000) as usize;
    let mut grams = if let Some(cell) = &linked {
        cell.fts(c, &a["sheetScope"])?
    } else if extended || yes(&a["searchFormulas"]) {
        None
    } else if let Some(b) = &batch {
        b.fts()
    } else {
        q.fts()
    };
    if grams.is_some()
        && c.query_row(
            "SELECT EXISTS(SELECT 1 FROM file_versions WHERE state='ready' AND rules_revision<2)",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        grams = None
    }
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
    let source = if !fts {
        format!("{view} a")
    } else {
        format!("rows_fts CROSS JOIN {view} a ON rows_fts.rowid=a.row_id")
    };
    if !a["fileId"].is_null() && number(&a["fileId"])? != 0 {
        restrictions.push(format!("a.file_id={}", number(&a["fileId"])?))
    }
    if !a["workspaceId"].is_null() && number(&a["workspaceId"])? != 0 {
        restrictions.push(format!("a.workspace_id={}", number(&a["workspaceId"])?))
    }
    if !text(&a["sheet"]).is_empty()
        && !text(&a["block"]).is_empty()
        && a["fileId"].as_i64().is_some_and(|n| n > 0)
    {
        restrictions.push("a.sheet_id IN (SELECT s.id FROM files f JOIN sheets s ON s.version_id=f.active_version_id WHERE f.id=? AND s.sheet_name=? AND s.block_key=?)".into());
        params.extend([
            number(&a["fileId"])?.to_string(),
            text(&a["sheet"]).to_owned(),
            text(&a["block"]).to_owned(),
        ]);
    }
    if let Some(cell) = &linked {
        cell.restrict(c, &a["sheetScope"], &mut restrictions, &mut params)?;
    }
    // Resolve file and sheet as a pair. Equal names in different workbooks
    // are distinct even when several files are being searched at once.
    if !list(&a["sheetScope"]).is_empty() {
        restrictions.push("a.sheet_id IN (SELECT s.id FROM json_each(?) j JOIN files f ON f.id=json_extract(j.value,'$.fileId') JOIN sheets s ON s.version_id=f.active_version_id AND s.sheet_name=json_extract(j.value,'$.sheet'))".into());
        params.push(a["sheetScope"].to_string());
    }
    let group = text(&a["group"]);
    if !planned && !layout.union && !group.is_empty() {
        if by_source {
            let parts: Value = serde_json::from_str(group)?;
            restrictions.push("a.sheet_id IN (SELECT s.id FROM files f JOIN sheets s ON s.version_id=f.active_version_id WHERE f.id=? AND s.sheet_name=? AND s.block_key=?)".into());
            params.extend([
                number(&parts[0])?.to_string(),
                text(&parts[1]).to_owned(),
                text(&parts[2]).to_owned(),
            ]);
        } else {
            restrictions.push("a.sheet_id IN (SELECT id FROM sheets WHERE schema_hash=?)".into());
            params.push(group.to_owned());
        }
    }
    let ids = list(&a["selection"]["ids"]);
    if !planned
        && !display
        && batch.is_none()
        && !yes(&a["selection"]["all"])
        && list(&a["selection"]["ranges"]).is_empty()
        && !ids.is_empty()
        && ids.len() < 1001
    {
        let numbers = ids
            .iter()
            .map(|n| number(n).map(|n| n.to_string()))
            .collect::<Fallible<Vec<_>>>()?;
        restrictions.push(format!("a.row_id IN ({})", numbers.join(",")));
    }
    let order = if !fts { "a.row_id" } else { "rows_fts.rowid" };
    let mut sql = format!("SELECT {FIELDS} FROM {source}");
    if !restrictions.is_empty() {
        sql.push_str(&format!(" WHERE {}", restrictions.join(" AND ")))
    }
    sql.push_str(&format!(" ORDER BY {order}"));
    let mut stmt = c.prepare(&sql)?;
    let mut rows = stmt.query(rusqlite::params_from_iter(&params))?;
    let mut groups = Groups::default();
    let mut sheet_counts = BTreeMap::<i64, BTreeMap<String, usize>>::new();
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
    loop {
        check(task)?;
        let (mut h, sheet_id): (Hit, i64) = if let Some(ref mut ids) = ordered {
            let Some(id) = Iterator::next(ids) else { break };
            let mut fetch = lookup.as_mut().ok_or("检索上下文已失效")?.query([id])?;
            let row = fetch.next()?.ok_or("所选行已更新")?;
            let mut h = read(row, by_source)?;
            if display || op == "select" {
                layout.compare(&mut h);
            }
            (h, row.get(17)?)
        } else if let Some(row) = rows.next()? {
            (read(row, by_source)?, row.get(17)?)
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
            if !list(&a["filters"]).iter().all(|r| {
                if !text(&r["group"]).is_empty() && text(&r["group"]) != h.group {
                    return true;
                }
                let val = query::fold(value(&h, text(&r["column"])));
                let filter = query::fold(text(&r["value"]));
                if yes(&r["exact"]) {
                    val.trim() == filter.trim()
                } else {
                    val.contains(&filter)
                }
            }) {
                continue;
            }
        }
        if let Some(b) = &mut batch {
            let reference = if detail_page { h.id as usize } else { count };
            if !b.accepts(&mut h, a, &pref, reference) || (!gathering && (detail_page || only_main))
            {
                continue;
            }
        } else if let Some(cell) = &linked {
            if !cell.accepts(&mut h, &pref, a) {
                continue;
            }
        } else if !q.accepts(&mut h, &pref, a, false) {
            h.matched_columns.clear();
            h.reasons.clear();
            if !extended || !q.accepts(&mut h, &pref, a, true) {
                continue;
            }
            if ordered.is_none()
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
            layout.collect(&h, sheet_id, &a["sort"]);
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
            let counts = sheet_counts.entry(h.file_id).or_default();
            if let Some(n) = counts.get_mut(&h.sheet) {
                *n += 1;
            } else {
                counts.insert(h.sheet.clone(), 1);
            }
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
            hits.push(h);
        }
        count += 1;
    }
    if let Some(options) = choices {
        check(task)?;
        return Ok((options.finish(), vec![]));
    }
    if stream {
        check(task)?;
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
    if let Some(b) = batch {
        if visit_detail {
            let mut page =
                c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1"))?;
            let visit = visitor.take().ok_or("缺少导出目标")?;
            b.visit_detail(a, |id, index, word| {
                check(task)?;
                let mut rows = page.query([id])?;
                let mut h = read(rows.next()?.ok_or("明细已更新")?, by_source)?;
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
        );
        if detail_page {
            count = n;
            let mut page =
                c.prepare(&format!("SELECT {FIELDS} FROM {view} a WHERE a.row_id=?1"))?;
            let mut recheck = batch::Batch::new(a)?;
            for stub in &mut hits {
                check(task)?;
                let mut rows = page.query([stub.id])?;
                let mut h = read(rows.next()?.ok_or("明细已更新")?, by_source)?;
                recheck.accepts(&mut h, a, &pref, 0);
                layout.align(&mut h, op)?;
                h.input_row = stub.input_row;
                h.matched_keywords = std::mem::take(&mut stub.matched_keywords);
                groups.push(&h, by_source);
                *stub = h;
            }
        }
    }
    if rank_only {
        let desc = yes(&a["sort"]["desc"]);
        ranks.sort_unstable_by(|l, r| l.compare(r, desc));
        check(task)?;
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
            check(task)?;
            let mut rows = page.query([item.id])?;
            let mut h = read(rows.next()?.ok_or("所选行已更新")?, by_source)?;
            if let Some(b) = &mut recheck {
                b.accepts(&mut h, a, &pref, 0);
            } else if let Some(cell) = &linked {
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
        check(task)?;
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
            for h in &mut hits {
                layout.align(h, op)?;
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
    let response = json!({"sheetCounts":sheet_counts,"duplicates":layout.duplicates,"items":hits,"total":total,"hasMore":!complete||count>offset.saturating_add(limit),
     "revision":rev,"dbId":db,"queryId":format!("{db}-{rev}-{}",REQUEST.fetch_add(1,Ordering::Relaxed)),
     "groups":groups.render(complete && !detail_page),"suggestions":suggestions,"suggestionCount":n_suggest,
     "warnings":if warnings{vec!["仅在已读取范围内查询，部分来源不可用或正在更新"]}else{vec![]},
     "tookMs":started.elapsed().as_millis()});
    reply
        .as_object_mut()
        .unwrap()
        .extend(response.as_object().unwrap().clone());
    check(task)?;
    Ok((reply, vec![]))
}
