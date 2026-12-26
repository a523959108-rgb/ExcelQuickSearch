//! Shared selection for the grid, copying and streamed XLSX reports.
use super::*;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FieldChanges {
    pub column: usize,
    pub changed_cells: usize,
    pub changes: usize,
    pub net: usize,
    pub restored: usize,
}

pub(super) struct CellChanges {
    pub count: usize,
    pub selected: bool,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Kind {
    #[default]
    All,
    Modified,
    Net,
    Restored,
    Rows,
    Pending,
}

#[derive(Default)]
pub(super) struct Selection {
    kind: Kind,
    field: Option<usize>,
    text: String,
    changes_only: bool,
}

impl Selection {
    pub fn parse(a: &Value, headers: &[String]) -> Fallible<Self> {
        let kind = match &a["changeKind"] {
            Value::Null => Kind::All,
            v if v == "all" => Kind::All,
            v if v == "modified" => Kind::Modified,
            v if v == "net" => Kind::Net,
            v if v == "restored" => Kind::Restored,
            v if v == "rows" => Kind::Rows,
            v if v == "pending" => Kind::Pending,
            _ => return Err("未知的版本差异类型，请重新筛选".into()),
        };
        let field = if a["changeField"].is_null() {
            None
        } else {
            if matches!(kind, Kind::Rows | Kind::Pending) {
                return Err("整行增删与待核对记录不能限定修改字段".into());
            }
            let name = a["changeField"].as_str().ok_or("请选择修改字段")?;
            Some(
                headers
                    .iter()
                    .position(|h| h == name)
                    .ok_or("修改字段已失效，请重新筛选")?,
            )
        };
        let text = match &a["filter"] {
            Value::Null => String::new(),
            Value::String(s) => query::fold(s.trim()),
            _ => return Err("请检查版本筛选条件".into()),
        };
        Ok(Self {
            kind,
            field,
            text,
            changes_only: yes(&a["changesOnly"]),
        })
    }
    pub fn describe(&self, headers: &[String], a: &Value) -> String {
        let label = match self.kind {
            Kind::All if self.field.is_none() => "全部差异与待核对",
            Kind::All | Kind::Modified => "字段有修改",
            Kind::Net => "首尾值不同",
            Kind::Restored => "曾还原",
            Kind::Rows => "整行增删",
            Kind::Pending => "待核对",
        };
        let mut parts = vec![label.to_owned()];
        if let Some(i) = self.field {
            parts.push(format!("字段「{}」", headers[i]));
        }
        if !self.text.is_empty() {
            parts.push(format!("记录包含「{}」", text(&a["filter"]).trim()));
        }
        parts.push("所有命中页，不含结构变化".to_owned());
        parts.join(" · ")
    }
    pub fn matches_text(&self, key: &str, values: &[Option<Vec<String>>]) -> bool {
        self.text.is_empty()
            || query::fold(key).contains(&self.text)
            || values
                .iter()
                .flatten()
                .flatten()
                .any(|s| query::fold(s).contains(&self.text))
    }
    pub fn includes_rows(&self) -> bool {
        self.field.is_none() && matches!(self.kind, Kind::All | Kind::Rows)
    }
    pub fn includes_pending(&self) -> bool {
        self.field.is_none() && matches!(self.kind, Kind::All | Kind::Pending)
    }
    pub fn includes_unchanged(&self) -> bool {
        self.field.is_none() && self.kind == Kind::All && !self.changes_only
    }
    pub fn includes_column(&self, column: usize) -> bool {
        self.field.is_none_or(|c| c == column) && !matches!(self.kind, Kind::Rows | Kind::Pending)
    }
    /// Called once per changed cell, not per transition. A numeric or empty
    /// value can be restored, but a missing row/column breaks the chain.
    pub fn cell(
        &self,
        column: usize,
        sources: &[Source],
        values: &[Option<Vec<String>>],
        summary: Option<&mut FieldChanges>,
    ) -> CellChanges {
        let (net, restored) =
            if summary.is_some() || matches!(self.kind, Kind::Net | Kind::Restored) {
                history(column, sources, values)
            } else {
                (false, false)
            };
        if let Some(field) = summary {
            field.changed_cells += 1;
            field.net += net as usize;
            field.restored += restored as usize;
        }
        let selected = self.includes_column(column)
            && match self.kind {
                Kind::Net => net,
                Kind::Restored => restored,
                _ => true,
            };
        CellChanges { count: 0, selected }
    }
}

fn history(column: usize, sources: &[Source], values: &[Option<Vec<String>>]) -> (bool, bool) {
    let mut series = sources
        .iter()
        .zip(values)
        .map(|(s, row)| row.as_ref()?.get(s.columns[column]?));
    let Some(Some(first)) = series.next() else {
        return (false, false);
    };
    let mut different = false;
    let mut restored = false;
    for next in series {
        let Some(value) = next else {
            // A return already observed before the gap remains verifiable.
            return (false, restored);
        };
        restored |= different && first == value;
        different = first != value;
    }
    (different, restored)
}
