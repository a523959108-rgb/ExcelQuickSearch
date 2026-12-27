//! Column filters run before paging and selection. Build sets once, even when
//! revisiting every row in a large filtered export.
use super::*;
use source_filter::{column_value, Mode, ValueMenu};
const MAX_KEYS: usize = 32_768;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const PAGE: usize = 300;

pub(super) struct Rule<'a> {
    group: &'a str,
    filter: SourceFilter,
}

impl<'a> Rule<'a> {
    pub fn parse(args: &'a Value, profile: bool) -> Fallible<Vec<Self>> {
        let mut rules = vec![];
        for r in list(&args["filters"]) {
            let group = text(&r["group"]);
            let column = text(&r["column"]);
            // A different filter on this column in a different result group
            // must keep working, especially when expanding by primary key.
            if profile && group == text(&args["group"]) && column == text(&args["column"]) {
                continue;
            }
            let mode = if r.get("values").is_some() || yes(&r["missing"]) {
                let missing = yes(&r["missing"]);
                let mut set = HashSet::new();
                if let Some(values) = r.get("values") {
                    for v in values.as_array().ok_or("列筛选值应为列表")? {
                        set.insert(query::fold(v.as_str().ok_or("列筛选值需要文本")?.trim()));
                    }
                }
                if (set.is_empty() && !missing) || column.is_empty() {
                    return Err("请为列筛选勾选至少一项".into());
                }
                Mode::OneOf(set, missing)
            } else if yes(&r["exact"]) {
                Mode::Exact(query::fold(text(&r["value"]).trim()))
            } else {
                Mode::Contains(query::fold(text(&r["value"])))
            };
            rules.push(Self {
                group,
                filter: SourceFilter {
                    column: column.into(),
                    mode,
                },
            });
        }
        Ok(rules)
    }

    pub fn for_group(&self, hit: &Hit) -> Option<&SourceFilter> {
        (self.group.is_empty() || self.group == hit.group).then_some(&self.filter)
    }

    pub fn accepts(&self, hit: &Hit, pref: &Value, args: &Value) -> bool {
        self.for_group(hit)
            .is_none_or(|f| f.accepts(hit, pref, args))
    }
}

#[derive(Default)]
pub(super) struct Profile<'a> {
    column: &'a str,
    search: String,
    total: usize,
    precounted: bool,
    blank: usize,
    missing: usize,
    matched: usize,
    bytes: usize,
    counts: HashMap<String, (String, usize)>,
    capped: bool,
}

impl<'a> Profile<'a> {
    pub fn new(a: &'a Value) -> Fallible<Self> {
        let column = text(&a["column"]);
        if column.is_empty() || text(&a["group"]).is_empty() {
            return Err("请先选择结果组和列".into());
        }
        Ok(Self {
            column,
            search: query::fold(text(&a["searchValue"]).trim()),
            ..Self::default()
        })
    }

    pub fn add(&mut self, h: &Hit, pref: &Value, a: &Value) {
        if let Some(value) = column_value(h, self.column, pref, a) {
            self.add_count(value, 1);
        } else {
            self.total += 1;
            self.missing += 1;
        }
    }
}

impl ValueMenu for Profile<'_> {
    fn column(&self) -> &str {
        self.column
    }

    fn terms(&self, extended: bool) -> Option<String> {
        query::terms(&self.search, extended, 3)
    }
    fn needs_counts(&self) -> bool {
        true
    }
    fn preset_counts(&mut self, total: usize, blank: usize) {
        self.total = total;
        self.blank = blank;
        self.precounted = true;
    }
    fn add_count(&mut self, value: &str, count: usize) {
        if !self.precounted {
            self.total += count;
        }
        let value = value.trim();
        if value.is_empty() {
            if !self.precounted {
                self.blank += count;
            }
            return;
        }
        let key = query::fold(value);
        if !key.contains(&self.search) {
            return;
        }
        self.matched += count;
        if let Some(cell) = self.counts.get_mut(&key) {
            cell.1 += count;
            return;
        }
        // Stop admitting new keys at the budget, never stop scanning. Thus
        // every displayed frequency (even a late exact match) remains exact.
        let size = key.len() + value.len();
        if key != self.search && (self.counts.len() >= MAX_KEYS || self.bytes + size > MAX_BYTES) {
            self.capped = true;
            return;
        }
        self.bytes += size;
        self.counts.insert(key, (value.into(), count));
    }
}

