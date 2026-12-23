//! Read-only Office cells with absolute positions. No temporary workbook, rules
//! or search index. Use the normal region and header detection in preview mode.
use super::*;

type Cell = (String, u32, u32, String);

pub(crate) fn private_blocks(cells: Vec<Cell>) -> Result<Vec<Block>, String> {
    let mut items = cells.into_iter().peekable();
    let mut out = vec![];
    let mut remaining = 100_000usize;
    let mut seen = HashSet::new();
    while let Some(first) = items.peek() {
        let name = first.0.clone();
        if !seen.insert(name.clone()) || name.is_empty() {
            return Err("工作表名称无效或重复".into());
        }
        let mut entries = vec![];
        let (mut top, mut left, mut bottom, mut right) = (u32::MAX, u32::MAX, 0, 0);
        while items.peek().is_some_and(|cell| cell.0 == name) {
            let (_, r, c, text) = items.next().unwrap();
            if !(1..=1_048_576).contains(&r) || !(1..=16_384).contains(&c) {
                return Err("单元格坐标超出工作表范围".into());
            }
            top = top.min(r);
            left = left.min(c);
            bottom = bottom.max(r);
            right = right.max(c);
            entries.push((r, c, text));
        }
        let height = (bottom - top + 1) as usize;
        let width = (right - left + 1) as usize;
        remaining = remaining
            .checked_sub(height.saturating_mul(width))
            .ok_or("临时读取最多支持 10 万个单元格")?;
        let mut grid = Grid::default();
        grid.name = name;
        grid.top = top;
        grid.left = left;
        grid.data = vec![vec![String::new(); width]; height];
        for (r, c, text) in entries {
            grid.data[(r - top) as usize][(c - left) as usize] = text;
        }
        out.extend(grid.blocks(&Rules::default(), true)?);
    }
    if out.is_empty() {
        return Err("该工作簿中没有可对比的可见数据".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_password_session_keeps_original_coordinates() {
        let data = [
            (3, 4, "编号"),
            (3, 5, "金额"),
            (4, 4, "0001"),
            (5, 4, "0002"),
            (5, 5, "20"),
        ];
        let cells = data.map(|(r, c, v)| ("订单".to_string(), r, c, v.to_string()));
        let blocks = private_blocks(Vec::from(cells)).unwrap();
        assert_eq!(blocks.len(), 1);
        let b = &blocks[0];
        assert_eq!((b.sheet.as_str(), b.key.as_str()), ("订单", "D3"));
        assert_eq!(b.headers, ["编号", "金额"]);
        assert_eq!(b.rows[0], (4, vec!["0001".to_string(), String::new()]));
        assert!(b.row_meta.is_empty());
        assert!(private_blocks(vec![
            ("X".into(), 1, 1, "A".into()),
            ("X".into(), 1_000_000, 5, "B".into())
        ])
        .is_err());
    }
}
