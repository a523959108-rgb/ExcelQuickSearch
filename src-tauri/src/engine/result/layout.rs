//! Query-local ordering and comparison. The first pass only retains identities and
//! ordering keys. Values always come from the same read transaction as the scan.
use super::*;

struct Baseline {
    key: Box<[String]>,
    values: HashMap<String, String>,
    location: String,
}

struct Candidate {
    id: i64,
    primary: bool,
    key: Option<Box<[String]>>,
    rank: Option<Box<Rank>>,
}

#[derive(Default)]
pub(super) struct Layout {
    pub union: bool,
    fields: Vec<String>,
    preferred: Option<(i64, String)>,
    dedup: bool,
    pub duplicates: usize,
    seen: HashMap<[u8; 32], usize>,
    order: Vec<Candidate>,
    sources: HashMap<i64, Source>,
    columns: Vec<String>,
    preferred_columns: Vec<String>,
    schemas: HashSet<(bool, String)>,
    projections: HashMap<String, Vec<String>>,
    baseline: Option<Baseline>,
}

impl Layout {
    pub fn new(a: &Value) -> Fallible<Self> {
        let fields = strings(&a["primaryFields"]);
        if fields.iter().any(String::is_empty)
            || fields.iter().collect::<HashSet<_>>().len() != fields.len()
        {
            return Err("主字段不能为空或重复".into());
        }
        let preferred = if a["primarySource"].is_object() {
            let p = &a["primarySource"];
            Some((number(&p["fileId"])?, text(&p["sheet"]).to_owned()))
        } else {
            None
        };
        // Keep columns stable when filters eliminate the only source of a field.
        // This is transient, per-tab metadata; it never introduces a row.
        let union = text(&a["groupBy"]) == "union";
        let preferred_columns = if union {
            let names = strings(&a["unionBase"]);
            if names.iter().any(String::is_empty)
                || names.iter().collect::<HashSet<_>>().len() != names.len()
            {
                return Err("合并表的列名不能为空或重复".into());
            }
            names
        } else {
            Vec::new()
        };
        Ok(Self {
            union,
            preferred_columns,
            fields,
            preferred,
            dedup: text(&a["dedup"]) == "row",
            ..Self::default()
        })
    }

    pub fn needs_order(&self) -> bool {
        !self.fields.is_empty() || self.preferred.is_some() || self.dedup
    }

    pub fn take_union_base(&mut self) -> Vec<String> {
        std::mem::take(&mut self.preferred_columns)
    }

    pub fn set_columns(&mut self, names: &[String]) {
        self.columns = names.to_vec()
    }

    fn is_main(&self, h: &Hit) -> bool {
        self.preferred
            .as_ref()
            .is_some_and(|(id, name)| h.file_id == *id && h.sheet == *name)
    }

    pub(super) fn key(&self, h: &Hit) -> Option<Box<[String]>> {
        if self.fields.is_empty() {
            return None;
        }
        self.fields
            .iter()
            .map(|field| {
                let v = value(h, field).trim();
                (!v.is_empty()).then(|| v.to_owned())
            })
            .collect()
    }

    fn digest(h: &Hit) -> [u8; 32] {
        let mut digest = Sha256::new();
        let mut write = |v: &str| {
            digest.update((v.len() as u64).to_le_bytes());
            digest.update(v.as_bytes());
        };
        // Never hash the projected row: hiding a column must not erase distinctions.
        let mut pairs: Vec<_> = h.headers.iter().zip(&h.values).collect();
        pairs.sort_unstable_by_key(|(k, _)| *k);
        for (k, v) in pairs {
            write(k);
            write(v);
        }
        digest.finalize().into()
    }

    pub fn dedup_key(&self, h: &Hit) -> Option<[u8; 32]> {
        self.dedup.then(|| Self::digest(h))
    }

