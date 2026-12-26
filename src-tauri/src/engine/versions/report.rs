//! Write selected adjacent transitions directly from the comparison pass. No paging
//! through the webview and no second in-memory copy of the difference set.
use super::*;
use rust_xlsxwriter::{Format, Workbook};
use tempfile::NamedTempFile;

#[derive(Default)]
pub(super) struct Report {
    book: Workbook,
    counts: [u32; 5],
    versions: Vec<String>,
    keys: String,
}

impl Report {
    fn add_sheet(&mut self, title: &str, fields: &[&str]) -> Fallible<()> {
        let ws = self.book.add_worksheet_with_constant_memory();
        ws.set_name(title)?.set_freeze_panes(1, 0)?;
        let style = Format::new().set_bold().set_background_color(0xe1f2ef);
        for (j, header) in fields.iter().enumerate() {
            let width = match *header {
                "完整路径" | "原行数据" | "原表列顺序" | "筛选范围" => 54.0,
                _ => 23.0,
            };
            ws.set_column_width(j as u16, width)?;
            ws.write_string_with_format(0, j as u16, *header, &style)?;
        }
        Ok(())
    }
    pub(super) fn setup(
        &mut self,
        a: &Value,
        sources: &[Source],
        headers: &[String],
        changes: &[Structure],
        scope: Option<&str>,
    ) -> Fallible<()> {
        let mut fields = vec!["版本", "完整路径", "工作表", "表块", "对应主字段"];
        if scope.is_some() {
            fields.push("筛选范围");
        }
        fields.push("原表列顺序");
        self.add_sheet("版本来源", &fields)?;
        self.add_sheet(
            "字段修改",
            &[
                "前版",
                "后版",
                "主字段",
                "键值",
                "字段",
                "修改前",
                "修改后",
                "前版行号",
                "后版行号",
            ],
        )?;
        self.add_sheet(
            "整行增删",
            &[
                "前版",
                "后版",
                "主字段",
                "键值",
                "操作",
                "原表版本",
                "原表行号",
                "原行数据",
            ],
        )?;
        self.add_sheet("结构变化", &["前版", "后版", "操作", "字段"])?;
        self.add_sheet(
            "待核对",
            &["版本", "主字段", "键值", "原因", "原表行号", "原行数据"],
        )?;
        let keys = strings(&a["keys"]);
        self.keys = if keys.is_empty() {
            "原表行号".into()
        } else {
            keys.join(" + ")
        };
        for (i, (s, spec)) in sources.iter().zip(list(&a["sources"])).enumerate() {
            let path = &s.file.as_ref().ok_or("临时解锁的内容不能导出")?.path;
            let file = Path::new(path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            let name = format!("V{} {} · {}", i + 1, file, text(&spec["sheet"]));
            let actual = if spec["mappedKeys"].is_null() {
                keys.clone()
            } else {
                strings(&spec["mappedKeys"])
            };
            let mut original = vec![""; s.width];
            for (header, index) in headers.iter().zip(&s.columns) {
                if let Some(j) = index {
                    original[*j] = keys
                        .iter()
                        .position(|k| k == header)
                        .map_or(header.as_str(), |p| actual[p].as_str());
                }
            }
            let fields = if actual.is_empty() {
                self.keys.clone()
            } else {
                actual.join(" + ")
            };
            let original = serde_json::to_string(&original)?;
            let mut row = vec![
                name.as_str(),
                path,
                text(&spec["sheet"]),
                text(&spec["block"]),
                &fields,
            ];
            row.extend(scope);
            row.push(&original);
            self.push(0, &row)?;
            self.versions.push(name);
        }
        // Schema changes have no row or value to match against.
        if scope.is_some() {
            return Ok(());
        }
        for item in changes {
            let i = item.version;
            self.push(
                3,
                &[
                    &self.versions[i - 1].clone(),
                    &self.versions[i].clone(),
                    if item.added {
                        "新增字段"
                    } else {
                        "删除字段"
                    },
                    item.field,
                ],
            )?;
        }
        Ok(())
    }
    fn push(&mut self, sheet: usize, values: &[&str]) -> Fallible<()> {
        let n = self.counts[sheet] + 1;
        if n >= 1_048_576 {
            return Err("单类差异超过工作表上限，请减少对比版本".into());
        }
        let ws = self.book.worksheet_from_index(sheet)?;
        // Split unusually long row snapshots into adjacent text cells, keeping
        // columns preceding the snapshot stable and never interpreting formulas.
        let mut col = 0u16;
        for (i, value) in values.iter().enumerate() {
            let mut rest = *value;
            while rest.len() > 32767 {
                let Some((end, _)) = rest.char_indices().nth(32767) else {
                    break;
                };
                if i + 1 != values.len() {
                    return Err("单个差异字段超出 Excel 长度限制".into());
                }
                ws.write_string(n, col, &rest[..end])?;
                rest = &rest[end..];
                col += 1;
            }
            ws.write_string(n, col, rest)?;
            col += 1;
        }
        self.counts[sheet] = n;
        Ok(())
    }
    pub(super) fn pending(
        &mut self,
        key: &str,
        row: &Row,
        data: &[String],
        missing: bool,
    ) -> Fallible<()> {
        self.push(
            4,
            &[
                &self.versions[row.version].clone(),
                &self.keys.clone(),
                key,
                if missing {
                    "主字段为空"
                } else {
                    "主字段在某版重复"
                },
                &row.number.to_string(),
                &serde_json::to_string(data)?,
            ],
        )
    }
    pub(super) fn row(
        &mut self,
        key: &str,
        i: usize,
        added: bool,
        number: u32,
        row: &[String],
    ) -> Fallible<()> {
        self.push(
            2,
            &[
                &self.versions[i].clone(),
                &self.versions[i + 1].clone(),
                &self.keys.clone(),
                key,
                if added { "新增" } else { "删除" },
                &self.versions[i + added as usize].clone(),
                &number.to_string(),
                &serde_json::to_string(row)?,
            ],
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn change(
        &mut self,
        key: &str,
        i: usize,
        field: &str,
        old: &str,
        new: &str,
        before: u32,
        after: u32,
    ) -> Fallible<()> {
        self.push(
            1,
            &[
                &self.versions[i].clone(),
                &self.versions[i + 1].clone(),
                &self.keys.clone(),
                key,
                field,
                old,
                new,
                &before.to_string(),
                &after.to_string(),
            ],
        )
    }
}

pub(crate) fn export(
    db: &Path,
    path: &Path,
    args: &Value,
    check_export: impl Fn() -> Res<()>,
) -> Res<usize> {
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("xlsx"))
        || path.exists()
    {
        return Err("请选择尚不存在的 XLSX 文件".into());
    }
    if list(&args["sources"]).iter().any(|s| yes(&s["memoryOnly"])) {
        return Err("临时解锁的内容不能导出".into());
    }
    if !args["dbId"].is_string() || !args["revision"].is_i64() {
        return Err("请先完成版本对比".into());
    }
    if !args["exportScope"].is_null()
        && args["exportScope"] != "all"
        && args["exportScope"] != "filtered"
    {
        return Err("请选择导出全部差异或筛选差异".into());
    }
    let task = ticket();
    let mut book = Report::default();
    {
        let mut c = open(db).map_err(err)?;
        let tx = c.transaction().map_err(err)?;
        compare(&tx, args, task, Some(&mut book)).map_err(err)?;
    }
    check_export()?;
    if args["exportScope"] == "filtered" && book.counts[1..].iter().all(|n| *n == 0) {
        return Err("当前筛选没有可导出的差异或待核对记录".into());
    }
    let mut tmp = NamedTempFile::new_in(path.parent().ok_or("请选择保存目录")?).map_err(err)?;
    let metadata_columns = if args["exportScope"] == "filtered" {
        7
    } else {
        6
    };
    for (i, columns) in [metadata_columns, 9, 8, 4, 6].into_iter().enumerate() {
        if book.counts[i] > 0 {
            book.book
                .worksheet_from_index(i)
                .map_err(err)?
                .autofilter(0, 0, book.counts[i], columns - 1)
                .map_err(err)?;
        }
    }
    book.book.save_to_writer(tmp.as_file_mut()).map_err(err)?;
    tmp.as_file().sync_all().map_err(err)?;
    let c = open(db).map_err(err)?;
    revision(&c, args).map_err(err)?;
    sources(&c, args).map_err(err)?;
    check(task).map_err(err)?;
    check_export()?;
    tmp.persist_noclobber(path).map_err(err)?;
    Ok(book.counts[1..].iter().map(|&n| n as usize).sum())
}