impl Profile<'_> {
    pub fn finish(self) -> Value {
        let distinct = self.counts.len();
        let unique = self
            .counts
            .values()
            .filter(|(_, count)| *count == 1)
            .count();
        let mut freq: Vec<_> = self.counts.into_iter().collect();
        let order = |(ka, (_, na)): &(String, (String, usize)),
                     (kb, (_, nb)): &(String, (String, usize))| {
            (ka != &self.search)
                .cmp(&(kb != &self.search))
                .then_with(|| nb.cmp(na))
                .then_with(|| ka.cmp(kb))
        };
        if distinct > PAGE {
            freq.select_nth_unstable_by(PAGE, order);
            freq.truncate(PAGE);
        }
        freq.sort_unstable_by(order);
        let items = freq
            .into_iter()
            .map(|(key, (label, count))| json!({"key":key,"label":label,"count":count}))
            .collect::<Vec<_>>();
        json!({"total":self.total,"blank":self.blank,"missing":self.missing,"matched":self.matched,
               "distinct":distinct,"unique":(!self.capped).then_some(unique),"duplicates":(!self.capped).then_some(distinct-unique),
               "capped":self.capped,"hasMore":self.capped||distinct>PAGE,"items":items})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn across_pages_and_groups_blank_is_not_absent_and_export_uses_same_selection() -> Res<()> {
        let tmp = tempfile::tempdir().map_err(err)?;
        let root = tmp.path().join("输入");
        fs::create_dir(&root).map_err(err)?;
        let mut rows = String::from("编号,姓名,分区\n");
        for i in 0..450 {
            rows.push_str(&format!("{i:04},小林,东北区\n"));
        }
        rows.push_str(
            "0450,小林, 北区 \n0451,小华,北区\n0452,小林,南区\n0453,小林,\n0454,小林,　\n",
        );
        fs::write(root.join("合同.csv"), rows).map_err(err)?;
        fs::write(
            root.join("收款.csv"),
            "编号,姓名,实收\n0800,小林,001\n0801,小陆,000\n",
        )
        .map_err(err)?;
        let db = tmp.path().join("test.db");
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let mut a = json!({"groupBy":"union","group":"union","column":"分区","query":"","quick":true,"limit":1,
          "filters":[{"column":"姓名","value":"林","group":"union"},{"column":"分区","group":"union","values":[" 北区 ","南区"]}]});
        let stats = command(&db, "profile_values", a.clone())?;
        assert_eq!(stats["total"], 455);
        assert_eq!(stats["distinct"], 3);
        assert_eq!(stats["unique"], 2);
        assert_eq!(stats["duplicates"], 1);
        assert_eq!(stats["blank"], 2);
        assert_eq!(stats["missing"], 1);
        assert_eq!(stats["items"][0]["count"], 450);
        a["query"] = "小林".into();
        a["quick"] = false.into();
        let p = command(&db, "search", a.clone())?;
        assert_eq!(p["total"], 2);
        assert_eq!(p["items"].as_array().unwrap().len(), 1);
        a["selection"] = json!({"all":true});
        let mut out = vec![];
        visit_selected(&db, &a, &mut |h| {
            out.push(h.values[0].clone());
            Ok(())
        })?;
        out.sort();
        assert_eq!(out, ["0450", "0452"]);
        a["filters"][1]["values"] = json!([""]);
        assert_eq!(command(&db, "search", a.clone())?["total"], 2);
        a["filters"][1]["values"] = json!([]);
        assert!(command(&db, "search", a.clone()).is_err());
        a["filters"][1]["missing"] = true.into();
        assert_eq!(command(&db, "search", a.clone())?["total"], 1);
        a["filters"][1]["values"] = json!([""]);
        assert_eq!(command(&db, "search", a.clone())?["total"], 3);
        assert_eq!(command(&db, "profile_values", a.clone())?, stats);
        a["filters"][1] = json!({"group":"union","column":"编号","values":["０４５０","800"]});
        assert_eq!(command(&db, "search", a.clone())?["total"], 1);
        a["revision"] = (-1).into();
        assert!(command(&db, "profile_values", a).is_err());
        Ok(())
    }

    #[test]
    fn bounded_counts_keep_exact_late_hits_and_expose_incomplete_distributions() -> Fallible<()> {
        let a = json!({"group":"union","column":"编码","searchValue":"AB"});
        let mut profile = Profile::new(&a)?;
        let mut h = Hit {
            headers: vec!["编码".into()],
            ..Default::default()
        };
        for i in 0..(MAX_KEYS + 50) {
            h.values = vec![format!("ab-{i}")];
            profile.add(&h, &Value::Null, &a);
        }
        for v in ["  ＡＢ ", "ab", "AB-0", "AB-0", "CD"] {
            h.values[0] = v.into();
            profile.add(&h, &Value::Null, &a);
        }
        let p = profile.finish();
        assert_eq!(p["hasMore"], true);
        assert_eq!(p["capped"], true);
        assert_eq!(p["matched"], MAX_KEYS + 54);
        assert!(p["unique"].is_null() && p["duplicates"].is_null());
        assert_eq!(list(&p["items"]).len(), 300);
        assert_eq!(p["items"][0], json!({"key":"ab","label":"ＡＢ","count":2}));
        assert_eq!(p["items"][1]["count"], 3);
        Ok(())
    }
}
