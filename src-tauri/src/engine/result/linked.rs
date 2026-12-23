//! A linked search takes a literal cell value. Neither column names nor values
//! enter the query language, alias expansion, or formula search.
use super::*;

pub(super) struct LinkedCell {
    file_id: i64,
    sheet: String,
    fields: HashSet<String>,
    value: String,
    exact: bool,
}

fn normalized(s: &str) -> String {
    query::fold(s.trim())
}

impl LinkedCell {
    pub fn parse(a: &Value) -> Fallible<Option<Self>> {
        let input = &a["linkedCell"];
        if input.is_null() {
            return Ok(None);
        }
        if a["entries"].is_array() || !text(&a["query"]).trim().is_empty() {
            return Err("联查不能与普通查询或批量查询同时使用".into());
        }
        let source = &input["source"];
        let file_id = number(&source["fileId"])?;
        let sheet = text(&source["sheet"]);
        if file_id <= 0 || sheet.trim().is_empty() {
            return Err("请选择联查主表".into());
        }
        let column = normalized(text(&input["column"]));
        let value = normalized(text(&input["value"]));
        if column.is_empty() || value.is_empty() {
            return Err("联查列名和单元格值不能为空".into());
        }
        let exact = match text(&input["matchMode"]) {
            "exact" => true,
            "contains" => false,
            _ => return Err("请选择整格或包含匹配".into()),
        };
        let targets = &input["targets"];
        if !targets.is_null() && !targets.is_array() {
            return Err("联查目标列无效".into());
        }
        let mut fields: HashSet<_> = list(targets).iter().map(|v| normalized(text(v))).collect();
        if fields.contains("") {
            return Err("联查目标列名不能为空".into());
        }
        if fields.is_empty() {
            fields.insert(column);
        }
        Ok(Some(Self {
            file_id,
            sheet: sheet.to_owned(),
            fields,
            value,
            exact,
        }))
    }

    pub fn restrict(
        &self,
        c: &Connection,
        scope: &Value,
        clauses: &mut Vec<String>,
        params: &mut Vec<String>,
    ) -> Fallible<()> {
        // Empty explicit selection means no destination, unlike the ordinary
        // global search. Never silently broaden it to all workbooks.
        if (!scope.is_null() && list(scope).is_empty())
            || !c.query_row(
                "SELECT EXISTS(SELECT 1 FROM active_rows WHERE file_id=?1 AND sheet_name=?2)",
                params![self.file_id, self.sheet],
                |r| r.get::<_, bool>(0),
            )?
        {
            clauses.push("0".into());
        } else {
            clauses.push("NOT (a.file_id=CAST(? AS INTEGER) AND a.sheet_name=?)".into());
            params.extend([self.file_id.to_string(), self.sheet.clone()]);
        }
        Ok(())
    }

    pub fn fts(&self) -> Option<String> {
        // Reuse the token generator only. Short punctuation-only substrings
        // deliberately fall back to scanning the restricted source set.
        Query::Term {
            field: String::new(),
            value: self.value.clone(),
            exact: self.exact,
        }
        .fts()
    }

