//! Match all unique nonblank terms at once. Input positions remain independent of source row IDs.
use super::*;
use aho_corasick::AhoCorasick;

// Bound the three independent sources of fan-out: per-key matches, per-position
// output (including duplicates and blanks), and materialized detail rows.
// Charge before cloning and include empty cells, which also allocate a slot.
const MAX_BYTES: usize = 32 * 1024 * 1024;
const LIMIT: &str = "批量结果数据量过大，请减少回填列、缩小查询范围或拆批后重试";

#[derive(Default)]
pub(super) struct Budget(usize);

fn size(fields: &[String]) -> usize {
    std::mem::size_of_val(fields) + fields.iter().map(String::len).sum::<usize>()
}

impl Budget {
    fn charge(&mut self, bytes: usize) -> Fallible<()> {
        self.0 = self.0.saturating_add(bytes);
        if self.0 > MAX_BYTES {
            return Err(LIMIT.into());
        }
        Ok(())
    }

    pub fn hit(&mut self, h: &Hit) -> Fallible<()> {
        self.charge(
            std::mem::size_of::<Hit>()
                + size(&h.headers)
                + size(&h.values)
                + size(&h.types)
                + size(&h.matched_keywords)
                + size(&h.matched_columns),
        )
    }
}

pub(super) struct Batch {
    keys: HashMap<String, usize>,
    original: Vec<String>,
    inputs: Vec<String>,
    positions: Vec<Option<usize>>,
    counts: Vec<usize>,
    outputs: Vec<Vec<String>>,
    matched: Vec<Vec<String>>,
    notes: Vec<Vec<String>>,
    field: String,
    returns: Vec<String>,
    matcher: Option<AhoCorasick>,
    // Per-pattern stamps avoid storing every substring occurrence in a long cell.
    seen: Vec<usize>,
    cell_stamp: usize,
    selected_inputs: Option<HashSet<usize>>,
    needed: Vec<bool>,
    budget: Budget,
    detail: Option<Vec<Vec<usize>>>,
}
impl Batch {
    pub fn new(a: &Value) -> Fallible<Self> {
        // Check text before constructing the substring automaton or copying input.
        if list(&a["entries"])
            .iter()
            .map(|v| text(v).len())
            .sum::<usize>()
            > 4 * 1024 * 1024
        {
            return Err("批量关键词超过 4 MiB，请拆批后重试".into());
        }
        let inputs = strings(&a["entries"]);
        let mut keys = HashMap::new();
        let mut original = vec![];
        let mut positions = vec![];
        if inputs.iter().filter(|s| !s.trim().is_empty()).count() > 2000 {
            return Err("单次最多 2,000 项，请拆成多批".into());
        }
        if inputs.len() > 10_000 {
            return Err("含空行最多 10,000 行，请检查是否粘贴了整列或拆批".into());
        }
        let selected_inputs = if a["inputRows"].is_null() {
            None
        } else {
            let rows = list(&a["inputRows"]);
            if rows.is_empty() || !matches!(text(&a["part"]), "main" | "detail") {
                return Err("未指定有效的回填行，请重新选择".into());
            }
            let mut selected = HashSet::new();
            for row in rows {
                let n = row.as_u64().unwrap_or_default() as usize;
                if n == 0 || n > inputs.len() {
                    return Err("原序号已失效，请重新选择".into());
                }
                selected.insert(n);
            }
            Some(selected)
        };
        for raw in &inputs {
            let key = query::fold(raw.trim());
            if key.is_empty() {
                positions.push(None);
                continue;
            }
            let i = *keys.entry(key).or_insert_with(|| {
                original.push(raw.trim().to_owned());
                original.len() - 1
            });
            positions.push(Some(i));
        }
        let n = original.len();
        if n == 0 {
            return Err("请输入至少一个有效关键词".into());
        }
        let matcher = if text(&a["matchMode"]) == "exact"
            || (a["matchMode"].is_null() && text(&a["mode"]) == "reconcile")
        {
            None
        } else {
            Some(AhoCorasick::new(original.iter().map(|s| query::fold(s)))?)
        };
        let reconcile = text(&a["mode"]) == "reconcile";
        let mut field = query::fold(text(&a["columnFilter"]).trim());
        // Keep the existing "=header" syntax. Column strictness is independent of value matching.
        if !field.is_empty()
            && !field.starts_with('=')
            && a["columnExact"].as_bool().unwrap_or(reconcile)
        {
            field.insert(0, '=');
        }
        let returns = strings(&a["returnColumns"]);
        let mut names = HashSet::new();
        if returns
            .iter()
            .any(|name| name.trim().is_empty() || !names.insert(query::fold(name)))
        {
            return Err("回填列有空白或重名，请修改".into());
        }
        if reconcile && (field.is_empty() || field == "=" || returns.is_empty()) {
            return Err("请选择匹配列和回填列".into());
        }
        let detail = (text(&a["part"]) == "detail").then(|| vec![Vec::new(); n]);
        let mut needed = vec![selected_inputs.is_none(); n];
        if let Some(rows) = &selected_inputs {
            for &row in rows {
                if let Some(id) = positions[row - 1] {
                    needed[id] = true;
                }
            }
        }
        Ok(Self {
            keys,
            original,
            inputs,
            positions,
            counts: vec![0; n],
            outputs: vec![Vec::new(); n],
            matched: vec![Vec::new(); n],
            notes: vec![Vec::new(); n],
            field,
            returns,
            matcher,
            seen: vec![0; n],
            cell_stamp: 0,
            selected_inputs,
            needed,
            budget: Budget::default(),
            detail,
        })
    }
    pub fn fts(&self, extended_grams: bool) -> Option<String> {
        if self.matcher.is_none() {
            Some(
                self.keys
                    .keys()
                    .map(|s| format!("\"{}\"", query::cell_term(s)))
                    .collect::<Vec<_>>()
                    .join(" OR "),
            )
        } else {
            // Every alternative must have at least one necessary gram. A
            // single short/unindexable input requires the original full scan.
            // Aho-Corasick still checks the complete input within each cell.
            let mut candidates = BTreeMap::new();
            for key in self.keys.keys() {
                candidates.insert(query::terms(key, extended_grams, 3)?, ());
            }
            (!candidates.is_empty()).then(|| {
                candidates
                    .keys()
                    .map(|terms| format!("({terms})"))
                    .collect::<Vec<_>>()
                    .join(" OR ")
            })
        }
    }
    pub fn accepts(
        &mut self,
        h: &mut Hit,
        a: &Value,
        pref: &Value,
        index: usize,
        collect: bool,
    ) -> Fallible<bool> {
        // Profiling, ordering, page hydration and detail requests only need matching.
        let fill = collect && self.detail.is_none() && !self.returns.is_empty();
        let mut ids = vec![];
        let last_row = self.cell_stamp;
        for (i, value) in h.values.iter().enumerate() {
            if !query::allows(h, pref, a, &self.field, i) || value.trim().is_empty() {
                continue;
            }
            let norm = query::fold(value.trim());
            self.cell_stamp += 1;
            let stamp = self.cell_stamp;
            let mut matched = false;
            let mut record = |id: usize| -> Fallible<()> {
                if self.seen[id] == stamp {
                    return Ok(());
                }
                if self.seen[id] <= last_row {
                    ids.push(id);
                }
                self.seen[id] = stamp;
                matched = true;
                if fill && self.needed[id] && !self.matched[id].contains(&h.headers[i]) {
                    self.budget
                        .charge(h.headers[i].len() + std::mem::size_of::<String>())?;
                    self.matched[id].push(h.headers[i].clone());
                }
                Ok(())
            };
            if let Some(m) = &self.matcher {
                for mat in m.find_overlapping_iter(&norm) {
                    record(mat.pattern().as_usize())?;
                }
            } else if let Some(id) = self.keys.get(&norm) {
                record(*id)?;
            }
            if matched {
                h.matched_columns.push(h.headers[i].clone());
            }
        }
        if ids.is_empty() {
            return Ok(false);
        }
        ids.sort_unstable();
        for i in ids {
            h.matched_keywords.push(self.original[i].clone());
            if !collect {
                continue;
            }
            self.counts[i] += 1;
            if !self.needed[i] {
                continue;
            }
            if let Some(detail) = &mut self.detail {
                self.budget.charge(std::mem::size_of::<usize>())?;
                detail[i].push(index);
            }
            if fill && self.counts[i] == 2 {
                // The first row no longer qualifies for unique-value fill.
                self.budget.0 -= size(&self.outputs[i]) + size(&self.notes[i]);
                self.outputs[i] = Vec::new();
                self.notes[i] = Vec::new();
            }
            if fill && self.counts[i] == 1 {
                for name in &self.returns {
                    // Output is always by exact header: never borrow a similarly named column.
                    let key = format!("={}", query::fold(name));
                    let mut matches =
                        (0..h.headers.len()).filter(|&j| query::allows(h, pref, a, &key, j));
                    let (value, issue) = match (matches.next(), matches.next()) {
                        (None, _) => ("", "缺列"),
                        (_, Some(_)) => ("", "重名列"),
                        (Some(j), _) if h.values[j].trim().is_empty() => ("", "空值"),
                        (Some(j), _) => (h.values[j].as_str(), ""),
                    };
                    if !issue.is_empty() {
                        let note = format!("{name}（{issue}）");
                        self.budget
                            .charge(note.len() + std::mem::size_of::<String>())?;
                        self.notes[i].push(note);
                    }
                    self.budget
                        .charge(value.len() + std::mem::size_of::<String>())?;
                    self.outputs[i].push(value.to_owned());
                }
            }
        }
        Ok(true)
    }
    pub fn visit_detail(
        &self,
        mut visit: impl FnMut(i64, usize, &str) -> Fallible<()>,
    ) -> Fallible<()> {
        let table = self.detail.as_ref().ok_or("未生成明细")?;
        let groups = self
            .positions
            .iter()
            .enumerate()
            .filter_map(|(j, p)| {
                let n = j + 1;
                if self
                    .selected_inputs
                    .as_ref()
                    .is_some_and(|set| !set.contains(&n))
                {
                    return None;
                }
                p.map(|i| (n, i))
            })
            .collect::<Vec<_>>();
        if groups.iter().map(|(_, i)| table[*i].len()).sum::<usize>() > 2_000_000 {
            return Err("按序明细超过 200 万行，请拆分关键词或缩小查询范围后分批导出".into());
        }
        for (row, i) in groups {
            for &id in &table[i] {
                visit(id as i64, row, &self.original[i])?;
            }
        }
        Ok(())
    }
    pub fn finish(
        self,
        reply: &mut Value,
        hits: &mut Vec<Hit>,
        a: &Value,
        page: Option<(usize, usize)>,
    ) -> Fallible<usize> {
        let mut budget = Budget::default();
        let mut filtered_detail_count = 0usize;
        let mut detail = vec![];
        let mut main = vec![];
        let mut seen = HashSet::new();
        let mut detail_count = 0usize;
        let only_main = text(&a["part"]) == "main";
        // The exporter keys assignments by header. Keep business labels intact and make
        // metadata unambiguous even if a source has a field named "匹配状态" or "重复输入".
        let mut names: HashSet<_> = self.returns.iter().map(|s| query::fold(s)).collect();
        let mut system = |label: &str| {
            let mut name = label.to_string();
            while !names.insert(query::fold(&name)) {
                name.push_str("_系统");
            }
            name
        };
        let mut headers = ["原序号", "原词", "匹配状态", "命中数"]
            .map(&mut system)
            .to_vec();
        headers.extend(self.returns.iter().cloned());
        headers.extend(["重复输入", "命中字段", "回填说明"].map(system));

        let schema = hash(&json!(headers).to_string());
        // Calculate the full fan-out before allocating any positional JSON rows.
        // The same matched cell may be reused up to 2,000 times.
        if self.detail.is_none() {
            let overhead = if only_main { size(&headers) } else { 0 };
            let empty = self.returns.len() * std::mem::size_of::<Value>();
            for (j, pos) in self.positions.iter().enumerate() {
                if self
                    .selected_inputs
                    .as_ref()
                    .is_some_and(|rows| !rows.contains(&(j + 1)))
                {
                    continue;
                }
                let width = pos.map_or(empty, |i| {
                    let output = if self.counts[i] == 1 {
                        size(&self.outputs[i])
                    } else {
                        empty
                    };
                    output + size(&self.matched[i]) + size(&self.notes[i])
                });
                budget.charge(self.inputs[j].len() + width + overhead)?;
            }
        }
        for (j, pos) in self.positions.iter().enumerate() {
            let row = j + 1;
            let count = pos.map_or(0, |i| self.counts[i]);
            let duplicate = pos.is_some_and(|i| !seen.insert(i));
            detail_count += count;
            if self
                .selected_inputs
                .as_ref()
                .is_some_and(|set| !set.contains(&row))
            {
                continue;
            }
            if let (Some(index), Some(table)) = (pos, &self.detail) {
                let group = &table[*index];
                let segment = if let Some((offset, limit)) = page {
                    // Repeated input keys may fan out to billions of positions. Retain a page of row IDs only.
                    let from = offset
                        .saturating_sub(filtered_detail_count)
                        .min(group.len());
                    let to = offset
                        .saturating_add(limit)
                        .saturating_sub(filtered_detail_count)
                        .min(group.len());
                    &group[from..to]
                } else {
                    group.as_slice()
                };
                filtered_detail_count += group.len();
                for &i in segment {
                    budget.charge(self.original[*index].len())?;
                    let mut hit = if page.is_some() {
                        Hit {
                            id: i as i64,
                            ..Hit::default()
                        }
                    } else {
                        budget.hit(&hits[i])?;
                        hits[i].clone()
                    };
                    hit.input_row = Some(row);
                    hit.matched_keywords = vec![self.original[*index].clone()];
                    detail.push(hit)
                }
            }
            // The parent view already owns the input summary. A detail request
            // must not materialize that summary again, even for an empty page.
            if self.detail.is_some() {
                continue;
            }
            let output = pos
                .filter(|_| count == 1)
                .map(|i| self.outputs[i].clone())
                .unwrap_or_else(|| vec![String::new(); self.returns.len()]);
            let (status, label) = match (pos, count) {
                (None, _) => ("blank", "空行"),
                (_, 0) => ("none", "未命中"),
                (_, 1) => ("one", "唯一命中"),
                _ => ("many", "多条命中"),
            };
            let matched = pos.map(|i| self.matched[i].join("、")).unwrap_or_default();
            let note = match (pos, count) {
                (Some(i), 1) => self.notes[*i].join("、"),
                (_, 2..) => "请核对明细，未自动回填".to_owned(),
                _ => String::new(),
            };
            if only_main {
                let mut values = vec![
                    row.to_string(),
                    self.inputs[j].clone(),
                    label.to_string(),
                    count.to_string(),
                ];
                values.extend(output);
                values.extend([
                    if duplicate { "是" } else { "否" }.to_owned(),
                    matched,
                    note,
                ]);
                detail.push(Hit {
                    id: -(row as i64),
                    row: row as u32,
                    first_col: 1,
                    headers: headers.clone(),
                    types: vec!["text".into(); values.len()],
                    values,
                    input_row: Some(row),
                    group: schema.clone(),
                    schema: schema.clone(),
                    sheet: "回填表".into(),
                    ..Hit::default()
                });
            } else {
                main.push(
                    json!({"inputRow":row,"raw":self.inputs[j],"status":status,"duplicate":duplicate,
                    "count":count,"output":output,"matched":matched,"note":note}),
                );
            }
        }
        if self.detail.is_some() || only_main {
            *hits = detail
        }
        let (matched, unmatched): (Vec<_>, Vec<_>) = self
            .original
            .iter()
            .enumerate()
            .partition(|(i, _)| self.counts[*i] > 0);
        reply["matchedKeywords"] = json!(matched.into_iter().map(|x| x.1).collect::<Vec<_>>());
        reply["unmatchedKeywords"] = json!(unmatched.into_iter().map(|x| x.1).collect::<Vec<_>>());
        reply["inputRows"] = self.inputs.len().into();
        reply["uniqueCount"] = self.keys.len().into();
        reply["detailCount"] = detail_count.into();
        if self.detail.is_none() && !only_main {
            reply["mainHeaders"] = json!(headers);
            reply["main"] = Value::Array(main);
        }
        Ok(filtered_detail_count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_repeated_fill_is_bounded_but_drill_down_and_profile_are_independent() -> Res<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let root = tmp.path().join("输入");
        fs::create_dir(&root).map_err(err)?;
        let note = "中".repeat(30_000);
        fs::write(
            root.join("合同.csv"),
            format!("编码,备注,分区\nX9,{note},北区\nX1,短,南区\n"),
        )
        .map_err(err)?;
        let db = tmp.path().join("test.db");
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let mut a = json!({"entries":vec!["X9";2000],"columnFilter":"编码","mode":"reconcile",
            "returnColumns":["备注"],"groupBy":"union","matchMode":"exact"});
        assert_eq!(command(&db, "batch", a.clone()).unwrap_err(), LIMIT);
        let mut group = a.clone();
        group["itemsOnly"] = true.into();
        group["group"] = "union".into();
        let page = command(&db, "batch", group.clone())?;
        assert!(page.get("main").is_none() && page.get("matchedKeywords").is_none());
        assert_eq!(page["items"][0]["matchedKeywords"], json!(["X9"]));
        assert_eq!(page["total"], 1);
        group["entries"] = json!(["X1", "X1"]);
        group["itemsOnly"] = false.into();
        let normal = command(&db, "batch", group)?;
        assert_eq!(normal["main"][1]["output"], json!(["短"]));
        assert_eq!(normal["main"][1]["duplicate"], true);
        let mut p = a.clone();
        p["column"] = "分区".into();
        p["group"] = "union".into();
        assert_eq!(command(&db, "profile_values", p)?["items"][0]["count"], 1);
        a["part"] = "detail".into();
        a["inputRows"] = json!([2000]);
        let r = command(&db, "batch", a.clone())?;
        assert!(r.get("main").is_none() && r.get("mainHeaders").is_none());
        assert_eq!(r["total"], 1);
        assert_eq!(r["items"][0]["inputRow"], 2000);
        assert_eq!(r["items"][0]["values"][1], note);
        a["offset"] = 1.into();
        let empty = command(&db, "batch", a.clone())?;
        assert_eq!(empty["items"], json!([]));
        assert!(empty.to_string().len() < 4096);
        a["offset"] = 0.into();
        a["part"] = "main".into();
        let rows = selected(&db, a)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].input_row, Some(2000));
        assert_eq!(rows[0].values[4], note);
        assert_eq!(rows[0].values[5], "是");
        Ok(())
    }

    #[test]
    fn blank_slots_and_indexed_detail_keys_are_bounded_separately() -> Fallible<()> {
        let mut entries = vec![""; 10_000];
        entries[0] = "A";
        let args = json!({"entries":entries,"returnColumns":(0..200).map(|i|format!("列{i}")).collect::<Vec<_>>()});
        let b = Batch::new(&args)?;
        assert_eq!(
            b.finish(&mut json!({}), &mut vec![], &args, None)
                .unwrap_err()
                .to_string(),
            LIMIT
        );
        let a =
            json!({"entries":["A","B","A"],"part":"detail","inputRows":[2],"matchMode":"exact"});
        let mut b = Batch::new(&a)?;
        let mut h = Hit {
            headers: vec!["编号".into()],
            values: vec!["A".into()],
            ..Default::default()
        };
        b.accepts(&mut h, &a, &Value::Null, 1, true)?;
        h.values[0] = "B".into();
        b.accepts(&mut h, &a, &Value::Null, 2, true)?;
        assert_eq!(b.detail.unwrap(), [vec![], vec![2]]);
        Ok(())
    }
}
