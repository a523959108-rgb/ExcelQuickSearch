//! Shared preview and output source. Preview carries only a bounded sample to the WebView.
//! An exported result is re-selected at the same library revision before any file is created.
use super::*;
use crate::{database, engine, parser::letters};
use rust_xlsxwriter::{ExcelDateTime, Format, FormatBorder, Workbook};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
static CANCEL: AtomicU64 = AtomicU64::new(0);
static WRITTEN: AtomicU64 = AtomicU64::new(0);

#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Record {
    headers: Vec<String>,
    values: Vec<String>,
    types: Vec<String>,
    meta: Value,
    file: String,
    sheet: String,
    block: String,
    first_col: u32,
    row: u32,
    state: String,
    input_row: Option<usize>,
    stale: bool,
    note: String,
    matched_keywords: Vec<String>,
    schema: String,
    #[serde(skip)]
    group: usize,
}
#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Settings {
    format: String,
    merged: bool,
    extras: Vec<String>,
    order: HashMap<String, Vec<String>>,
    rename: HashMap<String, HashMap<String, String>>,
    names: HashMap<String, String>,
    merged_name: String,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Request {
    args: Option<Value>,
    rows: Vec<Record>,
    settings: Settings,
    format: String,
    stamp: String,
}
struct Group {
    id: String,
    headers: Vec<String>,
    name: String,
    indices: Vec<usize>,
}
struct Data {
    groups: Vec<Group>,
    rows: Vec<Record>,
}
fn revision(db: &Path) -> Result<String> {
    let c = database::connect(db)?;
    c.query_row("SELECT db_id || '-' || revision FROM app_meta", [], |r| {
        r.get(0)
    })
    .map_err(err)
}
fn read(db: &Path, req: &mut Request) -> Result<Data> {
    let rows = if let Some(args) = req.args.take() {
        let hits = engine::selected(db, args)?;
        hits.into_iter()
            .map(|h| Record {
                headers: h.headers,
                values: h.values,
                types: h.types,
                meta: h.meta,
                file: h.file,
                sheet: h.sheet,
                block: h.block,
                first_col: h.first_col,
                row: h.row,
                state: h.state,
                stale: h.stale,
                input_row: h.input_row,
                note: h.note,
                matched_keywords: h.matched_keywords,
                schema: h.schema,
                group: 0,
            })
            .collect()
    } else {
        std::mem::take(&mut req.rows)
    };
    group(rows)
}
fn group(mut rows: Vec<Record>) -> Result<Data> {
    if rows.is_empty() {
        return Err("当前范围没有可导出的记录".into());
    }
    let mut index = HashMap::new();
    let mut groups: Vec<Group> = vec![];
    for (n, r) in rows.iter_mut().enumerate() {
        if r.headers.is_empty() || r.headers.len() != r.values.len() {
            return Err("选区中的字段数量与列头不一致，请刷新重选".into());
        }
        let id = if r.schema.is_empty() {
            json!(r.headers).to_string()
        } else {
            std::mem::take(&mut r.schema)
        };
        let i = *index.entry(id.clone()).or_insert_with(|| {
            let name = match id.as_str() {
                "reconcile-main" => "回填主表".to_string(),
                "reconcile-detail" => "回填明细".to_string(),
                _ if !r.sheet.is_empty() => r.sheet.clone(),
                _ => "查询结果".into(),
            };
            groups.push(Group {
                id,
                name,
                headers: r.headers.clone(),
                indices: vec![],
            });
            groups.len() - 1
        });
        r.group = i;
        let g = &mut groups[i];
        if g.headers != r.headers {
            for h in &r.headers {
                if !g.headers.contains(h) {
                    g.headers.push(h.clone())
                }
            }
        }
        g.indices.push(n);
    }
    Ok(Data { groups, rows })
}
pub(crate) fn command(db: &Path, op: &str, args: Value) -> Result<Value> {
    match op {
        "export_progress" => Ok(json!(WRITTEN.load(Ordering::Relaxed))),
        "export_cancel" => {
            CANCEL.fetch_add(1, Ordering::AcqRel);
            engine::cancel_all();
            Ok(Value::Null)
        }
        "export_preview" => {
            let ticket = CANCEL.load(Ordering::Acquire);
            WRITTEN.store(0, Ordering::Relaxed);
            let stamp = revision(db)?;
            let data = read(db, &mut serde_json::from_value(args).map_err(err)?)?;
            writing(ticket)?;
            if revision(db)? != stamp {
                return Err("索引已变化，请重新预览".into());
            }
            let groups:Vec<_>=data.groups.iter().map(|g|{
                let sample:Vec<_>=g.indices.iter().take(6).map(|&n|&data.rows[n]).collect();
                json!({"id":g.id,"name":g.name,"headers":g.headers,"count":g.indices.len(),"sample":sample})
            }).collect();
            let first: Vec<_> = data
                .rows
                .iter()
                .take(6)
                .map(|r| json!({"record":r,"group":data.groups[r.group].id}))
                .collect();
            Ok(
                json!({"stamp":stamp,"groups":groups,"total":data.rows.len(),"first":first,
                "hasKeywords":data.rows.iter().any(|r|!r.matched_keywords.is_empty()),
                "hasNotes":data.rows.iter().any(|r|!r.note.is_empty()),"stale":data.rows.iter().filter(|r|r.stale).count()}),
            )
        }
        "export_templates" | "export_save" | "export_remove" => {
            let c = database::connect(db)?;
            let name = args["name"].as_str().unwrap_or_default().trim();
            if op != "export_templates" && name.is_empty() {
                return Err("请填写模板名称".into());
            }
            if op == "export_save" {
                let settings: Settings =
                    serde_json::from_value(args["settings"].clone()).map_err(err)?;
                let body = serde_json::to_string(&settings).map_err(err)?;
                c.execute("INSERT OR REPLACE INTO preferences(category,name,body_json,updated_ms) VALUES('export_template',?1,?2,unixepoch()*1000)",rusqlite::params![name,body]).map_err(err)?;
            }
            if op == "export_remove" {
                c.execute(
                    "DELETE FROM preferences WHERE category='export_template' AND name=?1",
                    [name],
                )
                .map_err(err)?;
            }
            let mut statement=c.prepare("SELECT name,body_json FROM preferences WHERE category='export_template' ORDER BY updated_ms DESC, name").map_err(err)?;
            let mut result = statement.query([]).map_err(err)?;
            let mut templates = vec![];
            while let Some(r) = result.next().map_err(err)? {
                let cfg: Value =
                    serde_json::from_str(&r.get::<_, String>(1).map_err(err)?).map_err(err)?;
                templates.push(json!({"name":r.get::<_,String>(0).map_err(err)?,"settings":cfg}));
            }
            Ok(json!(templates))
        }
        _ => Err("无法识别导出操作".into()),
    }
}
pub fn export_book(db: &Path, path: &Path, request: Value) -> Result<usize> {
    let ticket = CANCEL.load(Ordering::Acquire);
    WRITTEN.store(0, Ordering::Relaxed);
    let mut req: Request = serde_json::from_value(request).map_err(err)?;
    if req.stamp != revision(db)? {
        return Err("索引已变化，请重新预览后保存".into());
    }
    let data = read(db, &mut req)?;
    if req.stamp != revision(db)? {
        return Err("索引已变化，请重新预览后保存".into());
    }
    if req.format != req.settings.format {
        return Err("导出文件类型与预览不符".into());
    }
    publish(path, &data, &req.settings, ticket, Some(db))?;
    Ok(data.rows.len())
}
pub(super) fn simple(
    path: &Path,
    headers: &[String],
    rows: &[Vec<String>],
    format: &str,
) -> Result<()> {
    let items = rows
        .iter()
        .map(|r| Record {
            headers: headers.to_vec(),
            values: r.clone(),
            ..Record::default()
        })
        .collect();
    publish(
        path,
        &group(items)?,
        &Settings {
            format: format.into(),
            ..Settings::default()
        },
        CANCEL.load(Ordering::Acquire),
        None,
    )
}

