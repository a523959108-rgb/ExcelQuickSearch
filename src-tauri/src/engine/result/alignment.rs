//! One selected block on each side, one snapshot, in original Excel row order.
//! Retain only join keys, optional comparison tuples, and target row IDs.
//! Duplicate runs are paged arithmetically.
use super::*;
pub(super) mod checks;
mod report;
use checks::Pick;

pub(super) struct Side {
    pub id: i64,
    pub col: usize,
    pub headers: Vec<String>,
    pub stale: bool,
    pub hidden: Vec<usize>,
}
impl Side {
    pub fn mask(&self, values: &mut [String]) {
        for &i in &self.hidden {
            if let Some(value) = values.get_mut(i) {
                value.clear();
            }
        }
    }
}
fn side(c: &Connection, s: &Value, visible: bool) -> Fallible<Side> {
    let (id, raw, stale): (i64, String, bool) = c
        .query_row(
            "SELECT s.id,s.headers_json,f.state!='ok' OR w.state!='online'
        FROM files f JOIN workspaces w ON w.id=f.workspace_id JOIN file_versions v
        ON v.id=f.active_version_id AND v.file_id=f.id JOIN sheets s ON s.version_id=v.id
        WHERE f.id=?1 AND s.sheet_name=?2 AND s.block_key=?3 AND w.enabled=1
        AND f.state NOT IN ('protected','missing') AND v.state='ready'",
            params![number(&s["fileId"])?, text(&s["sheet"]), text(&s["block"])],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or("所选工作表已失效，请刷新后重选")?;
    let headers: Vec<String> = serde_json::from_str(&raw)?;
    let col = headers
        .iter()
        .position(|h| h == text(&s["column"]))
        .ok_or("比对列不在所选工作表中")?;
    // Column visibility is constant for an indexed Excel block. Cache it for
    // page hydration, where only values_json is normally fetched.
    let mut hidden = vec![];
    if visible {
        let raw: Option<String> = c
            .query_row(
                "SELECT cell_meta_json FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num LIMIT 1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(raw) = raw {
            let meta: Value = serde_json::from_str(&raw)?;
            hidden.extend(
                list(&meta["hiddenCols"])
                    .iter()
                    .filter_map(|v| v.as_u64().map(|i| i as usize))
                    .filter(|i| *i < headers.len()),
            );
        }
    }
    Ok(Side {
        hidden,
        id,
        col,
        headers,
        stale,
    })
}
pub(super) fn is_hidden(meta: &Value, col: usize) -> bool {
    yes(&meta["hidden"])
        || yes(&meta["hiddenSheet"])
        || list(&meta["hiddenCols"])
            .iter()
            .any(|x| x.as_u64() == Some(col as u64))
}

pub(super) fn sides(c: &Connection, a: &Value) -> Fallible<(Side, Side)> {
    let left = side(c, &a["source"], yes(&a["visibleOnly"]))?;
    let right = side(c, &a["target"], yes(&a["visibleOnly"]))?;
    if left.id == right.id {
        return Err("请选择不同的目标表".into());
    }
    if yes(&a["onlineOnly"]) && (left.stale || right.stale) {
        return Err("所选表离线或尚未同步，请先同步后重试".into());
    }
    Ok((left, right))
}

pub(super) fn paging(a: &Value) -> Fallible<(&str, usize, usize)> {
    let filter = text(&a["status"]);
    if checks::value_filter(filter) && list(&a["checks"]).is_empty() {
        return Err("请先选择要核对的字段".into());
    }
    if !matches!(filter, "" | "all" | "none" | "blank" | "many" | "one")
        && !checks::value_filter(filter)
    {
        return Err("未知的比对状态".into());
    }
    let offset = a["offset"].as_u64().unwrap_or(0) as usize;
    let limit = a["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
    Ok((filter, offset, limit))
}

#[derive(Default)]
struct Run {
    code: u32,
    ids: Vec<i64>,
    uses: usize,
}

// Scan only distinct, qualifying targets, across all pages. In particular a
// value on a row excluded by "只看差异" must not keep a column visible.
pub(super) struct Empty<'a> {
    get: rusqlite::Statement<'a>,
    candidates: Vec<usize>,
    any: bool,
    sheet: i64,
}

impl<'a> Empty<'a> {
    pub fn new(c: &'a Connection, right: &Side) -> Fallible<Self> {
        Ok(Self {
            get: c.prepare("SELECT values_json FROM rows WHERE sheet_id=?1 AND id=?2")?,
            candidates: (0..right.headers.len())
                .filter(|i| !right.hidden.contains(i))
                .collect(),
            any: false,
            sheet: right.id,
        })
    }
    pub fn include(
        &mut self,
        ids: &[i64],
        pick: Pick,
        sets: &[checks::Group],
        task: u64,
    ) -> Fallible<()> {
        for i in 0..pick.count(ids.len(), sets) {
            if self.candidates.is_empty() {
                break;
            }
            check(task)?;
            self.any = true;
            let id = ids[pick.ordinal(i, sets)];
            let raw: String = self.get.query_row(params![self.sheet, id], |r| r.get(0))?;
            let values: Vec<String> = serde_json::from_str(&raw)?;
            self.candidates.retain(|&col| values[col].trim().is_empty());
        }
        Ok(())
    }
    pub fn finish(self) -> Vec<usize> {
        if self.any {
            self.candidates
        } else {
            vec![]
        }
    }
}

pub(crate) fn preview(c: &Connection, a: &Value) -> Fallible<Value> {
    let task = ticket();
    revision(c, a)?;
    let (left, right) = sides(c, a)?;
    let visible = yes(&a["visibleOnly"]);
    let (first, second, ambiguous) =
        linked::alignment_parts(a, &left.headers[left.col], &right.headers[right.col])?;
    let q = Query::parse(text(&a["query"]))?;
    let filters = SourceFilter::parse(a, None)?;
    let pref = manage::prefs(c)?;
    let mut stmt = c.prepare(&format!(
        "SELECT {FIELDS} FROM active_rows a WHERE a.sheet_id=?1 ORDER BY a.excel_row_num LIMIT 4096"
    ))?;
    // Reuse the exact same source predicates and key parser as both engines.
    // A preview is bounded even for an empty filtered selection.
    let mut examples = |s: &Side, part: linked::Part, primary: bool| -> Fallible<Value> {
        let mut rows = stmt.query([s.id])?;
        let mut samples = vec![];
        let mut scanned = 0;
        while let Some(row) = rows.next()? {
            check(task)?;
            scanned += 1;
            let mut h = read_scoped(row, true, visible)?;
            if (visible && is_hidden(&h.meta, s.col))
                || (primary
                    && (!filters.iter().all(|f| f.accepts(&h, &pref, a))
                        || !q.accepts(&mut h, &pref, a, false)))
            {
                continue;
            }
            let raw = &h.values[s.col];
            if raw.trim().is_empty() {
                continue;
            }
            let key = part.key(raw);
            let shorten = |s: &str| s.chars().take(120).collect::<String>();
            samples.push(json!({"row":h.row,"raw":shorten(raw),"key":shorten(&key)}));
            if samples.len() >= 3 {
                break;
            }
        }
        Ok(json!({"rule":part.label(),"samples":samples,"limited":scanned>=4096}))
    };
    Ok(
        json!({"requiresMode":ambiguous,"source":examples(&left,first,true)?,"target":examples(&right,second,false)?}),
    )
}

pub(crate) fn align(c: &Connection, a: &Value) -> Fallible<Value> {
    stream(c, a, None, 0).map(|(page, _)| page)
}

/// Count the entire filtered join, materializing only the requested prefix.
/// The prefix limit is internal and independent of the on-screen page.
pub(crate) fn visit(
    c: &Connection,
    a: &Value,
    limit: usize,
    visitor: &mut dyn FnMut(Hit) -> Res<()>,
) -> Fallible<usize> {
    if !a["dbId"].is_string() || !a["revision"].is_i64() {
        return Err("请先完成批量比对".into());
    }
    stream(c, a, Some(visitor), limit).map(|(_, total)| total)
}

fn stream(
    c: &Connection,
    a: &Value,
    visitor: Option<&mut dyn FnMut(Hit) -> Res<()>>,
    export_limit: usize,
) -> Fallible<(Value, usize)> {
    let task = ticket();
    let (_, revision) = revision(c, a)?;
    let (left, right) = sides(c, a)?;
    let visible = yes(&a["visibleOnly"]);
    let (filter, offset, limit) = paging(a)?;
    let fields = checks::Fields::parse(a, &left, &right)?;
    let by_value = checks::value_filter(filter);
    let mut groups = checks::Groups::default();
    let mut summary = checks::Summary::default();
    let mut export = visitor
        .map(|emit| report::Export::new(a, &left, &right, emit))
        .transpose()?;
    let (offset, end) = if export.is_some() {
        (0, export_limit)
    } else {
        (offset, offset.saturating_add(limit))
    };
    let q = Query::parse(text(&a["query"]))?;
    let filters = SourceFilter::parse(a, None)?;
    let pref = manage::prefs(c)?;
    let (source_key, target_key) =
        linked::alignment_keys(a, &left.headers[left.col], &right.headers[right.col])?;
    let mut index: HashMap<String, Run> = HashMap::new();
    let mut bytes = 0usize;
    let mut target = c.prepare(
        "SELECT id,CASE WHEN ?4 THEN values_json ELSE json_extract(values_json,?2) END,
        CASE WHEN ?3 THEN cell_meta_json END FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num",
    )?;
    let mut data = target.query(params![
        right.id,
        format!("$[{}]", right.col),
        visible,
        fields.enabled()
    ])?;
    while let Some(r) = data.next()? {
        check(task)?;
        if visible && is_hidden(&serde_json::from_str(&r.get::<_, String>(2)?)?, right.col) {
            continue;
        }
        let raw = r.get_ref(1)?.as_str()?;
        let (key, values) = if fields.enabled() {
            let row: Vec<String> = serde_json::from_str(raw)?;
            (
                target_key(&row[right.col]),
                checks::token(&row, &fields.right),
            )
        } else {
            (target_key(raw), vec![])
        };
        if key.is_empty() {
            continue;
        }
        let n = key.len();
        let code = index.len() as u32;
        let run = index.entry(key).or_insert_with(|| Run {
            code,
            ..Run::default()
        });
        bytes += if run.ids.is_empty() { n + 120 } else { 16 };
        groups.add(run.code, values, run.ids.len() as u32, &mut bytes);
        if bytes > 160 * 1024 * 1024 {
            return Err("比对键或核对字段占用过多，请减少核对字段或拆分目标表".into());
        }
        run.ids.push(r.get(0)?);
    }
    let mut source = c.prepare(&format!(
        "SELECT {FIELDS} FROM active_rows a WHERE a.sheet_id=?1 ORDER BY a.excel_row_num"
    ))?;
    let mut get =
        c.prepare("SELECT excel_row_num,values_json FROM rows WHERE sheet_id=?1 AND id=?2")?;
    let mut items = vec![];
    let (mut total, mut one, mut many, mut none, mut blank) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut rows = source.query([left.id])?;
    let mut reply_bytes = 0usize;
    let unique = yes(&a["uniqueTargets"]);
    let (mut details, mut distinct) = (0usize, 0usize);
    let mut empty = (export.is_none() && yes(&a["hideEmpty"]))
        .then(|| Empty::new(c, &right))
        .transpose()?;
    while let Some(r) = rows.next()? {
        check(task)?;
        let mut h = read_scoped(r, true, visible)?;
        if (visible && is_hidden(&h.meta, left.col))
            || !filters.iter().all(|f| f.accepts(&h, &pref, a))
            || !q.accepts(&mut h, &pref, a, false)
        {
            continue;
        }
        let key = source_key(&h.values[left.col]);
        let run = index.get_mut(&key);
        let n = run.as_ref().map_or(0, |e| e.ids.len());
        let status = match n {
            0 if key.is_empty() => {
                blank += 1;
                "blank"
            }
            0 => {
                none += 1;
                "none"
            }
            1 => {
                one += 1;
                "one"
            }
            _ => {
                many += 1;
                "many"
            }
        };
        let (ids, pick): (&[i64], Pick) = if let Some(run) = run {
            run.uses += 1;
            let first = run.uses == 1;
            let (all, new) = if fields.enabled() {
                let equal = groups.find(run.code, checks::token(&h.values, &fields.left));
                summary.select(filter, run.code, first, n, equal, &groups.sets)
            } else {
                (Pick::All, if first { Pick::All } else { Pick::None })
            };
            if !by_value && !matches!(filter, "" | "all") && filter != status {
                continue;
            }
            details += all.count(n, &groups.sets);
            distinct += new.count(n, &groups.sets);
            if let Some(empty) = &mut empty {
                empty.include(&run.ids, new, &groups.sets, task)?;
            }
            (&run.ids, if unique { new } else { all })
        } else if unique || (!matches!(filter, "" | "all") && filter != status) {
            continue;
        } else {
            (&[], Pick::All)
        };
        let start = total;
        total += pick.count(n.max(1), &groups.sets);
        for pos in start.max(offset)..total.min(end) {
            check(task)?;
            let seq = pick.ordinal(pos - start, &groups.sets);
            let (row, mut values) = if let Some(id) = ids.get(seq) {
                let (rn, raw): (u32, String) =
                    get.query_row(params![right.id, id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                if export.is_none() {
                    reply_bytes += raw.len();
                }
                (Some(rn), serde_json::from_str::<Vec<String>>(&raw)?)
            } else {
                (None, vec![])
            };
            right.mask(&mut values);
            if let Some(export) = &mut export {
                export.push(&h, row, &values, status, &fields)?;
                continue;
            }
            reply_bytes += h.values.iter().map(String::len).sum::<usize>();
            if reply_bytes > 12 * 1024 * 1024 {
                return Err("本页长文本过多，请减少每页行数".into());
            }
            let mut item = json!({"left":h.values,"sourceRow":h.row,"right":values,"targetRow":row,
                "status":status,"ordinal":seq+1,"count":n});
            fields.annotate(&mut item, &h.values, &values);
            items.push(item);
        }
    }
    if export.is_some() {
        if a["expectedRows"]
            .as_u64()
            .is_some_and(|n| n != total as u64)
        {
            return Err("比对结果已变化，请重新比对后导出".into());
        }
        return Ok((Value::Null, total));
    }
    // Only materialize source multiplicities for this page. Each matched
    // run is counted across the entire filtered master, even on page one.
    for item in &mut items {
        let key = source_key(text(&item["left"][left.col]));
        item["sourceCount"] = index.get(&key).map_or(0, |entry| entry.uses).into();
        item["key"] = key.into();
    }
    let empty: Vec<_> = empty
        .into_iter()
        .flat_map(Empty::finish)
        .chain(right.hidden.iter().copied())
        .map(|i| &right.headers[i])
        .collect();
    let mut result = json!({"items":items,"total":total,"details":details,"distinct":distinct,"one":one,"many":many,"none":none,"blank":blank,"empty":empty,
        "revision":revision,"stale":left.stale||right.stale});
    if fields.enabled() {
        summary.write(&mut result);
    }
    Ok((result, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn align_preserves_left_and_duplicate_rows_across_pages() -> Res<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let root = dir.path().join("来源");
        fs::create_dir(&root).map_err(err)?;
        let db = dir.path().join("app.db");
        fs::write(root.join("A.csv"),"机会点编码,分区,项目\nＯＰ-１,北区,甲\nOP-2,北区,乙\nOP-1,南区,丙\n,北区,丁\nOP-3,北区,戊\n").map_err(err)?;
        fs::write(root.join("B.csv"),"机会点编/名称,明细,零,空\nop-1 / 甲,1,,\nOP-1/乙,2,,\n,3,,\nOP-3,4,0,\nOP-4,5,1,备注\n").map_err(err)?;
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let cat = command(&db, "catalog", json!({}))?;
        let side = |file: &str| {
            list(&cat)
                .iter()
                .find(|s| text(&s["file"]) == file)
                .unwrap()
                .clone()
        };
        let mut a = json!({"source":side("A.csv"),"target":side("B.csv"),"hideEmpty":true,
            "sourceFilters":[{"column":"分区","values":["北区"]}],"limit":1});
        a["source"]["column"] = "机会点编码".into();
        a["target"]["column"] = "机会点编/名称".into();
        let page = |a: &Value| command(&db, "align", a.clone());
        let first = page(&a)?;
        assert_eq!(first["empty"], json!(["空"]));
        assert_eq!(first["total"], 5);
        for k in ["one", "many", "blank", "none"] {
            assert_eq!(first[k], 1);
        }
        assert_eq!(first["items"][0]["targetRow"], 2);
        a["offset"] = 1.into();
        a["limit"] = 50.into();
        let next = page(&a)?;
        let data = &next["items"];
        assert_eq!(data[0]["sourceRow"], 2);
        assert_eq!(data[0]["ordinal"], 2);
        assert_eq!(data[0]["targetRow"], 3);
        assert_eq!(data[1]["status"], "none");
        assert_eq!(data[2]["status"], "blank");
        assert_eq!(data[3]["sourceRow"], 6);
        a["status"] = "many".into();
        a["offset"] = 0.into();
        a["sourceFilters"] = Value::Null;
        assert_eq!(page(&a)?["total"], 4);
        a["query"] = "丙".into();
        assert_eq!(page(&a)?["total"], 2);
        a["target"] = a["source"].clone();
        assert!(page(&a).is_err());
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod field_tests;
