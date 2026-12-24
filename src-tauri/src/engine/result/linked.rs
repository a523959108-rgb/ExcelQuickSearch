//! A linked search takes a literal cell value. Neither column names nor values
//! enter the query language, free-form alias expansion, or formula search.
use super::*;

#[path = "../../../../npu/opportunity.rs"]
mod opportunity;
use opportunity::Opportunity;

pub(super) struct LinkedCell {
    file_id: i64,
    sheet: String,
    block: String,
    blocks: Option<String>,
    columns: Columns,
    value: String,
    exact: bool,
    last_schema: String,
    targets: Vec<(usize, Part)>,
}

fn normalized(s: &str) -> String {
    query::fold(s.trim())
}

#[derive(Copy, Clone, PartialEq)]
enum Role {
    Code,
    Name,
}

fn role(label: &str) -> Option<(&str, Role)> {
    if let Some(subject) = label.strip_suffix("名称") {
        return Some((subject, Role::Name));
    }
    ["编码", "编号", "id", "编"]
        .iter()
        .find_map(|ending| label.strip_suffix(ending).map(|s| (s, Role::Code)))
}

// Only recognized business aliases may change a subject. Unrelated prefixes
// such as 旧 or 关联 must not expand a lookup for 机会点编码.
struct Field {
    subject: String,
    first: Role,
    paired: bool,
}

impl Field {
    fn parse(normalized: &str) -> Option<Self> {
        if let Some(field) = opportunity::parse(normalized) {
            let (first, paired) = match field {
                Opportunity::Code => (Role::Code, false),
                Opportunity::Name => (Role::Name, false),
                Opportunity::CodeName => (Role::Code, true),
                Opportunity::NameCode => (Role::Name, true),
            };
            return Some(Self {
                subject: "机会点".into(),
                first,
                paired,
            });
        }
        let mut label = normalized.to_owned();
        label.retain(|c| !c.is_whitespace());
        let (stem, last) = role(&label)?;
        let mut subject = stem.trim_end_matches('/');
        let mut first = last;
        if let Some((left, right)) = stem.rsplit_once(['/', '|', '、', '&', '\\']) {
            if let Some((prefix, part)) = role(left) {
                let prefix = prefix.trim_end_matches('/');
                if part != last && (right.is_empty() || prefix == right) {
                    subject = prefix;
                    first = part;
                }
            }
        }
        (!subject.is_empty()).then(|| Self {
            subject: subject.to_owned(),
            first,
            paired: first != last,
        })
    }
}

#[derive(Clone, Copy)]
enum Part {
    Whole,
    Pair { code_first: bool, requested: Role },
}

struct Columns {
    source: String,
    field: Option<Field>,
    explicit: HashSet<String>,
}

impl Columns {
    fn new(source: String, explicit: HashSet<String>) -> Self {
        let field = Field::parse(&source);
        Self {
            source,
            field,
            explicit,
        }
    }

    // A combined source normally identifies its entity by code. A manually
    // selected pure name column opts in to matching the name instead.
    fn role(&self, source: &Field) -> Role {
        if !source.paired {
            source.first
        } else if !self.explicit.is_empty()
            && self
                .explicit
                .iter()
                .all(|name| Field::parse(name).is_some_and(|f| !f.paired && f.first == Role::Name))
        {
            Role::Name
        } else {
            Role::Code
        }
    }
    fn source_part(&self) -> Part {
        self.field
            .as_ref()
            .filter(|f| f.paired)
            .map_or(Part::Whole, |f| Part::Pair {
                code_first: f.first == Role::Code,
                requested: self.role(f),
            })
    }
    fn target(&self, header: &str) -> Option<Part> {
        let name = normalized(header);
        let manual = !self.explicit.is_empty();
        if manual && !self.explicit.contains(&name) {
            return None;
        }
        if name == self.source && self.field.is_none() {
            return Some(Part::Whole);
        }
        let fallback = manual.then_some(Part::Whole);
        let Some(dest) = Field::parse(&name) else {
            return fallback;
        };
        let requested = match &self.field {
            Some(source) if manual || source.subject == dest.subject => self.role(source),
            None if manual => Role::Code,
            _ => return None,
        };
        if dest.paired {
            Some(Part::Pair {
                code_first: dest.first == Role::Code,
                requested,
            })
        } else {
            (manual || requested == dest.first).then_some(Part::Whole)
        }
    }
}