    pub fn collect(
        &mut self,
        h: &Hit,
        sheet: i64,
        sort: &Value,
        original_digest: Option<[u8; 32]>,
    ) {
        let primary = self.is_main(h);
        if self.union && self.schemas.insert((primary, h.schema.clone())) {
            let cols = if primary {
                &mut self.preferred_columns
            } else {
                &mut self.columns
            };
            for col in &h.headers {
                if !cols.contains(col) {
                    cols.push(col.clone());
                }
            }
        }
        let key = self.key(h);
        let mut at = self.order.len();
        if let Some(digest) = original_digest.or_else(|| self.dedup_key(h)) {
            at = *self.seen.entry(digest).or_insert(at);
            if at < self.order.len() {
                self.duplicates += 1;
                if !primary || self.order[at].primary {
                    return;
                }
            }
        }
        let rank = (!text(&sort["column"]).is_empty()).then(|| {
            let source = self
                .sources
                .entry(sheet)
                .or_insert_with(|| Rc::new((h.path.clone(), h.sheet.clone(), h.block.clone())));
            Box::new(Rank::new(h, sort, source.clone()))
        });
        let item = Candidate {
            id: h.id,
            primary,
            key,
            rank,
        };
        if at == self.order.len() {
            self.order.push(item);
        } else {
            self.order[at] = item;
        }
    }

    pub fn finish(&mut self, sort: &Value) -> impl Iterator<Item = i64> {
        self.seen = HashMap::new();
        let mut order = std::mem::take(&mut self.order);
        let desc = yes(&sort["desc"]);
        if self.preferred.is_some() || !self.fields.is_empty() || !text(&sort["column"]).is_empty()
        {
            order.sort_unstable_by(|l, r| {
                // Put missing keys last; never use a missing key as an identity.
                l.key
                    .is_none()
                    .cmp(&r.key.is_none())
                    .then_with(|| l.key.cmp(&r.key))
                    .then_with(|| r.primary.cmp(&l.primary))
                    .then_with(|| match (&l.rank, &r.rank) {
                        (Some(a), Some(b)) => a.compare(b, desc),
                        _ => l.id.cmp(&r.id),
                    })
            });
        }
        if self.union {
            let mut columns = std::mem::take(&mut self.preferred_columns);
            for name in std::mem::take(&mut self.columns) {
                if !columns.contains(&name) {
                    columns.push(name);
                }
            }
            self.columns = prioritize(&columns, &self.fields);
        }
        order.into_iter().map(|row| row.id)
    }

    // Evaluate against the first primary record using unprojected cells. This
    // happens before a single-group page is extracted, even on subsequent pages.
    pub fn compare(&mut self, h: &mut Hit) {
        if self.fields.is_empty() || self.preferred.is_none() {
            return;
        }
        let Some(key) = self.key(h) else {
            h.meta["primaryMatch"] = "empty".into();
            return;
        };
        if self.is_main(h) {
            if self.baseline.as_ref().is_none_or(|row| row.key != key) {
                self.baseline = Some(Baseline {
                    key,
                    location: format!("{} / {} · {} · 第 {} 行", h.file, h.sheet, h.block, h.row),
                    values: h
                        .headers
                        .iter()
                        .cloned()
                        .zip(h.values.iter().cloned())
                        .collect(),
                });
            }
            h.meta["primaryMatch"] = "main".into();
            return;
        }
        let mut shared = false;
        let mut differences = Vec::new();
        let mut originals = serde_json::Map::new();
        let counterpart = self.baseline.as_ref().filter(|row| row.key == key);
        if let Some(row) = counterpart {
            h.meta["primaryLocation"] = json!(row.location);
            for (col, value) in h.headers.iter().zip(&h.values) {
                if self.fields.contains(col) {
                    continue;
                }
                if let Some(other) = row.values.get(col) {
                    shared = true;
                    if value != other {
                        differences.push(col);
                        originals.insert(col.clone(), json!(other));
                    }
                }
            }
        }
        h.meta["primaryMatch"] = if counterpart.is_none() {
            "unpaired"
        } else if !shared {
            "keyOnly"
        } else if differences.is_empty() {
            "same"
        } else {
            "different"
        }
        .into();
        h.meta["differentColumns"] = json!(differences);
        if !originals.is_empty() {
            h.meta["primaryValues"] = Value::Object(originals);
        }
    }

    pub fn align(&mut self, h: &mut Hit, op: &str) -> Fallible<()> {
        if self.union {
            h.group = "union".into();
        }
        if op == "add" || op == "ids" {
            return Ok(());
        }
        if matches!(op, "select" | "summarize") {
            h.schema.clone_from(&h.group);
        }
        if !self.union && self.fields.is_empty() {
            return Ok(());
        }
        let cols = if self.union {
            &self.columns
        } else {
            self.projections
                .entry(h.schema.clone())
                .or_insert_with(|| prioritize(&h.headers, &self.fields))
        };
        if matches!(op, "search" | "batch") {
            h.meta["originalHeaders"] = json!(&h.headers);
        }
        if *cols != h.headers {
            reindex(h, cols, self.union)?;
        }
        Ok(())
    }
}

