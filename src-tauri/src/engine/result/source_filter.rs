//! The main pane has its own exact-value filters, independent of right-hand queries.
use super::*;

fn key(s: &str) -> String {
    query::fold(s.trim())
}

pub(super) struct SourceFilter {
    column: String,
    values: HashSet<String>,
}

impl SourceFilter {
    pub fn parse(args: &Value, excluding: Option<&str>) -> Fallible<Vec<Self>> {
        let mut filters = vec![];
        for rule in list(&args["sourceFilters"]) {
            let column = text(&rule["column"]);
            if Some(column) == excluding {
                continue;
            }
            let values = strings(&rule["values"])
                .iter()
                .map(|v| key(v))
                .collect::<HashSet<_>>();
            if column.trim().is_empty() || values.is_empty() {
                return Err("请为主表筛选选择字段和值".into());
            }
            filters.push(Self {
                column: column.into(),
                values,
            });
        }
        Ok(filters)
    }

    pub fn accepts(&self, hit: &Hit, pref: &Value, scope: &Value) -> bool {
        column_value(hit, &self.column, pref, scope).is_some_and(|v| self.values.contains(&key(v)))
    }
}

pub(super) fn column_value<'a>(
    hit: &'a Hit,
    column: &str,
    pref: &Value,
    scope: &Value,
) -> Option<&'a str> {
    let i = hit.headers.iter().position(|h| h == column)?;
    if !query::allows(hit, pref, scope, "", i) {
        return None;
    }
    Some(hit.values.get(i).map_or("", String::as_str))
}

pub(super) struct Choices<'a> {
    pub column: &'a str,
    search: String,
    counts: BTreeMap<String, (String, usize)>,
    more: bool,
}

impl<'a> Choices<'a> {
    pub fn new(args: &'a Value) -> Fallible<Self> {
        let column = text(&args["column"]);
        if column.trim().is_empty()
            || number(&args["fileId"])? <= 0
            || text(&args["sheet"]).is_empty()
            || text(&args["block"]).is_empty()
        {
            return Err("请选择主表和筛选列".into());
        }
        Ok(Self {
            column,
            search: key(text(&args["searchValue"])),
            counts: BTreeMap::new(),
            more: false,
        })
    }

    pub fn add(&mut self, hit: &Hit, pref: &Value, scope: &Value) {
        let Some(value) = column_value(hit, self.column, pref, scope) else {
            return;
        };
        let k = key(value);
        if !k.contains(&self.search) {
            return;
        }
        // Bound IPC and memory for ID columns. Search always scans the whole
        // filtered block. Keep an exact search hit even if it occurs last.
        if self.counts.len() >= 300 && !self.counts.contains_key(&k) {
            self.more = true;
            if k != self.search {
                return;
            }
            self.counts.pop_last();
        }
        self.counts
            .entry(k)
            .or_insert_with(|| (value.trim().into(), 0))
            .1 += 1;
    }

    pub fn finish(self) -> Value {
        let values: Vec<_> = self
            .counts
            .into_iter()
            .map(|(key, (label, count))| json!({"key":key,"label":label,"count":count}))
            .collect();
        json!({"items":values,"hasMore":self.more})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_filters_precede_paging_and_count_alternatives_across_the_block() -> Res<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let root = dir.path().join("输入");
        fs::create_dir(&root).map_err(err)?;
        let db = dir.path().join("test.db");
        let mut rows = "分区,负责人,编码\n".to_owned();
        for i in 0..360 {
            rows.push_str(&format!("东北区,林夏,OP-{i:03}\n"));
        }
        rows.push_str(" 北区 ,林夏,OP-400\n北区,陈宁,OP-401\n南区,林夏,OP-402\n,林夏,OP-403\n");
        fs::write(root.join("机会.csv"), rows).map_err(err)?;
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let s = &command(&db, "catalog", json!({}))?[0];
        let mut args = json!({"fileId":s["fileId"],"sheet":s["sheet"],"block":s["block"],"groupBy":"sheet",
            "column":"编码","limit":1,"query":""});
        let options = command(&db, "lookup_values", args.clone())?;
        assert_eq!(options["hasMore"], true);
        assert_eq!(list(&options["items"]).len(), 300);
        args["searchValue"] = "ＯＰ-４０１".into();
        let options = command(&db, "lookup_values", args.clone())?;
        assert_eq!(options["items"][0]["label"], "OP-401");
        args["searchValue"] = Value::Null;
        args["column"] = "分区".into();
        args["sourceFilters"] = json!([{"column":"分区","values":["北区"]}]);
        let page = command(&db, "search", args.clone())?;
        assert_eq!(page["total"], 2);
        assert_eq!(page["items"][0]["values"][2], "OP-400");
        args["offset"] = 1.into();
        assert_eq!(
            command(&db, "search", args.clone())?["items"][0]["values"][2],
            "OP-401"
        );
        args["offset"] = 0.into();
        args["sourceFilters"] = json!([{"column":"分区","values":["北区","南区"]},{"column":"负责人","values":["林夏"]}]);
        assert_eq!(command(&db, "search", args.clone())?["total"], 2);
        let options = command(&db, "lookup_values", args.clone())?;
        assert_eq!(list(&options["items"]).len(), 4);
        assert!(list(&options["items"])
            .iter()
            .any(|v| v["label"] == "东北区" && v["count"] == 360));
        args["query"] = "OP-402".into();
        assert_eq!(command(&db, "search", args.clone())?["total"], 1);
        args["query"] = "".into();
        args["sourceFilters"] = json!([{"column":"分区","values":[""]}]);
        assert_eq!(
            command(&db, "search", args.clone())?["items"][0]["values"][2],
            "OP-403"
        );
        args["sourceFilters"] = json!([{"column":"未知字段","values":[""]}]);
        assert_eq!(command(&db, "search", args)?["total"], 0);
        Ok(())
    }
}
