//! Read-only spreadsheet import. Coordinates are always one-based, including after splitting a sheet.
mod editor;
mod private_grid;
pub(crate) use private_grid::private_blocks;
mod source;
mod xlsx;
use calamine::{open_workbook_auto, Data, Reader, SheetVisible};
pub use editor::{command, preview};
use serde::Deserialize;
use serde_json::{json, Value};
use source::Grid;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    path::Path,
};
use xlsx::Layout;

#[derive(Debug)]
pub struct Block {
    pub sheet: String,
    pub key: String,
    pub first_col: u32,
    pub header_row: u32,
    pub depth: u32,
    pub headers: Vec<String>,
    pub rows: Vec<(u32, Vec<String>)>,
    pub row_meta: HashMap<u32, Value>,
    pub key_columns: Vec<String>,
    pub meta: Value,
    pub last_row: u32,
}

fn io_error(e: io::Error) -> String {
    if matches!(e.raw_os_error(), Some(32 | 33)) {
        "文件被独占，请关闭表格后重试".into()
    } else {
        format!("无法只读打开文件，{e}")
    }
}
fn workbook_error(e: impl std::fmt::Display) -> String {
    let detail = e.to_string();
    let message = detail.to_ascii_lowercase();
    if message.contains("password") || message.contains("encrypt") {
        "加密或需要打开密码，已跳过".into()
    } else {
        format!("无法读取工作簿，{detail}")
    }
}