fn prioritize(cols: &[String], fields: &[String]) -> Vec<String> {
    fields
        .iter()
        .filter(|s| cols.contains(s))
        .chain(cols.iter().filter(|s| !fields.contains(s)))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Hit {
        Hit {
            file_id: 1,
            sheet: "主数据".to_owned(),
            group: "union".to_owned(),
            schema: "source".to_owned(),
            headers: vec!["金额".into(), "编号".into()],
            values: vec!["10%".into(), "001".into()],
            types: vec!["percent".into(), "text".into()],
            meta: json!({"hiddenCols":[0],"inherited":[1],"raw":["0.1","001"],"types":["percent","text"],"formulas":["=1/10",""],"units":["%",""]}),
            ..Hit::default()
        }
    }

    #[test]
    fn union_preserves_cell_metadata_and_original_schema() {
        let mut layout = Layout::new(&json!({"groupBy":"union"})).unwrap();
        let mut hit = fixture();
        layout.set_columns(&["编号".into(), "公司".into(), "金额".into()]);
        layout.align(&mut hit, "search").unwrap();
        assert_eq!(hit.schema, "source");
        assert_eq!(hit.values, ["001", "", "10%"]);
        assert_eq!(hit.types, ["text", "empty", "percent"]);
        assert_eq!(hit.meta["originalHeaders"], json!(["金额", "编号"]));
        assert_eq!(hit.meta["raw"], json!(["001", null, "0.1"]));
        assert_eq!(hit.meta["types"], json!(hit.types));
        assert_eq!(hit.meta["formulas"], json!(["", "", "=1/10"]));
        assert_eq!(hit.meta["units"], json!(["", "", "%"]));
        assert_eq!(hit.meta["hiddenCols"], json!([2]));
        assert_eq!(hit.meta["inherited"], json!([0]));
    }

    #[test]
    fn ordered_field_names_drive_dedup_and_comparison_uses_only_shared_columns() {
        let config =
            json!({"primarySource":{"fileId":1,"sheet":"主数据"},"primaryFields":["编号"]});
        let mut layout = Layout::new(&config).unwrap();
        let mut main = fixture();
        let mut other = fixture();
        other.file_id = 2;
        other.values.reverse();
        other.headers.reverse();
        assert_eq!(Layout::digest(&main), Layout::digest(&other));
        layout.compare(&mut main);
        layout.compare(&mut other);
        assert_eq!(other.meta["primaryMatch"], "same");
        let mut divergent = fixture();
        divergent.file_id = 3;
        divergent.values[0] = "12%".into();
        layout.compare(&mut divergent);
        assert_eq!(divergent.meta["primaryValues"], json!({"金额":"10%"}));
        assert_eq!(divergent.values[0], "12%");
        other.headers[1] = "税额".into();
        layout.compare(&mut other);
        assert_eq!(other.meta["primaryMatch"], "keyOnly");
        other.values[0] = "002".into();
        layout.compare(&mut other);
        assert_eq!(other.meta["primaryMatch"], "unpaired");
        other.values[0] = "   ".into();
        layout.compare(&mut other);
        assert_eq!(other.meta["primaryMatch"], "empty");
    }

    #[test]
    fn union_stream_counts_empty_columns_by_name_and_pins_real_fields() {
        let first = fixture();
        let mut second = fixture();
        second.schema = "alternate".into();
        second.headers = vec!["客户".into(), "金额".into(), "公司".into()];
        second.values = vec![" ".into(), "".into(), "上海".into()];
        let mut groups = Groups::default();
        groups.push(&first, false);
        groups.push(&second, false);
        let group = &groups.render(true)[0];
        assert_eq!(group["headers"], json!(["金额", "编号", "客户", "公司"]));
        assert_eq!(group["empty"], json!(["客户"]));
        let config = json!({"selection":{"all":true,"columns":{"union":["客户"]}}});
        let mut selected = vec![first];
        Selection::new(&config)
            .finish(&mut selected, "add", true)
            .unwrap();
        assert_eq!(selected[0].projection, selected[0].headers);
    }
}
