//! Preserve absolute coordinates, original values, cached formulas and visible strings.
mod streamed;
use super::*;
use xlsx::{Mask, Pos};

// One byte per cell, instead of a pointer/length pair for each kind.
#[derive(Copy, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Empty,
    Number,
    Text,
    // Preserve numeric storage even when a style requests a text display.
    #[serde(rename = "text")]
    NumericText,
    Percent,
    Boolean,
    Error,
    Date,
    Datetime,
}

#[derive(Default)]
pub(super) struct Grid {
    pub name: String,
    pub top: u32,
    pub left: u32,
    pub hidden: bool,
    pub layout: Layout,
    pub data: Vec<Vec<String>>,
    pub warnings: Vec<String>,
    pub physical: Vec<u64>,
    pub csv: bool,
    kinds: Vec<Vec<Kind>>,
    raw: HashMap<Pos, String>,
    formulas: HashMap<Pos, String>,
}
impl Grid {
    pub fn bottom(&self) -> u32 {
        self.top + self.data.len() as u32 - 1
    }
    pub fn right(&self) -> u32 {
        self.left + self.data.first().map_or(0, Vec::len) as u32 - 1
    }
    pub fn row_info(
        &self,
        r: u32,
        left: u32,
        values: &[String],
        from: &HashMap<Pos, Pos>,
        index: bool,
    ) -> Value {
        let mut entry = json!({});
        if self.csv {
            entry["physicalRow"] = self.physical[(r - 1) as usize].into();
            return entry;
        }
        if self.hidden {
            entry["hiddenSheet"] = true.into()
        }
        if self.layout.hidden_rows.contains(&r) {
            entry["hidden"] = true.into()
        }
        let mut types = Vec::with_capacity(values.len());
        let mut formulas = Vec::new();
        let mut raw = Vec::new();
        let mut hidden = Vec::new();
        let mut inherited = Vec::new();
        let mut warnings = Vec::new();
        for (i, v) in values.iter().enumerate() {
            let col = left + i as u32;
            if self.layout.hidden_cols.contains(&col) {
                hidden.push(i)
            }
            let addr = (r, col);
            let src = from.get(&addr).copied().unwrap_or(addr);
            if src != addr {
                inherited.push(i)
            }
            let kind = self.kinds[(src.0 - self.top) as usize][(src.1 - self.left) as usize];
            if let Some(original) = self.raw.get(&src) {
                raw.resize(values.len(), None);
                raw[i] = Some(original);
            }
            let number = self
                .raw
                .get(&src)
                .map(String::as_str)
                .unwrap_or(v)
                .trim_start_matches('-');
            if matches!(kind, Kind::Number | Kind::NumericText | Kind::Percent)
                && number.len() > 15
                && number.bytes().all(|c| c.is_ascii_digit())
            {
                warnings.push(format!(
                    "{}{r} 的数字超过 15 位，请核实原表精度",
                    letters(col)
                ));
            }
            types.push(kind);
            if let Some(f) = self.formulas.get(&src) {
                formulas.resize(values.len(), "");
                formulas[i] = f.as_str();
                if v == "无保存结果" {
                    warnings.push(format!("{}{r} 公式没有保存结果", letters(col)))
                }
            }
        }
        entry["types"] = json!(types);
        if !raw.is_empty() {
            entry["raw"] = json!(raw)
        }
        if !hidden.is_empty() {
            entry["hiddenCols"] = json!(hidden)
        }
        if !inherited.is_empty() {
            entry["inherited"] = json!(inherited)
        }
        if !warnings.is_empty() {
            entry["warnings"] = json!(warnings)
        }
        if !formulas.is_empty() {
            entry["formulas"] = json!(formulas);
            if index {
                entry["indexFormula"] = true.into()
            }
        }
        entry
    }
}
fn read_csv(path: &Path, rules: &Rules) -> Result<Grid, String> {
    let bytes = fs::read(path).map_err(io_error)?;
    let raw = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let encoding = match rules.encoding.to_ascii_lowercase().as_str() {
        "utf-8" | "utf8" => encoding_rs::UTF_8,
        "gbk" | "gb18030" => encoding_rs::GB18030,
        "" | "auto"
            if bytes.starts_with(&[0xef, 0xbb, 0xbf]) || std::str::from_utf8(raw).is_ok() =>
        {
            encoding_rs::UTF_8
        }
        "" | "auto" => encoding_rs::GB18030,
        _ => return Err("CSV 编码应选择 UTF-8 或 GB18030".into()),
    };
    let decoded = encoding
        .decode_without_bom_handling_and_without_replacement(raw)
        .ok_or_else(|| format!("无法将 CSV 解码为 {}，请手选编码", encoding.name()))?;
    if decoded.contains('\0') {
        return Err("CSV 包含空字符，请转换为 UTF-8".into());
    }
    let delimiter = match rules.delimiter.as_str() {
        "" | "," => b',',
        "\t" | "\\t" => b'\t',
        "|" => b'|',
        ";" => b';',
        _ => return Err("请使用逗号、分号、制表符或竖线分隔 CSV".into()),
    };
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(decoded.as_bytes());
    let mut sheet = Grid {
        name: "CSV".into(),
        top: 1,
        left: 1,
        csv: true,
        ..Grid::default()
    };
    let mut width = 0;
    let mut physical = 1u64;
    let mut last = 0;
    for rec in rdr.records() {
        let row = rec.map_err(|e| format!("CSV 解析失败，{e}"))?;
        // Reader positions may include leading blank lines or the LF part of a CRLF.
        let bytes = decoded.as_bytes();
        let mut offset = row.position().map_or(0, |p| p.byte() as usize);
        while matches!(bytes.get(offset), Some(b'\r' | b'\n')) {
            offset += 1
        }
        for k in last..offset {
            if bytes[k] == b'\n' || (bytes[k] == b'\r' && bytes.get(k + 1) != Some(&b'\n')) {
                physical += 1
            }
        }
        last = offset;
        sheet.physical.push(physical);
        width = width.max(row.len());
        if width > 16384 || width.saturating_mul(sheet.data.len() + 1) > 30_000_000 {
            return Err("CSV 行列数过大，请检查分隔符或分拆文件".into());
        }
        sheet.data.push(row.iter().map(str::to_owned).collect());
    }
    for row in &mut sheet.data {
        row.resize_with(width, String::new)
    }
    Ok(sheet)
}