fn formatted(cell: &Data) -> String {
    match cell {
        Data::Empty => String::new(),
        Data::DateTime(t) if t.is_datetime() => t
            .as_datetime()
            .map(|dt| {
                if dt.time() == chrono::NaiveTime::MIN {
                    dt.date().to_string()
                } else {
                    dt.format("%Y-%m-%d %H:%M:%S").to_string()
                }
            })
            .unwrap_or_else(|| cell.to_string()),
        Data::DateTimeIso(s) => s.trim_end_matches("T00:00:00").replace('T', " "),
        Data::Float(f) if f.fract() != 0.0 && f.abs() < 1e12 => {
            // Excel stores at most 15 significant decimal digits.
            let places = (14. - f.abs().log10().floor()).clamp(0., 24.) as usize;
            if places == 24 {
                f.to_string()
            } else {
                format!("{f:.places$}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            }
        }
        _ => cell.to_string(),
    }
}

pub(crate) fn letters(mut n: u32) -> String {
    let mut s = String::new();
    while n > 0 {
        n -= 1;
        s.insert(0, (b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    s
}
fn is_label(v: &str) -> bool {
    !v.is_empty()
        && v.parse::<f64>().is_err()
        && chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").is_err()
}
fn header(rows: &[Vec<String>]) -> (usize, usize) {
    let width = rows[0].len();
    let mut chosen = None;
    let mut best = 0.0;
    for (r, row) in rows.iter().take(15).enumerate() {
        let cells: Vec<_> = row
            .iter()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .collect();
        let count = cells.len();
        let unique = cells.iter().collect::<HashSet<_>>().len();
        if count == 0 || (width > 1 && unique <= 1) {
            continue;
        }
        let text = cells.iter().filter(|v| is_label(v)).count() as f32 / count as f32;
        if text < 0.5 {
            continue;
        }
        let score =
            0.40 * count as f32 / width as f32 + 0.30 * text + 0.20 * unique as f32 / count as f32
                - 0.035 * r as f32
                + if rows
                    .get(r + 1)
                    .is_some_and(|next| next.iter().any(|v| !v.is_empty() && !is_label(v)))
                {
                    0.08
                } else {
                    0.
                };
        if score > best {
            best = score;
            chosen = Some(r);
        }
        if count == width && unique == width && text == 1.0 {
            break;
        }
    }
    match chosen {
        Some(i) => (i, 1),
        None => (0, 0),
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Rules {
    blocks: Vec<Rule>,
    include_hidden: bool,
    index_formula: bool,
    encoding: String,
    delimiter: String,
}
#[derive(Default, Deserialize, Clone)]
#[serde(default, rename_all = "camelCase")]
struct Rule {
    sheet: String,
    block_key: String,
    first_col: u32,
    last_col: u32,
    header_row: u32,
    depth: u32,
    last_row: u32,
    business_key_columns: Vec<String>,
    extend_rows: bool,
}
impl Rule {
    fn overlap(&self, b: &Self) -> bool {
        self.header_row <= b.last_row
            && b.header_row <= self.last_row
            && self.first_col <= b.last_col
            && b.first_col <= self.last_col
    }
}

pub fn parse(path: &Path) -> Result<Vec<Block>, String> {
    parse_with(path, &json!({}))
}
pub fn parse_with(path: &Path, rules: &Value) -> Result<Vec<Block>, String> {
    let cfg: Rules = if rules.is_null() {
        Rules::default()
    } else {
        serde_json::from_value(rules.clone()).map_err(|e| format!("解析规则无效，{e}"))?
    };
    let mut result = Vec::new();
    source::visit(path, &cfg, None, |g| {
        result.extend(g.blocks(&cfg, false)?);
        Ok(())
    })?;
    Ok(result)
}

// Deliver bounded row batches to the staging version while its workbook is open.
// Successful publication still swaps every sheet of a file in one transaction.
pub(crate) fn stream(
    path: &Path,
    rules: &Value,
    mut send: impl FnMut(Block, bool) -> Result<(), String>,
) -> Result<(), String> {
    let cfg: Rules = if rules.is_null() {
        Rules::default()
    } else {
        serde_json::from_value(rules.clone()).map_err(|e| format!("解析规则无效，{e}"))?
    };
    source::visit(path, &cfg, None, |g| g.emit(&cfg, false, true, &mut send))?;
    Ok(())
}

impl Grid {
    // A blank row may simply separate two records. Only split at a plausible new text header.
    fn regions(&self) -> Vec<Rule> {
        let mut parts = Vec::new();
        let mut previous = 0;
        let mut filled = 0;
        let mut blank = false;
        for (i, row) in self.data.iter().enumerate() {
            let count = row.iter().filter(|s| !s.trim().is_empty()).count();
            if count == 0 {
                blank = true;
                continue;
            }
            if !self.csv && blank && filled >= 2 && i + 1 < self.data.len() {
                let labels = self
                    .data
                    .iter()
                    .skip(i)
                    .take(3)
                    .find(|r| r.iter().filter(|s| !s.trim().is_empty()).count() >= 2);
                if labels.is_some_and(|r| {
                    r.iter()
                        .filter(|s| !s.trim().is_empty())
                        .all(|s| is_label(s))
                }) {
                    self.gutters(previous, i, &mut parts);
                    previous = i;
                    filled = 0;
                }
            }
            if count >= 2 {
                filled += 1
            }
            blank = false;
        }
        self.gutters(previous, self.data.len(), &mut parts);
        parts
    }
    fn gutters(&self, top: usize, end: usize, parts: &mut Vec<Rule>) {
        let rows = &self.data[top..end];
        let width = rows[0].len();
        let mut occupied = vec![false; width];
        for row in rows {
            for (used, cell) in occupied.iter_mut().zip(row) {
                *used |= !cell.trim().is_empty()
            }
        }
        let plausible = |a: usize, b: usize| {
            rows.iter()
                .take(15)
                .any(|r| r[a..b].iter().filter(|v| !v.trim().is_empty()).count() >= 2)
        };
        let mut push = |a: usize, b: usize| {
            if let Some(last) = rows
                .iter()
                .rposition(|r| r[a..b].iter().any(|s| !s.trim().is_empty()))
            {
                parts.push(Rule {
                    first_col: self.left + a as u32,
                    last_col: self.left + b as u32 - 1,
                    header_row: self.top + top as u32,
                    last_row: self.top + (top + last) as u32,
                    ..Rule::default()
                });
            }
        };
        let mut start = 0;
        if !self.csv {
            for i in 1..width {
                if occupied[i] && i > start + 2 && !occupied[i - 1] && width - i >= 2 {
                    let mut stop = i - 1;
                    while stop > start && !occupied[stop - 1] {
                        stop -= 1
                    }
                    if stop - start >= 2 && plausible(start, stop) && plausible(i, width) {
                        push(start, stop);
                        start = i;
                    }
                }
            }
        }
        push(start, width);
    }
    fn blocks(self, cfg: &Rules, preview: bool) -> Result<Vec<Block>, String> {
        let mut blocks = vec![];
        self.emit(cfg, preview, false, &mut |b, _| {
            blocks.push(b);
            Ok(())
        })?;
        Ok(blocks)
    }

    fn emit(
        mut self,
        cfg: &Rules,
        preview: bool,
        chunks: bool,
        send: &mut impl FnMut(Block, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.data.is_empty() {
            return Ok(());
        }
        let mut regions: Vec<_> = cfg
            .blocks
            .iter()
            .filter(|b| b.sheet == self.name && (b.header_row != 0 || b.first_col != 0))
            .cloned()
            .collect();
        let manual = !regions.is_empty();
        if !manual {
            regions = self.regions()
        }
        let mut seen = HashSet::new();
        for reg in &mut regions {
            if reg.extend_rows || reg.last_row == 0 {
                reg.last_row = self.bottom()
            }
            if reg.last_col == 0 {
                reg.last_col = self.right()
            }
            let top = reg.header_row;
            if top < self.top
                || reg.last_row > self.bottom()
                || top > reg.last_row
                || reg.depth > reg.last_row - top + 1
                || reg.first_col < self.left
                || reg.last_col > self.right()
                || reg.first_col > reg.last_col
            {
                return Err(format!(
                    "{} 的范围超出有效区域，请检查起止行列和表头层数",
                    reg.block_key
                ));
            }
            if manual
                && (reg.block_key.trim().is_empty()
                    || !seen.insert(reg.block_key.trim().to_owned()))
            {
                return Err("同一工作表内的表块名称须非空且不能重复".into());
            }
        }
        let mut merge_budget = 96usize * 1024 * 1024;
        for (i, reg) in regions.iter().enumerate() {
            if regions[..i].iter().any(|b| b.overlap(reg)) {
                return Err(format!("{} 与其他表块重叠，请重新划定", reg.block_key));
            }
            let left = reg.first_col;
            let top = reg.header_row;
            let mut grid: Vec<Vec<String>> = self.data
                [(top - self.top) as usize..=(reg.last_row - self.top) as usize]
                .iter_mut()
                .map(|r| {
                    if left == self.left && r.len() == (reg.last_col - left + 1) as usize {
                        return std::mem::take(r);
                    }
                    r[(left - self.left) as usize..=(reg.last_col - self.left) as usize]
                        .iter_mut()
                        .map(std::mem::take)
                        .collect()
                })
                .collect();
            let width = grid[0].len();
            let mut from = HashMap::new();
            let mut limit = grid.len() * width;
            for &((r, c), (last, end)) in &self.layout.merges {
                if r < top
                    || c < left
                    || last > reg.last_row
                    || end > reg.last_col
                    || last < r
                    || end < c
                {
                    continue;
                }
                if r - top < 5
                    && (end - c + 1) * 5 > width as u32 * 3
                    && end > c
                    && !(manual && r - top < reg.depth)
                {
                    continue;
                }
                let orig = grid[(r - top) as usize][(c - left) as usize].clone();
                if orig.is_empty() {
                    continue;
                }
                limit = limit
                    .checked_sub((last - r + 1) as usize * (end - c + 1) as usize)
                    .ok_or("合并范围过多")?;
                for y in r..=last {
                    for x in c..=end {
                        let target = &mut grid[(y - top) as usize][(x - left) as usize];
                        if target.is_empty() {
                            merge_budget =
                                merge_budget.checked_sub(orig.len() + 48).ok_or_else(|| {
                                    format!("{} 的合并区域展开后过大，请缩小合并范围", self.name)
                                })?;
                            target.clone_from(&orig);
                            from.insert((y, x), (r, c));
                        }
                    }
                }
            }
            let (mut start, mut depth) = if manual {
                (0, reg.depth as usize)
            } else {
                header(&grid)
            };
            while start > 0 && depth <= 4 {
                let prev = top + start as u32 - 1;
                let grouped = self.layout.merges.iter().any(|&((r, c), (_, end))| {
                    r == prev && c >= left && end <= reg.last_col && end > c
                });
                let labels: HashSet<_> = grid[start - 1]
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !grouped || labels.len() < 2 || !labels.iter().all(|s| is_label(s)) {
                    break;
                }
                start -= 1;
                depth += 1;
            }
            let header_row = top + start as u32;
            let key = if manual {
                reg.block_key.trim().to_string()
            } else {
                format!("{}{header_row}", letters(left))
            };
            let key_columns = cfg
                .blocks
                .iter()
                .find(|b| b.sheet == self.name && b.block_key.trim() == key)
                .map(|b| b.business_key_columns.clone())
                .unwrap_or_default();
            let headers = clean_headers(&grid[start..start + depth], left, width);
            if !preview && key_columns.iter().any(|k| !headers.contains(k)) {
                return Err(format!("表块 {key} 的识别字段已改变，请重新选择"));
            }
            let mut warnings = self.warnings.clone();
            if !manual && depth == 0 {
                warnings.push("未能确定表头，已保留全部数据行".into())
            }
            let mut initial = true;
            let make_block = || Block {
                sheet: self.name.clone(),
                key: key.clone(),
                first_col: left,
                header_row,
                depth: depth as u32,
                headers: headers.clone(),
                rows: vec![],
                row_meta: HashMap::new(),
                key_columns: key_columns.clone(),
                last_row: reg.last_row,
                meta: json!({"manual":manual,"warnings":warnings,"hiddenSheet":self.hidden,"indexFormula":cfg.index_formula}),
            };
            let mut block = make_block();
            let chunk_size = (50_000 / width.max(1)).clamp(1, 5000);
            let mut bytes = 0usize;
            for (i, row) in grid.into_iter().enumerate().skip(start + depth) {
                if row.iter().all(|s| s.trim().is_empty()) {
                    continue;
                }
                if chunks && (block.rows.len() >= chunk_size || bytes >= 4 * 1024 * 1024) {
                    send(block, initial)?;
                    initial = false;
                    block = make_block();
                    bytes = 0;
                }
                bytes += row.iter().map(String::len).sum::<usize>();
                let r = top + i as u32;
                if !preview {
                    block
                        .row_meta
                        .insert(r, self.row_info(r, left, &row, &from, cfg.index_formula));
                }
                block.rows.push((r, row));
            }
            if block.rows.is_empty() {
                warnings.push("表块没有可索引的数据行".into());
                block.meta["warnings"] = json!(warnings);
            }
            send(block, initial)?;
        }
        Ok(())
    }
}
fn clean_headers(grid: &[Vec<String>], left: u32, width: usize) -> Vec<String> {
    let mut taken = HashSet::new();
    let names: Vec<_> = (0..width)
        .map(|i| {
            let mut parts: Vec<_> = grid
                .iter()
                .map(|r| r[i].trim().replace(['\r', '\n'], ""))
                .filter(|s| !s.is_empty())
                .collect();
            parts.dedup();
            if parts.is_empty() {
                format!("列{}", letters(left + i as u32))
            } else {
                parts.join(" / ")
            }
        })
        .collect();
    let reserved: HashSet<_> = names.iter().cloned().collect();
    names
        .into_iter()
        .map(|base| {
            let mut name = base.clone();
            let mut n = 2;
            while taken.contains(&name) || (name != base && reserved.contains(&name)) {
                name = format!("{base}_{n}");
                n += 1;
            }
            taken.insert(name.clone());
            name
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(name: &str) -> Vec<Block> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../samples")
            .join(name);
        parse(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    #[test]
    fn business_fixtures() {
        let customer = sample("01_索引源/01_客户档案.xlsx");
        assert_eq!(customer[0].rows[0].1[0], "001234");
        assert_eq!(customer[0].rows[0].1[2], "123456789012345678");
        let contract = sample("01_索引源/02_合同台账.xlsx");
        let first = &contract[0];
        assert_eq!((first.header_row, first.depth, first.rows[0].0), (4, 1, 5));
        assert_eq!(first.rows[0].1[4], "120000");
        assert_eq!(first.rows[0].1[5], "2026-01-14");
        let project = sample("01_索引源/03_项目进度.xlsx");
        assert_eq!(project.len(), 2);
        assert_eq!(project[0].rows[1].1[0], "云岚科技有限公司");
        assert_eq!(project[1].depth, 2);
        let shipping = sample("01_索引源/04_发货明细.xlsx");
        assert_eq!(shipping[0].rows.len(), 245);
        let utf = sample("01_索引源/05_库存_UTF8.csv");
        let gb = sample("01_索引源/06_库存_GB18030.csv");
        assert_eq!(utf[0].rows[0].1[1], gb[0].rows[0].1[1]);
        assert!(utf[0].rows[1].1[4].contains('\n'));
        assert_eq!(gb[0].rows[1].1[4], "货架编码㐀段");
        let count: usize = [customer, contract, project, shipping, utf, gb]
            .into_iter()
            .flatten()
            .map(|b| b.rows.len())
            .sum();
        assert_eq!(count, 269);
    }

    #[test]
    fn parallel_blocks() {
        let page = sample("04_同页双表/同页双表.xlsx");
        assert_eq!(page.len(), 2);
        let (a, b) = (&page[0], &page[1]);
        assert_eq!((a.header_row, b.header_row, a.depth, b.depth), (2, 2, 2, 2));
        assert_eq!((a.first_col, b.first_col), (1, 10));
        assert_eq!((a.rows.len(), b.rows.len()), (4, 3));
        assert_eq!((a.rows[0].0, b.rows[0].0), (4, 4));
        assert_eq!(a.rows[1].1[2], "云岚科技有限公司");
        assert_eq!(b.rows[0].1[0], "000042");
        assert_eq!(b.rows[0].1[6], "2026-06-11");
        assert_eq!(a.rows[0].1[6], "5400");
        assert!(a
            .rows
            .iter()
            .all(|(_, values)| !values.iter().any(|v| v.contains("唐棠"))));
    }

    #[test]
    fn protected_and_broken_files_are_rejected() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("secret.xlsx");
        fs::write(&path, [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]).unwrap();
        assert!(parse(&path).unwrap_err().starts_with("加密"));
        fs::write(&path, b"invalid workbook").unwrap();
        assert!(parse(&path).is_err());
    }

    #[test]
    fn custom_regions_and_hidden_metadata() {
        use rust_xlsxwriter::{Format, Formula, Workbook};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("双层.xlsx");
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.write_string(1, 1, "编码")
            .unwrap()
            .write_string(1, 2, "比例")
            .unwrap()
            .write_string(1, 3, "金额")
            .unwrap();
        ws.write_number_with_format(2, 1, 42, &Format::new().set_num_format("000000"))
            .unwrap();
        ws.write_number_with_format(2, 2, 0.25, &Format::new().set_num_format("0.0%"))
            .unwrap();
        ws.write_formula(2, 3, Formula::new("=C3*100").set_result("25"))
            .unwrap();
        ws.set_row_hidden(2).unwrap().set_column_hidden(2).unwrap();
        ws.write_string(5, 1, "客户")
            .unwrap()
            .write_string(5, 2, "订单号")
            .unwrap();
        ws.write_string(6, 1, "王")
            .unwrap()
            .write_number(6, 2, 1)
            .unwrap();
        let ws = wb.add_worksheet();
        ws.set_hidden(true)
            .write_string(0, 0, "姓名")
            .unwrap()
            .write_string(1, 0, "周")
            .unwrap();
        wb.save(&path).unwrap();
        let blocks = parse(&path).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].rows[0].1, ["000042", "25.0%", "25"]);
        let info = &blocks[0].row_meta[&3];
        assert_eq!(info["hidden"], true);
        assert_eq!(info["hiddenCols"], json!([1]));
        assert_eq!(info["raw"][1], "0.25");
        assert_eq!(info["formulas"][2], "=C3*100");
        let mut cfg = json!({"includeHidden":true,"indexFormula":true,"blocks":[
          {"sheet":"Sheet1","blockKey":"报价","firstCol":2,"lastCol":4,"depth":1,"headerRow":2,"lastRow":3,"businessKeyColumns":["编码"]}
        ]});
        let p = preview(
            &path,
            &json!({"rules":cfg,"sheet":"Sheet1","left":2,"top":2}),
        )
        .unwrap();
        assert_eq!(p["cells"][0][0], "编码");
        assert_eq!(p["blocks"][0]["rows"], 1);
        assert_eq!(p["sheets"][1]["hidden"], true);
        let fixed = parse_with(&path, &cfg).unwrap();
        assert_eq!(fixed[0].key, "报价");
        assert_eq!(fixed[0].row_meta[&3]["indexFormula"], true);
        assert_eq!(fixed[1].meta["hiddenSheet"], true);
        let mut other = cfg["blocks"][0].clone();
        other["blockKey"] = "冲突".into();
        cfg["blocks"].as_array_mut().unwrap().push(other);
        assert!(parse_with(&path, &cfg).unwrap_err().contains("重叠"));
    }
    #[test]
    fn physical_and_logical_csv_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("多行.csv");
        fs::write(
            &path,
            "\u{feff}编号;备注\r\n001;\"一\r\n二\"\r\n\r\n002;三\r\n",
        )
        .unwrap();
        let opts = json!({"encoding":"utf8","delimiter":";"});
        let b = parse_with(&path, &opts).unwrap();
        assert_eq!(b[0].rows[0].1, ["001", "一\r\n二"]);
        assert_eq!(b[0].row_meta[&3]["physicalRow"], 5);
    }
    #[test]
    fn edit_then_reopen_source_rules() -> Result<(), String> {
        use crate::engine;
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("sample.db");
        let root = tmp.path().join("源");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("表.csv"), "标题\r\n编号,城市\r\n0001,成都\r\n").unwrap();
        engine::init(&db)?;
        engine::sync(&db, Some(&root), |_, _, _| {})?;
        let files = command(&db, "files", json!({}))?;
        let path = &files[0];
        let load = command(&db, "load", json!({"path":path}))?;
        let rules = json!({"blocks":[{"sheet":"CSV","blockKey":"国内","firstCol":1,"lastCol":2,"headerRow":2,"lastRow":3,"depth":1,"extendRows":true,"businessKeyColumns":["编号"]}]});
        let args = json!({"path":path,"before":load["rules"],"rules":rules});
        assert_eq!(
            command(&db, "preview", args.clone())?["blocks"][0]["headers"],
            json!(["编号", "城市"])
        );
        command(&db, "save", args.clone())?;
        assert!(command(&db, "save", args).is_err());
        engine::init(&db)?;
        assert_eq!(command(&db, "load", json!({"path":path}))?["rules"], rules);
        assert_eq!(engine::search(&db, "成都", 0, 10)?.items[0].block, "国内");
        Ok(())
    }
}