struct Sheet {
    name: String,
    headers: Vec<String>,
    indices: Vec<usize>,
    // Physical output position -> source field, by original schema.
    mapping: HashMap<usize, Vec<Option<String>>>,
    extras: Vec<String>,
}
fn unique_name(raw: &str, names: &mut HashSet<String>) -> String {
    let clean: String = raw
        .chars()
        .map(|v| {
            if "\\/?*[]:".contains(v) || v.is_control() {
                '_'
            } else {
                v
            }
        })
        .collect();
    let clean = clean.trim().trim_matches('\'').trim();
    let base = if clean.is_empty() || clean.eq_ignore_ascii_case("history") {
        "数据表"
    } else {
        clean
    };
    for i in 1.. {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!("_{i}")
        };
        let mut len = suffix.len();
        let mut name: String = base
            .chars()
            .take_while(|c| {
                len += c.len_utf16();
                len <= 31
            })
            .collect();
        name = name.trim_end_matches('\'').to_string() + &suffix;
        if names.insert(name.to_lowercase()) {
            return name;
        }
    }
    unreachable!()
}
fn plan(data: &Data, settings: &Settings) -> Result<Vec<Sheet>> {
    let mut sheets = vec![];
    let mut names = HashSet::new();
    let sets: Vec<Vec<usize>> = if settings.merged {
        vec![(0..data.groups.len()).collect()]
    } else {
        (0..data.groups.len()).map(|i| vec![i]).collect()
    };
    for group in sets {
        let mut headers = vec![];
        let mut mappings = HashMap::new();
        for &i in &group {
            let g = &data.groups[i];
            let selected = settings.order.get(&g.id).unwrap_or(&g.headers);
            if selected.is_empty() {
                return Err("每张数据表至少需要一列".into());
            }
            let mut map = HashMap::new();
            for col in selected {
                if !g.headers.contains(col) {
                    return Err(format!("数据已变化，缺少列「{col}」"));
                }
                let name = settings
                    .rename
                    .get(&g.id)
                    .and_then(|m| m.get(col))
                    .map_or(col.as_str(), String::as_str)
                    .trim();
                if name.is_empty() || map.insert(name.to_string(), col.clone()).is_some() {
                    return Err(format!("{} 中的输出列头不能为空或重名，请调整列头", g.name));
                }
                if !headers.iter().any(|h| h == name) {
                    headers.push(name.to_owned())
                }
            }
            mappings.insert(i, map);
        }
        let mapping: HashMap<usize, Vec<Option<String>>> = mappings
            .into_iter()
            .map(|(i, m)| (i, headers.iter().map(|h| m.get(h).cloned()).collect()))
            .collect();
        for h in &settings.extras {
            let mut title = h.clone();
            while headers.contains(&title) {
                title.push_str("_来源")
            }
            headers.push(title)
        }
        let (raw, indices) = if settings.merged {
            (
                settings.merged_name.as_str(),
                (0..data.rows.len()).collect::<Vec<_>>(),
            )
        } else {
            let g = &data.groups[group[0]];
            (
                settings.names.get(&g.id).unwrap_or(&g.name).as_str(),
                g.indices.clone(),
            )
        };
        let limit = if settings.format == "xlsx" {
            1_048_575
        } else {
            usize::MAX
        };
        for chunk in indices.chunks(limit) {
            sheets.push(Sheet {
                name: unique_name(raw, &mut names),
                headers: headers.clone(),
                indices: chunk.to_vec(),
                mapping: mapping.clone(),
                extras: settings.extras.clone(),
            });
        }
    }
    Ok(sheets)
}
#[derive(Default)]
struct Cell<'a> {
    text: Cow<'a, str>,
    kind: &'a str,
    raw: Option<&'a str>,
}
impl Sheet {
    fn values<'a>(&self, r: &'a Record) -> Vec<Cell<'a>> {
        let mut fields: Vec<Cell> = self.mapping[&r.group]
            .iter()
            .map(|name| {
                let Some(i) = name
                    .as_ref()
                    .and_then(|k| r.headers.iter().position(|h| h == k))
                else {
                    return Cell::default();
                };
                Cell {
                    text: Cow::Borrowed(&r.values[i]),
                    kind: r.types.get(i).map_or("text", String::as_str),
                    raw: r.meta["raw"][i].as_str(),
                }
            })
            .collect();
        for h in &self.extras {
            let text = match h.as_str() {
                "来源文件" => r.file.clone(),
                "工作表" => r.sheet.clone(),
                "表块" => r.block.clone(),
                "原始坐标" if r.row > 0 => format!("{}{}", letters(r.first_col), r.row),
                "命中关键词" => r.matched_keywords.join("、"),
                "备注" => r.note.clone(),
                "来源状态" => if r.stale {
                    "旧版本"
                } else {
                    match r.state.as_str() {
                        "ok" => "正常",
                        s => s,
                    }
                }
                .into(),
                "原序号" => r.input_row.map(|n| n.to_string()).unwrap_or_default(),
                _ => String::new(),
            };
            fields.push(Cell {
                text: Cow::Owned(text),
                ..Cell::default()
            })
        }
        fields
    }
}
fn writing(ticket: u64) -> Result<()> {
    if ticket != CANCEL.load(Ordering::Acquire) {
        Err("已取消导出".into())
    } else {
        Ok(())
    }
}
fn csv_file(file: &mut File, data: &Data, s: &Sheet, ticket: u64) -> Result<()> {
    file.write_all(b"\xef\xbb\xbf").map_err(err)?;
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(file);
    w.write_record(s.headers.iter().map(|h| literal(h).into_owned()))
        .map_err(err)?;
    for &n in &s.indices {
        writing(ticket)?;
        WRITTEN.fetch_add(1, Ordering::Relaxed);
        w.write_record(
            s.values(&data.rows[n])
                .iter()
                .map(|c| literal(&c.text).into_owned()),
        )
        .map_err(err)?;
    }
    w.flush().map_err(err)
}
fn xlsx(
    file: &mut File,
    data: &Data,
    sheets: &[Sheet],
    ticket: u64,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let mut wb = Workbook::new();
    let head = Format::new()
        .set_bold()
        .set_background_color(0xF3F4F6)
        .set_border(FormatBorder::Thin)
        .set_text_wrap();
    let text = Format::new().set_num_format("@").set_text_wrap();
    let number = Format::new().set_text_wrap();
    let percent = Format::new().set_num_format("0.00%");
    let date = Format::new().set_num_format("yyyy-mm-dd");
    let datetime = Format::new().set_num_format("yyyy-mm-dd hh:mm:ss");
    for s in sheets {
        if s.headers.len() > 16384 {
            return Err(format!(
                "工作表「{}」有 {} 列，超过 16,384 列",
                s.name,
                s.headers.len()
            )
            .into());
        }
        let ws = wb.add_worksheet_with_constant_memory();
        ws.set_name(&s.name)?;
        ws.set_freeze_panes(1, 0)?;
        ws.autofilter(0, 0, s.indices.len() as u32, (s.headers.len() - 1) as u16)?;
        let mut widths = vec![10; s.headers.len()];
        let headers = s
            .headers
            .iter()
            .map(|v| Cell {
                text: Cow::Borrowed(v.as_str()),
                ..Cell::default()
            })
            .collect::<Vec<_>>();
        for (i, row) in std::iter::once(headers)
            .chain(s.indices.iter().map(|&n| s.values(&data.rows[n])))
            .enumerate()
        {
            writing(ticket)?;
            if i > 0 {
                WRITTEN.fetch_add(1, Ordering::Relaxed);
            }
            for (j, c) in row.iter().enumerate() {
                let v = c.text.as_ref();
                if v.encode_utf16().count() > 32767 {
                    return Err(format!(
                        "「{}」的 {}{} 超过 32,767 字符，请缩短内容或导出 CSV",
                        s.name,
                        letters(j as u32 + 1),
                        i + 1
                    )
                    .into());
                }
                let w = v
                    .lines()
                    .map(|line| {
                        line.chars()
                            .map(|c| if c.is_ascii() { 1 } else { 2 })
                            .sum::<usize>()
                    })
                    .max()
                    .unwrap_or(0);
                widths[j] = widths[j].max((w + if i == 0 { 4 } else { 2 }).min(50));
                let r = i as u32;
                let col = j as u16;
                let digits = v.trim();
                let code = digits.bytes().all(|b| b.is_ascii_digit())
                    && (digits.len() >= 11 || digits.starts_with('0') && digits.len() > 1);
                if i == 0 {
                    ws.write_string_with_format(r, col, v, &head)?;
                    continue;
                }
                if !code {
                    if matches!(c.kind, "number" | "percent") {
                        let raw = if c.kind == "percent" {
                            c.raw.unwrap_or(v)
                        } else {
                            v
                        };
                        if let Ok(n) = raw.parse::<f64>() {
                            if n.is_finite() {
                                ws.write_number_with_format(
                                    r,
                                    col,
                                    n,
                                    if c.kind == "percent" {
                                        &percent
                                    } else {
                                        &number
                                    },
                                )?;
                                continue;
                            }
                        }
                    } else if matches!(c.kind, "date" | "datetime") {
                        if let Ok(dt) = ExcelDateTime::parse_from_str(v) {
                            ws.write_datetime_with_format(
                                r,
                                col,
                                &dt,
                                if c.kind == "date" { &date } else { &datetime },
                            )?;
                            continue;
                        }
                    } else if c.kind == "boolean" {
                        if let Ok(b) = v.to_lowercase().parse::<bool>() {
                            ws.write_boolean_with_format(r, col, b, &number)?;
                            continue;
                        }
                    }
                }
                ws.write_string_with_format(r, col, v, &text)?;
            }
        }
        for (j, w) in widths.into_iter().enumerate() {
            ws.set_column_width(j as u16, w as f64)?;
        }
    }
    wb.save_to_writer(file)?;
    Ok(())
}
fn publish(
    path: &Path,
    data: &Data,
    settings: &Settings,
    ticket: u64,
    db: Option<&Path>,
) -> Result<()> {
    let fmt = settings.format.as_str();
    if !matches!(fmt, "xlsx" | "csv")
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case(fmt))
    {
        return Err("文件扩展名与导出格式不一致".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let sheets = plan(data, settings)?;
    let mut files = vec![];
    for (i, sheet) in sheets.iter().enumerate() {
        writing(ticket)?;
        let target = if i == 0 {
            path.to_path_buf()
        } else {
            parent.join(format!("{stem}_{}.csv", i + 1))
        };
        if target.exists() {
            return Err(format!(
                "目标文件 {} 已存在，请另选文件名",
                target.display()
            ));
        }
        let mut tmp =
            NamedTempFile::new_in(parent).map_err(|e| format!("无法创建临时文件，{e}"))?;
        if fmt == "csv" {
            csv_file(tmp.as_file_mut(), data, sheet, ticket)?
        } else {
            xlsx(tmp.as_file_mut(), data, &sheets, ticket).map_err(err)?
        }
        tmp.as_file_mut().sync_all().map_err(err)?;
        files.push((tmp, target));
        if fmt == "xlsx" {
            break;
        }
    }
    writing(ticket)?;
    if let Some(db) = db.filter(|_| files.len() > 1) {
        let c = database::connect(db)?;
        let mut stmt = c
            .prepare("SELECT root_path FROM workspaces WHERE enabled=1")
            .map_err(err)?;
        let roots = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(err)?;
        if roots.iter().any(|s| {
            parent
                .ancestors()
                .any(|p| p.to_string_lossy().to_lowercase() == s.to_lowercase())
        }) {
            for (_, target) in files.iter().skip(1) {
                engine::exclude(db, target)?
            }
        }
    }
    let mut published: Vec<PathBuf> = vec![];
    for (tmp, target) in files {
        if let Err(e) = tmp.persist_noclobber(&target) {
            for p in published {
                let _ = std::fs::remove_file(p);
            }
            return Err(format!("保存失败，请检查文件名或选择其他目录。{}", e.error));
        }
        published.push(target);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser;

    #[test]
    fn full_export_workflow() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("d.db");
        engine::init(&db).unwrap();
        let rows = json!([
            {"schema":"a","sheet":"清单","headers":["编号","金额","日期","隐去"],"values":["001234","12.3","2026-07-08","不可见"],"types":["text","number","date","text"],"firstCol":27,"row":47,"matchedKeywords":["1234"]},
            {"schema":"b","sheet":"第二表","headers":["账号","负责人"],"values":["123456789012345678","=1+2"],"stale":true,"note":"核实"}
        ]);
        let mut req = json!({"rows":rows,"format":"xlsx","settings":{
            "format":"xlsx","order":{"a":["日期","金额","编号"]},"rename":{"b":{"账号":"编号"}},
            "extras":["原始坐标"],"names":{"a":"清单?A", "b":"清单:A"}
        }});
        let p = parser::command(&db, "export_preview", req.clone()).unwrap();
        assert_eq!(p["total"], 2);
        assert_eq!(p["stale"], 1);
        assert_eq!(p["hasKeywords"], true);
        assert_eq!(p["hasNotes"], true);
        let templates = command(
            &db,
            "export_save",
            json!({"name":"合同","settings":req["settings"]}),
        )
        .unwrap();
        assert_eq!(templates[0]["settings"]["order"]["a"][1], "金额");
        assert_eq!(
            command(&db, "export_remove", json!({"name":"合同"})).unwrap(),
            json!([])
        );
        req["stamp"] = p["stamp"].clone();
        let path = tmp.path().join("测试.xlsx");
        assert_eq!(export_book(&db, &path, req.clone()).unwrap(), 2);
        let items = parser::parse(&path).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].sheet, "清单_A");
        assert_eq!(items[1].sheet, "清单_A_2");
        assert_eq!(items[0].rows[0].1, ["2026-07-08", "12.3", "001234", "AA47"]);
        assert_eq!(
            items[0].row_meta[&2]["types"],
            json!(["date", "number", "text", "text"])
        );
        assert_eq!(items[1].rows[0].1[..2], ["123456789012345678", "=1+2"]);
        req["settings"]["merged"] = true.into();
        req["settings"]["mergedName"] = "汇总".into();
        let merged = tmp.path().join("汇总.xlsx");
        assert_eq!(export_book(&db, &merged, req.clone()).unwrap(), 2);
        let m = parser::parse(&merged).unwrap();
        assert_eq!(m[0].headers, ["日期", "金额", "编号", "负责人", "原始坐标"]);
        assert_eq!(m[0].rows[1].1, ["", "", "123456789012345678", "=1+2", ""]);
        req["format"] = "csv".into();
        req["settings"]["format"] = "csv".into();
        req["settings"]["merged"] = false.into();
        let csv = tmp.path().join("测试.csv");
        let second = tmp.path().join("测试_2.csv");
        std::fs::write(&second, "保留").unwrap();
        assert!(export_book(&db, &csv, req.clone()).is_err());
        assert!(!csv.exists());
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "保留");
        let csv = tmp.path().join("结果.csv");
        export_book(&db, &csv, req.clone()).unwrap();
        let s = std::fs::read_to_string(tmp.path().join("结果_2.csv")).unwrap();
        assert!(s.starts_with('\u{feff}') && s.contains("'=1+2"));
        req["stamp"] = "stale".into();
        assert!(export_book(&db, &tmp.path().join("过期.csv"), req)
            .unwrap_err()
            .contains("索引已变化"));
    }
    #[test]
    fn duplicate_headers_rejected_and_long_sheet_names_are_safe() {
        let data = group(vec![Record {
            headers: vec!["客户".into(), "项目".into()],
            values: vec!["一".into(), "二".into()],
            schema: "g".into(),
            ..Default::default()
        }])
        .unwrap();
        let mut s = Settings::default();
        s.rename
            .insert("g".into(), HashMap::from([("项目".into(), "客户".into())]));
        assert!(plan(&data, &s).is_err());
        let mut used = HashSet::new();
        for _ in 0..4 {
            let name = unique_name(&"清单📜".repeat(20), &mut used);
            assert!(name.encode_utf16().count() <= 31)
        }
        assert_eq!(used.len(), 4);
    }
    #[test]
    fn live_selection_exports_filtered_rows_beyond_first_page() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("sample.db");
        engine::init(&db)?;
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../samples/01_索引源");
        engine::sync(&db, Some(&src), |_, _, _| {})?;
        let args = json!({"query":"批次青禾","filters":[{"column":"地区","value":"华东","exact":true}],
            "sort":{"column":"发货编号","desc":true},"limit":1,"selection":{"all":true}});
        let preview = command(&db, "export_preview", json!({"args":args}))?;
        assert_eq!(preview["total"], 49);
        let id = preview["groups"][0]["id"].as_str().unwrap();
        let file = tmp.path().join("发货.xlsx");
        let n = export_book(
            &db,
            &file,
            json!({"args":args,"stamp":preview["stamp"],"format":"xlsx",
            "settings":{"format":"xlsx","order":{(id):["地区","发货编号","件数"]}}}),
        )?;
        assert_eq!(n, 49);
        let result = parser::parse(&file)?;
        assert_eq!(result[0].headers, ["地区", "发货编号", "件数"]);
        assert_eq!(result[0].rows[0].1, ["华东", "FH-245", "5"]);
        assert_eq!(result[0].rows[48].1, ["华东", "FH-005", "5"]);
        Ok(())
    }
}
