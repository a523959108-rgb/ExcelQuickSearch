//! One selected block on each side, one snapshot, in original Excel row order.
//! Retain only join keys, optional comparison tuples, and physical row numbers.
//! Duplicate runs are paged arithmetically.
use super::*;
pub(super) mod checks;
pub(super) mod partition;
pub(super) mod projection;
mod report;
pub(super) mod stream;
use checks::Pick;

pub(super) struct Side {
    pub id: i64,
    pub max_rows: usize,
    pub split: bool,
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
    let (id, raw, stale, max_rows, split): (i64, String, bool, usize, bool) = c
        .query_row(
            "SELECT s.id,s.headers_json,f.state!='ok' OR w.state!='online',
        s.last_row_num-s.header_row_num-s.header_depth+1,w.path_key GLOB 'eqs:split:*'
        FROM files f JOIN workspaces w ON w.id=f.workspace_id JOIN file_versions v
        ON v.id=f.active_version_id AND v.file_id=f.id JOIN sheets s ON s.version_id=v.id
        WHERE f.id=?1 AND s.sheet_name=?2 AND s.block_key=?3 AND w.enabled=1
        AND f.state NOT IN ('protected','missing') AND v.state='ready'",
            params![number(&s["fileId"])?, text(&s["sheet"]), text(&s["block"])],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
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
        max_rows,
        split,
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

// Keep the slack in large duplicate runs below 25% and charge allocated
// capacity, including the first allocation for a one-row key or tuple.
pub(super) fn push_position(values: &mut Vec<u32>, row: u32, cost: &mut usize) {
    let cap = values.capacity();
    if values.len() == cap {
        values.reserve_exact((cap / 4).max(4));
        *cost += (values.capacity() - cap) * size_of::<u32>();
    }
    values.push(row);
}

// Scan only distinct, qualifying targets, across all pages. In particular a
// value on a row excluded by "只看差异" must not keep a column visible.
pub(super) struct Empty<'a> {
    get: rusqlite::Statement<'a>,
    candidates: Vec<usize>,
    known: Vec<usize>,
    split_width: Option<usize>,
    sparse: Option<projection::Projection>,
    any: bool,
    sheet: i64,
}

impl<'a> Empty<'a> {
    pub fn new(c: &'a Connection, right: &Side) -> Fallible<Self> {
        // A globally empty split column is also empty on every non-empty
        // filtered subset. Positive witnesses still require a qualifying row.
        let mut known = vec![];
        if right.split {
            let fingerprint: Option<String> = c.query_row(
                "SELECT v.fingerprint FROM file_versions v JOIN sheets s ON s.version_id=v.id WHERE s.id=?1",
                [right.id], |r| r.get(0)
            )?;
            if let Some(bits) = fingerprint
                .as_deref()
                .and_then(super::split_columns)
                .filter(|b| {
                    b.len() == right.headers.len() && b.bytes().all(|v| matches!(v, b'0' | b'1'))
                })
            {
                known.extend(
                    bits.bytes()
                        .enumerate()
                        .filter_map(|(i, b)| (b == b'0').then_some(i)),
                );
            }
        }
        Ok(Self {
            get: c
                .prepare("SELECT values_json FROM rows WHERE sheet_id=?1 AND excel_row_num=?2")?,
            candidates: (0..right.headers.len())
                .filter(|i| !right.hidden.contains(i) && known.binary_search(i).is_err())
                .collect(),
            known,
            split_width: right.split.then_some(right.headers.len()),
            sparse: None,
            any: false,
            sheet: right.id,
        })
    }
    pub fn include(
        &mut self,
        ids: &[u32],
        pick: Pick,
        sets: &[checks::Group],
        task: u64,
    ) -> Fallible<()> {
        for i in 0..pick.count(ids.len(), sets) {
            if self.candidates.is_empty() {
                break;
            }
            check(task)?;
            self.observe(ids[pick.ordinal(i, sets)])?;
        }
        Ok(())
    }
    fn observe(&mut self, row: u32) -> Fallible<()> {
        if !self.candidates.is_empty() {
            self.any = true;
            let mut rows = self.get.query(params![self.sheet, row])?;
            let raw = rows
                .next()?
                .ok_or("比对行已不存在，请重新比对")?
                .get_ref(0)?
                .as_bytes()?;
            let n = self.candidates.len();
            if let Some(width) = self.split_width.filter(|_| n <= 8) {
                // After a few qualifying rows, only sparse fields tend to
                // remain. Reuse a narrow projection until a witness arrives.
                let projection = self.sparse.get_or_insert_with(|| {
                    projection::Projection::new(self.candidates[0], &self.candidates[1..], width)
                });
                let (first, rest) = projection.read(raw, &|s| s.trim().is_empty())?;
                let mut blank = std::iter::once(first).chain(rest.iter().map(String::is_empty));
                self.candidates.retain(|_| blank.next() == Some(true));
                if n != self.candidates.len() {
                    self.sparse = None;
                }
            } else {
                let values: Vec<String> = serde_json::from_slice(raw)?;
                if self.candidates.last().is_some_and(|&i| i >= values.len()) {
                    return Err("比对列与索引数据不一致，请重新索引".into());
                }
                self.candidates.retain(|&col| values[col].trim().is_empty());
            }
        }
        Ok(())
    }
    pub fn finish(mut self) -> Vec<usize> {
        if self.any {
            self.candidates.extend(self.known);
            self.candidates.sort_unstable();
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
    accelerated::standalone(c, a, None, 0).map(|(page, _)| page)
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
    accelerated::standalone(c, a, Some(visitor), limit).map(|(_, total)| total)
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

#[cfg(test)]
mod stream_tests;