pub(crate) fn linked_targets(column: &str, names: &[String]) -> Vec<String> {
    if column.trim().is_empty() {
        return Vec::new();
    }
    let columns = Columns::new(normalized(column), HashSet::new());
    // Prefer a pure code/name when suggesting matches. The caller must
    // still confirm the selection when multiple columns are eligible.
    let mut whole = Vec::new();
    let mut pairs = Vec::new();
    for name in names {
        match columns.target(name) {
            Some(Part::Whole) => whole.push(name.clone()),
            Some(Part::Pair { .. }) => pairs.push(name.clone()),
            None => {}
        }
    }
    whole.extend(pairs);
    whole
}

// Split only designated compound fields. Preserve hyphens embedded in codes,
// spaces in names, and unaltered values when showing or exporting the row.
fn paired_part(value: &str, code_first: bool, requested: Role) -> Option<&str> {
    let split = |delim: fn(char) -> bool| {
        if code_first {
            value.split_once(delim)
        } else {
            value.rsplit_once(delim)
        }
    };
    // Match the boundary nearest the code. Delimiters inside the name
    // ("OP-002 - 东区 / 试点", "OP-005 - 北区，乙") are not boundaries.
    let sep = |c: char| c.is_whitespace() || matches!(c, '/' | '|' | '\\' | ';' | ',' | '、' | '—');
    let (left, right) = [('(', ')'), ('[', ']'), ('【', '】')]
        .into_iter()
        .find_map(|(open, close)| {
            if code_first {
                value
                    .strip_prefix(open)
                    .and_then(|v| v.split_once(close))
                    .or_else(|| {
                        value
                            .strip_suffix(close)?
                            .split_once(open)
                            .filter(|(code, _)| !code.trim().contains(sep))
                    })
            } else {
                value
                    .strip_suffix(close)
                    .and_then(|v| v.rsplit_once(open))
                    .or_else(|| {
                        value
                            .strip_prefix(open)?
                            .rsplit_once(close)
                            .filter(|(_, code)| !code.trim().contains(sep))
                    })
            }
        })
        .or_else(|| {
            split(sep).map(|(l, r)| {
                if code_first {
                    let r = r.trim_start_matches(sep);
                    (l, r.strip_prefix("- ").unwrap_or(r))
                } else {
                    let l = l.trim_end_matches(sep);
                    (l.strip_suffix(" -").unwrap_or(l), r)
                }
            })
        })?;
    Some(
        if code_first == (requested == Role::Code) {
            left
        } else {
            right
        }
        .trim(),
    )
}

impl Part {
    fn extract(self, value: &str) -> &str {
        match self {
            Self::Whole => value,
            Self::Pair {
                code_first,
                requested,
            } => paired_part(value, code_first, requested).unwrap_or(value),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Whole => "原值",
            Self::Pair {
                requested: Role::Code,
                ..
            } => "提取编码",
            Self::Pair {
                requested: Role::Name,
                ..
            } => "提取名称",
        }
    }
}

pub(crate) fn linked_preview(a: &Value) -> Value {
    let column = text(&a["column"]);
    let names = strings(&a["names"]);
    let manual: HashSet<_> = strings(&a["targets"])
        .iter()
        .map(|n| normalized(n))
        .collect();
    let columns = Columns::new(normalized(column), manual);
    let source = columns.source_part();
    let value = normalized(text(&a["value"]));
    let rules: Vec<_> = names
        .iter()
        .filter_map(|n| {
            columns
                .target(n)
                .map(|p| json!({"name":n,"rule":p.label()}))
        })
        .collect();
    json!({"key":source.extract(&value),"rule":source.label(),"targets":rules})
}