fn convert(cell: &Data, mask: Option<&Mask>) -> (Kind, String) {
    let mut s = formatted(cell);
    let kind = match cell {
        Data::Int(_) | Data::Float(_) => match mask {
            Some(Mask::Zero(n)) if s.bytes().all(|c| c.is_ascii_digit()) => {
                s = format!("{s:0>width$}", width = *n);
                Kind::NumericText
            }
            Some(Mask::Percent(n)) => {
                if let Ok(v) = s.parse::<f64>() {
                    s = format!("{:.*}%", *n, v * 100.0)
                }
                Kind::Percent
            }
            Some(Mask::Text) => Kind::NumericText,
            _ => Kind::Number,
        },
        Data::Bool(_) => Kind::Boolean,
        Data::Empty => Kind::Empty,
        Data::Error(_) => Kind::Error,
        Data::DateTime(_) | Data::DateTimeIso(_) if s.contains(':') => Kind::Datetime,
        Data::DateTime(_) | Data::DateTimeIso(_) => Kind::Date,
        _ => Kind::Text,
    };
    (kind, s)
}
pub(super) fn visit(
    path: &Path,
    rules: &Rules,
    preview: Option<&str>,
    mut process: impl FnMut(Grid) -> Result<(), String>,
) -> Result<Vec<Value>, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext == "csv" {
        process(read_csv(path, rules)?)?;
        return Ok(vec![json!({"name":"CSV","hidden":false})]);
    }
    if !matches!(ext.as_str(), "xlsx" | "xlsm" | "xls" | "xlsb" | "ods") {
        return Err("不支持该文件格式".into());
    }
    let mut magic = [0; 8];
    fs::File::open(path)
        .map_err(io_error)?
        .read_exact(&mut magic)
        .map_err(io_error)?;
    if matches!(ext.as_str(), "xlsx" | "xlsm" | "xlsb")
        && magic == [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]
    {
        return Err("加密或需要打开密码，已跳过".into());
    }
    let mut book = open_workbook_auto(path).map_err(workbook_error)?;
    let mut package = if matches!(ext.as_str(), "xlsx" | "xlsm") {
        Some(xlsx::Package::open(path)?)
    } else {
        None
    };
    let names: Vec<_> = book
        .sheets_metadata()
        .iter()
        .filter(|s| s.typ == calamine::SheetType::WorkSheet)
        .map(|s| (s.name.clone(), s.visible != SheetVisible::Visible))
        .collect();
    let selected = preview.and_then(|p| {
        names
            .iter()
            .find(|(name, _)| p == name)
            .or_else(|| names.iter().find(|(_, h)| !*h))
            .or_else(|| names.first())
    });
    for (name, hidden) in &names {
        if selected.is_some_and(|s| s.0 != *name)
            || (preview.is_none() && *hidden && !rules.include_hidden)
        {
            continue;
        }
        let mut grid = Grid {
            name: name.clone(),
            hidden: *hidden,
            top: 1,
            left: 1,
            ..Grid::default()
        };
        if let Some(p) = &mut package {
            grid.layout = p.layout(name)?
        } else {
            grid.warnings.push(
                "此格式不能完整还原补零格式、隐藏行列及部分公式缓存，建议另存为 XLSX 核对".into(),
            );
            if let calamine::Sheets::Xls(ref b) = book {
                grid.layout.merges = b
                    .worksheet_merge_cells(name)
                    .unwrap_or_default()
                    .iter()
                    .map(|m| ((m.start.0 + 1, m.start.1 + 1), (m.end.0 + 1, m.end.1 + 1)))
                    .collect();
            } else {
                grid.warnings.push("此格式无法恢复合并范围".into())
            }
        }
        if let calamine::Sheets::Xlsx(ref mut xlsx) = book {
            streamed::read(xlsx, &mut grid)?;
            process(grid)?;
            continue;
        }
        let range = book.worksheet_range(name).map_err(workbook_error)?;
        let formulas = if package.is_none() || grid.layout.has_formulas {
            book.worksheet_formula(name).unwrap_or_else(|_| {
                grid.warnings
                    .push("部分公式表达式无法读取，已保存的单元格值仍可检索".into());
                calamine::Range::empty()
            })
        } else {
            calamine::Range::empty()
        };
        let Some((sr, sc)) = range
            .start()
            .into_iter()
            .chain(formulas.start())
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
        else {
            grid.warnings.push("工作表为空".into());
            process(grid)?;
            continue;
        };
        let (er, ec) = range
            .end()
            .into_iter()
            .chain(formulas.end())
            .fold((sr, sc), |a, b| (a.0.max(b.0), a.1.max(b.1)));
        if u64::from(er - sr + 1) * u64::from(ec - sc + 1) > 30_000_000 {
            return Err(format!(
                "{name} 数据区域过大，请拆分工作表或清理远端空白格式"
            ));
        }
        grid.top = sr + 1;
        grid.left = sc + 1;
        for r in sr..=er {
            let mut row = Vec::with_capacity((ec - sc + 1) as usize);
            let mut kinds = Vec::with_capacity(row.capacity());
            for c in sc..=ec {
                let pos = (r + 1, c + 1);
                let cell = range.get_value((r, c)).unwrap_or(&Data::Empty);
                let (mut kind, mut value) = convert(cell, grid.layout.styles.get(&pos));
                if let Some(f) = formulas.get_value((r, c)).filter(|s| !s.is_empty()) {
                    grid.formulas
                        .insert(pos, format!("={}", f.trim_start_matches('=')));
                    if matches!(cell, Data::Empty) {
                        kind = Kind::Error;
                        value = "无保存结果".into()
                    }
                }
                if !matches!(cell, Data::Empty | Data::String(_)) && value != cell.to_string() {
                    grid.raw.insert(pos, cell.to_string());
                }
                row.push(value);
                kinds.push(kind);
            }
            grid.data.push(row);
            grid.kinds.push(kinds);
        }
        drop(formulas);
        drop(range);
        process(grid)?;
    }
    Ok(names
        .into_iter()
        .map(|(name, hidden)| json!({"name":name,"hidden":hidden}))
        .collect())
}