    pub fn accepts(&self, h: &mut Hit, pref: &Value, scope: &Value) -> bool {
        for (i, (name, value)) in h.headers.iter().zip(&h.values).enumerate() {
            if !self.fields.contains(&normalized(name)) || !query::allows(h, pref, scope, "", i) {
                continue;
            }
            let actual = normalized(value);
            let matched = if self.exact {
                actual == self.value
            } else {
                actual.contains(&self.value)
            };
            if matched {
                h.matched_columns.push(name.clone());
            }
        }
        !h.matched_columns.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_xlsxwriter::Workbook;

    #[test]
    fn linked_lookup_excludes_all_source_blocks_and_matches_literal_cells() -> Res<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let root = dir.path().join("表格");
        fs::create_dir(&root).map_err(err)?;
        let lookup = r#"-NOT "A|B":(ABC) OR 甲"#;
        let mut book = Workbook::new();
        let source = book.add_worksheet();
        source.set_name("客户").map_err(err)?;
        for col in [0, 6] {
            source
                .write_row(0, col, ["订单ID", "城市", "备注"])
                .map_err(err)?;
            source
                .write_row(1, col, [lookup, "广州", "基线"])
                .map_err(err)?;
            source
                .write_row(2, col, ["|", "宁波", "特殊字符"])
                .map_err(err)?;
        }
        let target = book.add_worksheet();
        target.set_name("合同").map_err(err)?;
        target
            .write_row(0, 0, ["订单ＩＤ", "旧订单ID", "备注"])
            .map_err(err)?;
        target
            .write_row(1, 0, [r#"  -not "a|b":(ａｂｃ) or 甲　"#, "独立", "直接"])
            .map_err(err)?;
        target
            .write_row(2, 0, ["干扰", lookup, lookup])
            .map_err(err)?;
        target
            .write_row(3, 0, [&format!("前缀{lookup}尾部"), "无", "片段"])
            .map_err(err)?;
        book.save(root.join("甲.xlsx")).map_err(err)?;
        let mut second = Workbook::new();
        second
            .add_worksheet()
            .set_name("客户")
            .map_err(err)?
            .write_row(0, 0, ["地址", "订单ID"])
            .map_err(err)?
            .write_row(1, 0, ["上海", lookup])
            .map_err(err)?;
        second.save(root.join("乙.xlsx")).map_err(err)?;
        let db = dir.path().join("test.db");
        init(&db)?;
        let stats = sync(&db, Some(&root), |_, _, _| {})?;
        assert_eq!(stats.rows, 8, "{:?}", stats.issues);
        let catalog = command(&db, "catalog", json!({}))?;
        let source: Vec<_> = list(&catalog)
            .iter()
            .filter(|v| v["file"] == "甲.xlsx" && v["sheet"] == "客户")
            .collect();
        assert_eq!(source.len(), 2);
        let id = &source[0]["fileId"];
        let mut args = json!({"query":"","groupBy":"sheet","linkedCell":{
            "source":{"fileId":id,"sheet":"客户"},"column":" 订单id ","value":lookup,"matchMode":"exact"
        }});
        let page = command(&db, "search", args.clone())?;
        assert_eq!(page["total"], 2);
        let rows = list(&page["items"]);
        assert!(rows
            .iter()
            .any(|v| v["file"] == "乙.xlsx" && v["sheet"] == "客户"));
        assert!(rows
            .iter()
            .any(|v| v["sheet"] == "合同" && v["matchedColumns"] == json!(["订单ＩＤ"])));
        args["linkedCell"]["matchMode"] = "contains".into();
        args["sheetScope"] = json!([{"fileId":id,"sheet":"合同"}]);
        args["sort"] = json!({"column":"备注"});
        args["limit"] = 1.into();
        args["offset"] = 1.into();
        let page = command(&db, "search", args.clone())?;
        assert_eq!(page["total"], 2);
        assert_eq!(page["items"][0]["matchedColumns"], json!(["订单ＩＤ"]));
        args["linkedCell"]["targets"] = json!(["旧订单ＩＤ", "备注"]);
        args["groupBy"] = "union".into();
        args["offset"] = 0.into();
        let page = command(&db, "search", args.clone())?;
        assert_eq!(page["total"], 1);
        assert_eq!(
            page["items"][0]["matchedColumns"],
            json!(["旧订单ID", "备注"])
        );
        let hits = selected(&db, args.clone())?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].values[0], "干扰");
        args["linkedCell"]["targets"] = json!([]);
        args["linkedCell"]["value"] = "|".into();
        assert_eq!(command(&db, "search", args.clone())?["total"], 2);
        args["sheetScope"] = json!([]);
        assert!(selected(&db, args.clone())?.is_empty());
        args["sheetScope"] = json!([{"fileId":id,"sheet":"合同"}]);
        args["linkedCell"]["source"]["sheet"] = "不存在".into();
        assert_eq!(command(&db, "search", args)?["total"], 0);
        Ok(())
    }

    #[test]
    fn linked_invalid_input_never_degrades_to_a_global_search() {
        let request = json!({"linkedCell":{"source":{"fileId":1,"sheet":"A"},"column":"file","value":"编号","matchMode":"exact"}});
        for (field, value) in [
            ("column", json!(" ")),
            ("value", json!("　")),
            ("targets", json!([""])),
            ("matchMode", json!("unknown")),
            ("source", json!({})),
        ] {
            let mut args = request.clone();
            args["linkedCell"][field] = value;
            assert!(LinkedCell::parse(&args).is_err());
        }
        let link = LinkedCell::parse(&request).unwrap().unwrap();
        let mut h = Hit {
            headers: vec!["File".into()],
            values: vec!["编号".into()],
            meta: json!({"hiddenCols":[0]}),
            ..Hit::default()
        };
        assert!(!link.accepts(&mut h, &Value::Null, &json!({"visibleOnly":true})));
        assert!(link.accepts(&mut h, &Value::Null, &Value::Null));
        assert_eq!(h.matched_columns, ["File"]);
    }
}