pub(super) fn alignment_key(column: &str, header: &str) -> impl Fn(&str) -> String {
    let part = Columns::new(normalized(header), HashSet::from([normalized(column)])).source_part();
    move |raw| {
        let value = normalized(raw);
        match part {
            Part::Whole => value,
            _ => part.extract(&value).to_owned(),
        }
    }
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
        let fields: HashSet<_> = list(targets).iter().map(|v| normalized(text(v))).collect();
        if fields.contains("") {
            return Err("联查目标列名不能为空".into());
        }
        let columns = Columns::new(column, fields);
        let value = columns.source_part().extract(&value).to_owned();
        if value.is_empty() {
            return Err("没有可联查的编码或名称，请检查混合列取值".into());
        }
        let blocks = match &input["blocks"] {
            Value::Null => None,
            Value::Array(_) => Some(input["blocks"].to_string()),
            _ => return Err("联查表块范围无效".into()),
        };
        Ok(Some(Self {
            file_id,
            block: text(&source["block"]).to_owned(),
            blocks,
            sheet: sheet.to_owned(),
            columns,
            value,
            exact,
            last_schema: String::new(),
            targets: Vec::new(),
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
                "SELECT EXISTS(SELECT 1 FROM active_rows WHERE file_id=?1 AND sheet_name=?2 AND (?3='' OR block_key=?3))",
                params![self.file_id, self.sheet,self.block],
                |r| r.get::<_, bool>(0),
            )?
        {
            clauses.push("0".into());
        } else {
            clauses.push("NOT (a.file_id=CAST(? AS INTEGER) AND a.sheet_name=? AND (?='' OR a.block_key=?))".into());
            params.extend([self.file_id.to_string(), self.sheet.clone(),self.block.clone(),self.block.clone()]);
            if let Some(blocks)=&self.blocks {
                clauses.push("(a.file_id,a.sheet_name,a.block_key) IN (SELECT json_extract(value,'$.fileId'), json_extract(value,'$.sheet'), json_extract(value,'$.block') FROM json_each(?))".into());
                params.push(blocks.clone());
            }
        }
        Ok(())
    }

    fn may_split(&self, c: &Connection, scope: &Value) -> Fallible<bool> {
        if !self.columns.explicit.is_empty() {
            return Ok(self
                .columns
                .explicit
                .iter()
                .any(|name| matches!(self.columns.target(name), Some(Part::Pair { .. }))));
        }
        if self.columns.field.is_none() {
            return Ok(false);
        }
        // Only inspect current target schemas. An unrelated workbook or a
        // staged version with a compound header must not disable exact FTS.
        let mut stmt = c.prepare(
            "SELECT s.headers_json FROM files f JOIN sheets s ON s.version_id=f.active_version_id
             WHERE NOT (f.id=?1 AND s.sheet_name=?2 AND (?4='' OR s.block_key=?4))
               AND (?3 IS NULL OR (f.id,s.sheet_name) IN (
                 SELECT json_extract(value,'$.fileId'),json_extract(value,'$.sheet') FROM json_each(?3)
               ))
             GROUP BY s.schema_hash",
        )?;
        let selected = (!scope.is_null()).then(|| scope.to_string());
        let mut rows = stmt.query(params![self.file_id, self.sheet, selected, self.block])?;
        while let Some(row) = rows.next()? {
            let headers: Vec<String> = serde_json::from_str(&row.get::<_, String>(0)?)?;
            if headers
                .iter()
                .any(|name| matches!(self.columns.target(name), Some(Part::Pair { .. })))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn fts(&self, c: &Connection, scope: &Value) -> Fallible<Option<String>> {
        // A whole-cell hash cannot find OP-001 inside "OP-001 / 北区项目".
        // Keep that fast path whenever no matching paired column exists.
        Ok(Query::Term {
            field: String::new(),
            value: self.value.clone(),
            exact: self.exact && !self.may_split(c, scope)?,
        }
        .fts())
    }

    pub fn accepts(&mut self, h: &mut Hit, pref: &Value, scope: &Value) -> bool {
        // The scan typically walks thousands of rows with identical headers.
        // Resolve aliases once per run. Never cache values or visibility rules.
        if h.schema.is_empty() || h.schema != self.last_schema {
            self.last_schema.clone_from(&h.schema);
            self.targets.clear();
            self.targets.extend(
                h.headers
                    .iter()
                    .enumerate()
                    .filter_map(|(i, name)| self.columns.target(name).map(|part| (i, part))),
            );
        }
        for &(i, part) in &self.targets {
            let Some(value) = h.values.get(i) else {
                continue;
            };
            if !query::allows(h, pref, scope, "", i) {
                continue;
            }
            let actual = normalized(value);
            let key = part.extract(&actual);
            let matched = if self.exact {
                key == self.value
            } else {
                key.contains(&self.value)
            };
            if matched {
                h.matched_columns.push(h.headers[i].clone());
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
        for (left, right) in [(source[0], source[1]), (source[1], source[0])] {
            let mut scoped = json!({"linkedCell":{"source":left,"column":"订单ID","value":lookup,
                "matchMode":"exact","blocks":[right]}});
            let page = command(&db, "search", scoped.clone())?;
            assert_eq!(page["total"], 1);
            assert_eq!(page["items"][0]["block"], right["block"]);
            scoped["linkedCell"]["blocks"] = json!([]);
            assert_eq!(command(&db, "search", scoped)?["total"], 0);
        }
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
        let mut link = LinkedCell::parse(&request).unwrap().unwrap();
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

    #[test]
    fn automatic_targets_require_the_same_subject_and_role() {
        let names = [
            "机会点编码",
            "机会点编号",
            "机会点 ＩＤ",
            "机会点名称",
            "机会点编/名称",
            "机会点编号／名称",
            "机会点 名称 / 编码",
            "机会点编码\n/机会点名称",
            "机会点 / 编码",
            "旧机会点编码",
            "机会点名称/项目编码",
            "合同编码/名称",
            "编码",
            "编号",
            "备注",
        ]
        .map(String::from);
        let expected = |indexes: &[usize]| {
            indexes
                .iter()
                .map(|&i| names[i].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            linked_targets(" 机会点编码 ", &names),
            expected(&[0, 1, 2, 8, 4, 5, 6, 7])
        );
        assert_eq!(
            linked_targets("机会点名称", &names),
            expected(&[3, 4, 5, 6, 7])
        );
        assert_eq!(linked_targets("编码", &names), expected(&[12]));
        assert!(linked_targets("  ", &names).is_empty());
        assert!(linked_targets("未知", &names).is_empty());
    }

    #[test]
    fn crm_opportunity_keys_keep_original_labels_and_manual_mappings() {
        let candidates = [
            "CRM 机会点名称 / 机会点编码",
            "机会点编码",
            "ＣＲＭ / 机会点 / 编号",
            "CRM 机会点名称",
            "关联机会点编码",
            "旧CRM 机会点编码",
            "合同编号",
            "CRM客户编码",
            "CRM 机会点名称/项目编码",
            "编码",
        ]
        .map(String::from);
        for source in [
            "CRM 机会点编码",
            "【ＣＲＭ】机会点ＩＤ",
            "商机代码",
            "机会点编码（CRM）",
            "CRM_Opportunity-Code",
        ] {
            assert_eq!(
                linked_targets(source, &candidates),
                [
                    candidates[1].clone(),
                    candidates[2].clone(),
                    candidates[0].clone()
                ]
            );
        }
        let manual = Columns::new(
            normalized("机会点编码"),
            HashSet::from([normalized(&candidates[1])]),
        );
        assert!(manual.target(&candidates[2]).is_none());
        assert!(manual.target(&candidates[1]).is_some());
    }

    #[test]
    fn crm_lookup_is_bidirectional_across_indexed_files() -> Res<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let db = dir.path().join("test.db");
        for (file, column) in [("A.csv", "CRM 机会点编码"), ("B.csv", "机会点编码")] {
            fs::write(
                dir.path().join(file),
                format!(
                    "{column},旧机会点编码,机会点名称\nＯＰ-００１,旧,甲\nOP-0012,OP-001,OP-001\n"
                ),
            )
            .map_err(err)?;
        }
        init(&db)?;
        sync(&db, Some(dir.path()), |_, _, _| {})?;
        let catalog = command(&db, "catalog", json!({}))?;
        assert_eq!(list(&catalog).len(), 2);
        for (source, target) in [(&catalog[0], &catalog[1]), (&catalog[1], &catalog[0])] {
            let args = json!({"linkedCell":{"source":source,"column":source["headers"][0],
                "value":"OP-001","matchMode":"exact"}});
            let page = command(&db, "search", args)?;
            assert_eq!(page["total"], 1);
            assert_eq!(page["items"][0]["file"], target["file"]);
            assert_eq!(
                page["items"][0]["matchedColumns"],
                json!([target["headers"][0]])
            );
            let names = command(
                &db,
                "linked_targets",
                json!({
                    "column":source["headers"][0], "names": target["headers"]
                }),
            )?;
            assert_eq!(names, json!([target["headers"][0]]));
            let mut args = json!({"source":source,"target":target});
            args["source"]["column"] = source["headers"][0].clone();
            args["target"]["column"] = names[0].clone();
            let compared = command(&db, "align", args)?;
            assert_eq!(compared["one"], 2);
            assert_eq!(compared["items"][0]["targetRow"], 2);
            assert_eq!(compared["items"][1]["targetRow"], 3);
        }
        Ok(())
    }

    #[test]
    fn opportunity_compound_keys_respect_name_punctuation_and_reverse_lookup() -> Res<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let db = dir.path().join("app.db");
        fs::write(dir.path().join("A.csv"),"CRM 机会点编码,客户\nOP-001,甲\nOP-002,乙\nOP-003,丙\nOP-004,丁\nOP-005,戊\n,己\nOP-999,庚\n").map_err(err)?;
        fs::write(dir.path().join("B.csv"),"机会点编/名称,合同\nOP-001 / 华北系统,HT-11\nOP-001/分期,HT-12\nOP-002 - 东区 / 试点,HT-21\nOP-003/OP-002、华南,HT-31\nOP-004,HT-41\nOP-005 - 北区，乙,HT-51\n,HT-61\n").map_err(err)?;
        init(&db)?;
        sync(&db, Some(dir.path()), |_, _, _| {})?;
        let cat = command(&db, "catalog", json!({}))?;
        let side = |file: &str| {
            list(&cat)
                .iter()
                .find(|s| text(&s["file"]) == file)
                .unwrap()
                .clone()
        };
        let (a, b) = (side("A.csv"), side("B.csv"));
        let preview = command(
            &db,
            "linked_preview",
            json!({"column":b["headers"][0],"value":"OP-002 - 东区 / 试点","names":a["headers"]}),
        )?;
        assert_eq!(preview["key"], "op-002");
        assert_eq!(preview["targets"][0]["name"], "CRM 机会点编码");
        for mode in ["contains", "exact"] {
            for (src, value, target_row) in [
                (&a, "OP-002", 4),
                (&a, "OP-005", 7),
                (&b, "OP-001 / 华北系统", 2),
                (&b, "OP-003/OP-002、华南", 4),
            ] {
                let page = command(
                    &db,
                    "search",
                    json!({"linkedCell":{"source":src,"column":src["headers"][0],"value":value,"matchMode":mode}}),
                )?;
                assert_eq!(page["total"], 1);
                assert_eq!(page["items"][0]["row"], target_row);
            }
        }
        let mut args = json!({"source":a,"target":b});
        args["source"]["column"] = a["headers"][0].clone();
        args["target"]["column"] = b["headers"][0].clone();
        let page = command(&db, "align", args)?;
        for (key, n) in [("one", 4), ("many", 1), ("none", 1), ("blank", 1)] {
            assert_eq!(page[key], n);
        }
        Ok(())
    }

    #[test]
    fn compound_values_keep_codes_and_names_separate() {
        let matches = |column: &str, value: &str, header: &str, actual: &str, visible: bool| {
            let request = json!({"linkedCell":{"source":{"fileId":1,"sheet":"A"},
              "column":column,"value":value,"matchMode":"exact"}});
            let mut link = LinkedCell::parse(&request).unwrap().unwrap();
            let mut hit = Hit {
                headers: vec![header.into()],
                values: vec![actual.into()],
                meta: json!({"hiddenCols":[0]}),
                ..Hit::default()
            };
            link.accepts(&mut hit, &Value::Null, &json!({"visibleOnly":visible}))
        };
        for (header, actual) in [
            ("ＣＲＭ / 机会点 / 编码／名称", "OP-001 / 北区 项目"),
            ("CRM 机会点名称 / 机会点编码", "北区 项目 / OP-001"),
            ("机会点编号／名称", " ＯＰ－００１ ／ 北区 项目 "),
            ("机会点名称/编码", "北区 项目（OP-001）"),
            ("机会点名称/机会点编码", "北区 项目 / OP-001"),
            ("机会点编/名称", "OP-001\r\n北区 项目"),
            ("机会点编号/名称", "【OP-001】北区 项目"),
            ("机会点编号/名称", "OP-001（北区 项目）"),
            ("机会点名称/编号", "【北区 项目】OP-001"),
            ("机会点编码/名称", "OP-001 北区 项目"),
        ] {
            assert!(matches("机会点编码", "op-001", header, actual, false));
            assert!(matches("机会点名称", "北区 项目", header, actual, false));
            assert!(!matches("机会点编码", "北区 项目", header, actual, false));
            assert!(!matches("机会点名称", "op-001", header, actual, false));
            assert!(!matches("机会点编码", "op-001", header, actual, true));
        }
        for actual in [
            "OP-0012 / 北区",
            "OP-001-2 / 北区",
            "OP-009 / OP-001",
            "旧 OP-001",
        ] {
            assert!(!matches(
                "机会点编码",
                "OP-001",
                "机会点编/名称",
                actual,
                false
            ));
        }
    }

    #[test]
    fn opportunity_lookup_matches_combined_values_across_indexed_sheets() -> Res<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let db = dir.path().join("test.db");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../samples/07_主表筛选与机会点联查");
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let catalog = command(&db, "catalog", json!({}))?;
        let file = &catalog[0]["fileId"];
        let targets = command(
            &db,
            "linked_targets",
            json!({
                "column":"机会点编码","names":["机会点编/名称","备注","机会点编码/名称"]
            }),
        )?;
        assert_eq!(targets, json!(["机会点编/名称", "机会点编码/名称"]));
        let mut args = json!({"linkedCell":{"source":{"fileId":file,"sheet":"A主表"},
            "column":"机会点编码","value":"OP-001","matchMode":"exact"}});
        let link = LinkedCell::parse(&args).map_err(err)?.unwrap();
        let connection = open(&db).map_err(err)?;
        assert!(link.may_split(&connection, &Value::Null).map_err(err)?);
        let scope = json!([{"fileId":file,"sheet":"A主表"}]);
        assert!(!link.may_split(&connection, &scope).map_err(err)?);
        drop(connection);
        let ids = |args: &Value| -> Res<Vec<String>> {
            let mut ids = selected(&db, args.clone())?
                .iter()
                .map(|h| h.values[1].clone())
                .collect::<Vec<_>>();
            ids.sort();
            Ok(ids)
        };
        assert_eq!(ids(&args)?, ["GJ-01", "MX-01", "MX-02"]);
        args["linkedCell"]["matchMode"] = "contains".into();
        assert_eq!(ids(&args)?, ["GJ-01", "GJ-02", "MX-01", "MX-02", "MX-03"]);
        args["linkedCell"]["matchMode"] = "exact".into();
        args["sheetScope"] = json!([{"fileId":file,"sheet":"B明细"}]);
        let page = command(&db, "search", args.clone())?;
        assert_eq!(page["total"], 2);
        assert_eq!(page["items"][0]["matchedColumns"], json!(["机会点编/名称"]));
        assert_eq!(page["items"][0]["values"][0], "OP-001 / 北区项目");
        args["linkedCell"]["targets"] = json!(["机会点编码"]);
        assert!(ids(&args)?.is_empty());
        args["linkedCell"]["targets"] = json!(["机会点编/名称"]);
        assert_eq!(ids(&args)?, ["MX-01", "MX-02"]);
        args["linkedCell"]["targets"] = json!([]);
        args["linkedCell"]["column"] = "机会点名称".into();
        args["linkedCell"]["value"] = "北区项目".into();
        assert_eq!(ids(&args)?, ["MX-01"]);
        Ok(())
    }
}
