//! Read-only spreadsheet import. Coordinates are always one-based, including after splitting a sheet.
mod xlsx;
use calamine::{open_workbook_auto, Data, Reader, SheetVisible};
use std::{
    collections::HashSet,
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

pub fn parse(path: &Path) -> Result<Vec<Block>, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ext == "csv" {
        return parse_csv(path);
    }
    if !matches!(ext.as_str(), "xlsx" | "xlsm" | "xls" | "xlsb" | "ods") {
        return Err("不支持该文件格式".into());
    }
    // Encrypted OOXML is stored in a compound file instead of a ZIP package.
    let mut magic = [0u8; 8];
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
    let mut blocks = Vec::new();
    let names: Vec<_> = book
        .sheets_metadata()
        .iter()
        .filter(|s| s.visible == SheetVisible::Visible && s.typ == calamine::SheetType::WorkSheet)
        .map(|s| s.name.clone())
        .collect();
    for name in names {
        let range = book.worksheet_range(&name).map_err(workbook_error)?;
        let Some((sr, sc)) = range.start() else {
            continue;
        };
        let (top, left) = (sr + 1, sc + 1);
        let layout = match &mut package {
            Some(p) => p.layout(&name)?,
            None => Layout::default(),
        };
        let mut grid: Vec<Vec<String>> = range
            .rows()
            .enumerate()
            .map(|(i, r)| {
                r.iter()
                    .enumerate()
                    .map(|(j, c)| {
                        let mut s = formatted(c);
                        if matches!(c, Data::Float(_) | Data::Int(_))
                            && s.bytes().all(|d| d.is_ascii_digit())
                        {
                            if let Some(&width) =
                                layout.padding.get(&(top + i as u32, left + j as u32))
                            {
                                s = format!("{s:0>width$}");
                            }
                        }
                        s
                    })
                    .collect()
            })
            .collect();
        drop(range);
        fill_merges(&mut grid, top, left, &layout)?;
        blocks.extend(split(&name, grid, top, left, &layout));
    }
    Ok(blocks)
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

fn parse_csv(path: &Path) -> Result<Vec<Block>, String> {
    let bytes = fs::read(path).map_err(io_error)?;
    let raw = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let decoded = if let Ok(utf) = std::str::from_utf8(raw) {
        std::borrow::Cow::Borrowed(utf)
    } else {
        encoding_rs::GB18030
            .decode_without_bom_handling_and_without_replacement(raw)
            .ok_or_else(|| "无法将 CSV 解码为 UTF-8 或 GB18030".to_string())?
    };
    if decoded.contains('\0') {
        return Err("CSV 包含空字符，请转换为 UTF-8".into());
    }
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(decoded.as_bytes());
    let mut grid = Vec::new();
    let mut width = 0;
    for rec in rdr.records() {
        let row = rec.map_err(|e| format!("CSV 解析失败，{e}"))?;
        width = width.max(row.len());
        grid.push(row.iter().map(str::to_owned).collect::<Vec<_>>());
    }
    if width == 0 {
        return Ok(vec![]);
    }
    if width > 16384 || width.saturating_mul(grid.len()) > 30_000_000 {
        return Err("CSV 行列数过大，请检查分隔符或分拆文件".into());
    }
    for row in &mut grid {
        row.resize_with(width, String::new);
    }
    Ok(vec![make_block("CSV", grid, 1, 1, &Layout::default())])
}

fn fill_merges(
    grid: &mut [Vec<String>],
    top: u32,
    left: u32,
    layout: &Layout,
) -> Result<(), String> {
    let width = grid[0].len() as u32;
    let height = grid.len() as u32;
    let mut remaining = usize::try_from(width)
        .unwrap_or(0)
        .saturating_mul(grid.len());
    for &((r, c), (last, end)) in &layout.merges {
        if r < top || c < left || r - top >= height || c - left >= width || last < r || end < c {
            continue;
        }
        let src = &grid[(r - top) as usize][(c - left) as usize];
        if src.is_empty() || (r - top < 5 && (end - c + 1) * 5 > width * 3 && end > c) {
            continue;
        }
        let value = src.clone();
        let (r1, r2, c1, c2) = (
            (r - top) as usize,
            (last - top + 1).min(height) as usize,
            (c - left) as usize,
            (end - left + 1).min(width) as usize,
        );
        remaining = remaining
            .checked_sub((r2 - r1) * (c2 - c1))
            .ok_or("合并范围重叠过多")?;
        for row in &mut grid[r1..r2] {
            for target in &mut row[c1..c2] {
                if target.is_empty() {
                    target.clone_from(&value);
                }
            }
        }
    }
    Ok(())
}

fn split(
    name: &str,
    mut grid: Vec<Vec<String>>,
    top: u32,
    left: u32,
    layout: &Layout,
) -> Vec<Block> {
    // Only split a continuous blank gutter when both sides look like tables.
    let width = grid[0].len();
    let mut occupied = vec![false; width];
    for row in &grid {
        for (used, cell) in occupied.iter_mut().zip(row) {
            *used |= !cell.trim().is_empty();
        }
    }
    let mut parts = vec![];
    let mut start = 0;
    for i in 0..width {
        if occupied[i] && i > start + 2 && !occupied[i - 1] && width - i >= 2 {
            let mut end = i - 1;
            while end > start && !occupied[end - 1] {
                end -= 1;
            }
            if end - start < 2 {
                continue;
            }
            let plausible = |a: usize, b: usize| {
                grid.iter()
                    .take(15)
                    .any(|row| row[a..b].iter().filter(|v| !v.trim().is_empty()).count() >= 2)
            };
            if plausible(start, end) && plausible(i, width) {
                parts.push((start, end));
                start = i;
            }
        }
    }
    if parts.is_empty() {
        return vec![make_block(name, grid, top, left, layout)];
    }
    parts.push((start, width));
    parts
        .into_iter()
        .map(|(a, b)| {
            let segment = grid
                .iter_mut()
                .map(|row| row[a..b].iter_mut().map(std::mem::take).collect())
                .collect();
            make_block(name, segment, top, left + a as u32, layout)
        })
        .collect()
}

fn letters(mut n: u32) -> String {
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

fn make_block(name: &str, grid: Vec<Vec<String>>, top: u32, left: u32, layout: &Layout) -> Block {
    let width = grid[0].len();
    let (mut start, mut depth) = header(&grid);
    // Retain grouped column headings, excluding merged single-value title banners.
    while start > 0 && depth <= 4 {
        let prev = top + start as u32 - 1;
        let grouped = layout.merges.iter().any(|&((r, c), (_, end))| {
            r == prev && c >= left && end < left + width as u32 && end > c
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
    let mut taken = HashSet::new();
    let headers = (0..width)
        .map(|i| {
            let mut names: Vec<_> = grid[start..start + depth]
                .iter()
                .map(|row| row[i].trim().replace(['\r', '\n'], ""))
                .filter(|v| !v.is_empty())
                .collect();
            names.dedup();
            let base = if names.is_empty() {
                format!("列{}", letters(left + i as u32))
            } else {
                names.join(" / ")
            };
            let mut key = base.clone();
            let mut idx = 2;
            while !taken.insert(key.clone()) {
                key = format!("{base}_{idx}");
                idx += 1;
            }
            key
        })
        .collect();
    let rows = grid
        .into_iter()
        .enumerate()
        .skip(start + depth)
        .filter(|(_, row)| row.iter().any(|s| !s.trim().is_empty()))
        .map(|(i, row)| (top + i as u32, row))
        .collect();
    Block {
        sheet: name.to_owned(),
        key: format!("{}{header_row}", letters(left)),
        first_col: left,
        header_row,
        depth: depth as u32,
        headers,
        rows,
    }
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
}
