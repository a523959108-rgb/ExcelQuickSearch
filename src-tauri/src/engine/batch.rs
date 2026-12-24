//! Match all unique nonblank terms at once. Input positions remain independent of source row IDs.
use super::*;
use aho_corasick::AhoCorasick;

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
    detail: Option<Vec<Vec<usize>>>,
}
impl Batch {
    pub fn new(a: &Value) -> Fallible<Self> {
        let inputs = strings(&a["entries"]);
        let mut keys = HashMap::new();
        let mut original = vec![];
        let mut positions = vec![];
        if inputs.iter().filter(|s| !s.trim().is_empty()).count() > 2000 {
            return Err("单次最多 2,000 项，请拆成多批".into());
        }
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
            detail,
        })
    }
    pub fn fts(&self) -> Option<String> {
        if self.matcher.is_none() {
            Some(
                self.keys
                    .keys()
                    .map(|s| format!("\"{}\"", query::cell_term(s)))
                    .collect::<Vec<_>>()
                    .join(" OR "),
            )
        } else {
            None
        }
    }
    pub fn accepts(&mut self, h: &mut Hit, a: &Value, pref: &Value, index: usize) -> bool {
        let mut ids = vec![];
        for (i, value) in h.values.iter().enumerate() {
            if !query::allows(h, pref, a, &self.field, i) {
                continue;
            }
            let norm = query::fold(value.trim());
            let start = ids.len();
            if let Some(m) = &self.matcher {
                ids.extend(
                    m.find_overlapping_iter(&norm)
                        .map(|mat| mat.pattern().as_usize()),
                );
            } else if let Some(id) = self.keys.get(&norm) {
                ids.push(*id);
            }
            if ids.len() != start {
                h.matched_columns.push(h.headers[i].clone());
                if !self.returns.is_empty() {
                    for &id in &ids[start..] {
                        if !self.matched[id].contains(&h.headers[i]) {
                            self.matched[id].push(h.headers[i].clone());
                        }
                    }
                }
            }
        }
        if ids.is_empty() {
            return false;
        }
        ids.sort_unstable();
        ids.dedup();
        for i in ids {
            h.matched_keywords.push(self.original[i].clone());
            self.counts[i] += 1;
            if let Some(detail) = &mut self.detail {
                detail[i].push(index);
            }
            if self.counts[i] == 1 {
                for name in &self.returns {
                    // Output is always by exact header: never borrow a similarly named column.
                    let key = format!("={}", query::fold(name));
                    let mut matches =
                        (0..h.headers.len()).filter(|&j| query::allows(h, pref, a, &key, j));
                    let (value, issue) = match (matches.next(), matches.next()) {
                        (None, _) => (String::new(), "缺列"),
                        (_, Some(_)) => (String::new(), "重名列"),
                        (Some(j), _) if h.values[j].trim().is_empty() => (String::new(), "空值"),
                        (Some(j), _) => (h.values[j].clone(), ""),
                    };
                    if !issue.is_empty() {
                        self.notes[i].push(format!("{name}（{issue}）"));
                    }
                    self.outputs[i].push(value);
                }
            }
        }
        true
    }
    pub fn visit_detail(
        &self,
        a: &Value,
        mut visit: impl FnMut(i64, usize, &str) -> Fallible<()>,
    ) -> Fallible<()> {
        let input_filter = list(&a["inputRows"]);
        let table = self.detail.as_ref().ok_or("未生成明细")?;
        let groups = self
            .positions
            .iter()
            .enumerate()
            .filter_map(|(j, p)| {
                let n = j + 1;
                if !input_filter.is_empty()
                    && !input_filter.iter().any(|v| v.as_u64() == Some(n as u64))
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
    ) -> usize {
        let mut filtered_detail_count = 0usize;
        let mut detail = vec![];
        let mut main = vec![];
        let mut seen = HashSet::new();
        let mut detail_count = 0usize;
        let input_filter = list(&a["inputRows"]);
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
        reply["mainHeaders"] = json!(headers);
        let schema = hash(&json!(headers).to_string());
        for (j, pos) in self.positions.iter().enumerate() {
            let row = j + 1;
            let count = pos.map_or(0, |i| self.counts[i]);
            let duplicate = pos.is_some_and(|i| !seen.insert(i));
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
            main.push(
                json!({"inputRow":row,"raw":self.inputs[j],"status":status,"duplicate":duplicate,
                "count":count,"output":output,"matched":matched,"note":note}),
            );
            detail_count += count;
            if !input_filter.is_empty()
                && !input_filter.iter().any(|n| n.as_u64() == Some(row as u64))
            {
                continue;
            }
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
            } else if let (Some(index), Some(table)) = (pos, &self.detail) {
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
                    let mut hit = if page.is_some() {
                        Hit {
                            id: i as i64,
                            ..Hit::default()
                        }
                    } else {
                        hits[i].clone()
                    };
                    hit.input_row = Some(row);
                    hit.matched_keywords = vec![self.original[*index].clone()];
                    detail.push(hit)
                }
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
        reply["main"] = Value::Array(main);
        filtered_detail_count
    }
}
