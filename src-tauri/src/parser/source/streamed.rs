//! XLSX/XLSM dimensions include formatting and can cover the entire Excel grid.
//! Do not construct calamine ranges from untrusted coordinates. Measure actual
//! data first, then stream it directly into one bounded, absolute-coordinate grid.
use super::*;
use calamine::{DataRef, Xlsx};

const MAX_CELLS: u64 = 12_000_000;
// Limit variable-size payloads as well. In particular, a short shared-string
// reference may expand to many kilobytes for each use.
const MAX_PAYLOAD: usize = 256 * 1024 * 1024;

#[derive(Default)]
struct Bounds(Option<(Pos, Pos)>);

impl Bounds {
    fn include(&mut self, pos: Pos, name: &str) -> Result<(), String> {
        if pos.0 >= 1_048_576 || pos.1 >= 16_384 {
            return Err(format!("{name} 含超出 Excel 限制的坐标，请检查原表"));
        }
        let (start, end) = self.0.get_or_insert((pos, pos));
        start.0 = start.0.min(pos.0);
        start.1 = start.1.min(pos.1);
        end.0 = end.0.max(pos.0);
        end.1 = end.1.max(pos.1);
        let area = u64::from(end.0 - start.0 + 1) * u64::from(end.1 - start.1 + 1);
        if area > MAX_CELLS {
            return Err(format!(
                "{name} 有效区域超过 1200 万格，请清理远端数据或拆分工作表"
            ));
        }
        Ok(())
    }
}

fn charge(remaining: &mut usize, bytes: usize, name: &str) -> Result<(), String> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or_else(|| format!("{name} 的单元格内容或公式展开后过大，请拆分工作表"))?;
    Ok(())
}

fn blank(data: &DataRef<'_>) -> bool {
    match data {
        DataRef::Empty | DataRef::SharedString("") => true,
        DataRef::String(s) => s.is_empty(),
        _ => false,
    }
}

pub(super) fn read<RS: Read + io::Seek>(
    book: &mut Xlsx<RS>,
    grid: &mut Grid,
) -> Result<(), String> {
    let name = &grid.name;
    let mut bounds = Bounds::default();
    let mut remaining = MAX_PAYLOAD;
    {
        let mut reader = book.worksheet_cells_reader(name).map_err(workbook_error)?;
        while let Some(cell) = reader.next_cell().map_err(workbook_error)? {
            if !blank(cell.get_value()) {
                bounds.include(cell.get_position(), name)?;
            }
        }
    }
    if grid.layout.has_formulas {
        let mut reader = book.worksheet_cells_reader(name).map_err(workbook_error)?;
        loop {
            let cell = match reader.next_formula() {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(_) => {
                    grid.warnings
                        .push("部分公式表达式无法读取，已保存的单元格值仍可检索".into());
                    break;
                }
            };
            let formula = cell.get_value();
            if !formula.is_empty() {
                let (row, col) = cell.get_position();
                bounds.include((row, col), name)?;
                charge(&mut remaining, formula.len() + 64, name)?;
                grid.formulas.insert(
                    (row + 1, col + 1),
                    format!("={}", formula.trim_start_matches('=')),
                );
            }
        }
    }
    let Some(((sr, sc), (er, ec))) = bounds.0 else {
        grid.warnings.push("工作表为空".into());
        return Ok(());
    };
    grid.top = sr + 1;
    grid.left = sc + 1;
    let height = (er - sr + 1) as usize;
    let width = (ec - sc + 1) as usize;
    grid.data = vec![vec![String::new(); width]; height];
    grid.kinds = vec![vec![Kind::Empty; width]; height];

    let mut reader = book.worksheet_cells_reader(name).map_err(workbook_error)?;
    while let Some(cell) = reader.next_cell().map_err(workbook_error)? {
        let (r, c) = cell.get_position();
        let data = cell.get_value();
        if !(sr..=er).contains(&r) || !(sc..=ec).contains(&c) {
            if blank(data) {
                continue;
            }
            return Err(format!("{name} 在读取过程中已发生变化，请重新同步"));
        }
        if matches!(data, DataRef::Empty) {
            continue;
        }
        let pos = (r + 1, c + 1);
        let (kind, value) = match data {
            DataRef::SharedString(s) => (Kind::Text, (*s).to_owned()),
            DataRef::String(s) => (Kind::Text, s.clone()),
            _ => {
                let owned = Data::from(data.clone());
                let (kind, value) = convert(&owned, grid.layout.styles.get(&pos));
                let raw = owned.to_string();
                if value != raw {
                    charge(&mut remaining, raw.len() + 64, name)?;
                    grid.raw.insert(pos, raw);
                }
                (kind, value)
            }
        };
        charge(&mut remaining, value.len(), name)?;
        grid.data[(r - sr) as usize][(c - sc) as usize] = value;
        grid.kinds[(r - sr) as usize][(c - sc) as usize] = kind;
    }
    grid.layout.styles = HashMap::new();
    for &(r, c) in grid.formulas.keys() {
        let (i, j) = ((r - grid.top) as usize, (c - grid.left) as usize);
        if grid.kinds[i][j] == Kind::Empty {
            grid.kinds[i][j] = Kind::Error;
            grid.data[i][j] = "无保存结果".into();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_xlsxwriter::{Format, Formula, Workbook};

    #[test]
    fn styled_last_cell_does_not_expand_a_small_table_or_change_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("角落空白.xlsx");
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.write_row(1, 1, ["编号", "日期", "计算"]).unwrap();
        sheet
            .write_number_with_format(2, 1, 42, &Format::new().set_num_format("000000"))
            .unwrap();
        sheet
            .write_number_with_format(2, 2, 45292, &Format::new().set_num_format("yyyy-mm-dd"))
            .unwrap();
        sheet
            .write_formula(2, 3, Formula::new("=B3*2").set_result("84"))
            .unwrap();
        sheet
            .write_blank(1_048_575, 16_383, &Format::new().set_bold())
            .unwrap();
        workbook.save(&path).unwrap();
        visit(&path, &Rules::default(), None, |g| {
            assert_eq!((g.top, g.left, g.bottom(), g.right()), (2, 2, 3, 4));
            assert_eq!(g.data[1], ["000042", "2024-01-01", "84"]);
            assert_eq!(g.raw[&(3, 2)], "42");
            assert_eq!(g.formulas[&(3, 4)], "=B3*2");
            assert_eq!(json!(&g.kinds[1]), json!(["text", "date", "number"]));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn real_data_spanning_both_excel_corners_is_rejected_before_allocating() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("远端有值.xlsx");
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.write_string(0, 0, "编号").unwrap();
        sheet.write_string(1_048_575, 16_383, "末格").unwrap();
        workbook.save(&path).unwrap();
        let error = visit(&path, &Rules::default(), None, |_| {
            panic!("oversized sheet delivered")
        })
        .unwrap_err();
        assert!(error.contains("1200 万格"), "{error}");
    }

    #[test]
    fn bottom_right_table_preserves_absolute_coordinates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("右下角.xlsx");
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.write_string(1_048_574, 16_383, "编号").unwrap();
        sheet.write_string(1_048_575, 16_383, "00001").unwrap();
        workbook.save(&path).unwrap();
        visit(&path, &Rules::default(), None, |g| {
            assert_eq!(
                (g.top, g.left, g.bottom(), g.right()),
                (1_048_575, 16_384, 1_048_576, 16_384)
            );
            assert_eq!(g.data[1], ["00001"]);
            Ok(())
        })
        .unwrap();
    }
}
