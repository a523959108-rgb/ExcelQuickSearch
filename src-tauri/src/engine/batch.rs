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
        let field = query::fold(text(&a["columnFilter"]).trim());
        let returns = strings(&a["returnColumns"]);
        if text(&a["mode"]) == "reconcile" && (field.is_empty() || returns.is_empty()) {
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
                self.outputs[i] =
                    self.returns
                        .iter()
                        .map(|name| {
                            let key = query::fold(name);
                            let mut matches = (0..h.headers.len())
                                .filter(|&j| query::allows(h, pref, a, &key, j));
                            let column =
                                h.headers.iter().position(|s| *s == *name).or_else(|| {
                                    matches.next().filter(|_| matches.next().is_none())
                                });
                            column.map(|j| h.values[j].clone()).unwrap_or_default()
                        })
                        .collect();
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
        let headers: Vec<String> = ["原序号", "原词", "状态", "命中数"]
            .into_iter()
            .map(String::from)
            .chain(self.returns.iter().cloned())
            .collect();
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
            main.push(json!({"inputRow":row,"raw":self.inputs[j],"status":status,"duplicate":duplicate,"count":count,"output":output}));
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
                    sheet: "回填主表".into(),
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
