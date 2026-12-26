//! Export the complete filtered view through the standard, revision-bound
//! writer. Neither the WebView nor the export preview stores a joined table.
use super::*;

pub(super) struct Export<'a> {
    emit: &'a mut dyn FnMut(Hit) -> Res<()>,
    headers: Vec<String>,
    names: Vec<String>,
    left: Vec<usize>,
    right: Vec<usize>,
    stale: bool,
    target_only: bool,
    sheet: &'static str,
}

fn columns(side: &Side, names: &Value) -> Fallible<Vec<usize>> {
    if names.is_null() {
        return Ok((0..side.headers.len()).collect());
    }
    let mut seen = HashSet::new();
    let mut cols = vec![];
    for name in list(names) {
        let index = side
            .headers
            .iter()
            .position(|v| Some(v.as_str()) == name.as_str())
            .ok_or("导出列已变化，请重新比对")?;
        if !seen.insert(index) {
            return Err("导出列不能重复".into());
        }
        cols.push(index);
    }
    if cols.is_empty() {
        return Err("请选择要导出的列".into());
    }
    Ok(cols)
}

impl<'a> Export<'a> {
    pub fn new(
        a: &Value,
        left: &Side,
        right: &Side,
        emit: &'a mut dyn FnMut(Hit) -> Res<()>,
    ) -> Fallible<Self> {
        let l = columns(left, &a["sourceColumns"])?;
        let r = columns(right, &a["targetColumns"])?;
        let names: Vec<_> = list(&a["checks"])
            .iter()
            .map(|field| {
                let (x, y) = (text(&field["source"]), text(&field["target"]));
                if x == y {
                    x.to_owned()
                } else {
                    format!("{x} → {y}")
                }
            })
            .collect();
        let target_only = yes(&a["uniqueTargets"]) && names.is_empty();
        let mut headers = vec![];
        if !target_only {
            headers.push(
                if yes(&a["source"]["splitSource"]) {
                    "主表序号"
                } else {
                    "主表行号"
                }
                .to_owned(),
            );
            headers.extend(l.iter().map(|&i| format!("主表 · {}", left.headers[i])));
            headers.push("匹配情况".into());
            if !names.is_empty() {
                headers.push("核对结果".into());
                headers.push("差异字段".into());
            }
        }
        headers.push(
            if yes(&a["target"]["splitSource"]) {
                "目标序号"
            } else {
                "目标行号"
            }
            .to_owned(),
        );
        headers.extend(r.iter().map(|&i| format!("目标 · {}", right.headers[i])));
        let sheet = if a["status"] == "different" {
            "核对差异"
        } else {
            "批量比对"
        };
        Ok(Self {
            emit,
            headers,
            names,
            left: l,
            right: r,
            stale: left.stale || right.stale,
            target_only,
            sheet,
        })
    }

    pub fn push(
        &mut self,
        h: &Hit,
        row: Option<u32>,
        right: &[String],
        status: &str,
        fields: &checks::Fields,
    ) -> Fallible<()> {
        let mut values = Vec::with_capacity(self.headers.len());
        if !self.target_only {
            values.push(h.row.to_string());
            values.extend(self.left.iter().map(|&i| h.values[i].clone()));
            let label = match status {
                "one" => "匹配单条",
                "many" => "匹配多条",
                "none" => "未匹配",
                _ => "主键空",
            };
            values.push(label.into());
            if fields.enabled() {
                if row.is_some() {
                    let (verdict, changed) = fields.compare(&h.values, right);
                    let text = match verdict {
                        "same" => "一致",
                        "bothBlank" => "双方全空",
                        _ => "有差异",
                    };
                    values.push(text.into());
                    values.push(
                        changed
                            .iter()
                            .map(|&i| self.names[i].as_str())
                            .collect::<Vec<_>>()
                            .join("、"),
                    );
                } else {
                    values.push("未核对".into());
                    values.push(String::new());
                }
            }
        }
        values.push(row.map(|n| n.to_string()).unwrap_or_default());
        values.extend(
            self.right
                .iter()
                .map(|&i| right.get(i).cloned().unwrap_or_default()),
        );
        (self.emit)(Hit {
            sheet: self.sheet.into(),
            headers: self.headers.clone(),
            values,
            stale: self.stale,
            state: "ok".into(),
            ..Hit::default()
        })?;
        Ok(())
    }
}
