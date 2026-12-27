//! Automatic sheet boundaries. A blank line alone must never consume the next record.
use super::HashSet;
use chrono::{NaiveDate, NaiveDateTime};

fn date(v: &str) -> bool {
    matches!(v.as_bytes().get(4), Some(b'-' | b'/'))
        && (NaiveDate::parse_from_str(v, "%Y-%m-%d").is_ok()
            || NaiveDate::parse_from_str(v, "%Y/%m/%d").is_ok()
            || NaiveDateTime::parse_from_str(v, "%Y-%m-%d %H:%M:%S%.f").is_ok()
            || NaiveDateTime::parse_from_str(v, "%Y-%m-%dT%H:%M:%S%.f").is_ok()
            || NaiveDateTime::parse_from_str(v, "%Y/%m/%d %H:%M:%S").is_ok())
}

pub(super) fn is_label(v: &str) -> bool {
    !v.is_empty() && v.parse::<f64>().is_err() && !date(v)
}

fn period(v: &str) -> Option<u8> {
    let year = |y: &str| y.len() == 4 && y.parse::<u16>().is_ok_and(|y| (1900..=2199).contains(&y));
    let month = |m: &str| m.parse::<u8>().is_ok_and(|m| (1..=12).contains(&m));
    if year(v.trim_end_matches('年')) {
        Some(1)
    } else if v.strip_suffix('月').is_some_and(month) {
        Some(2)
    } else if v
        .split_once(['-', '/', '年'])
        .is_some_and(|(y, m)| year(y) && month(m.trim_end_matches('月')))
    {
        Some(3)
    } else if date(v) {
        Some(4)
    } else {
        None
    }
}

fn matrix(cells: &[&str]) -> bool {
    cells.len() >= 3
        && is_label(cells[0])
        && cells[1] != cells[2]
        && period(cells[1]).is_some_and(|kind| period(cells[2]) == Some(kind))
}

fn metadata(cells: &[&str]) -> bool {
    let label = |v: &str| {
        matches!(
            v.trim_end_matches([':', '：']),
            "制表人"
                | "填表人"
                | "制表"
                | "编制人"
                | "填报人"
                | "审核人"
                | "审核"
                | "复核人"
                | "复核"
                | "审批人"
                | "签发人"
        )
    };
    cells.len() >= 4 && label(cells[0]) && label(cells[2]) && !label(cells[1]) && !label(cells[3])
}

fn nonempty(row: &[String]) -> Vec<&str> {
    row.iter()
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
        .collect()
}

pub(super) fn header(rows: &[Vec<String>]) -> (usize, usize) {
    let width = rows[0].len();
    let mut chosen = None;
    let mut best = 0.0;
    for (r, row) in rows.iter().take(15).enumerate() {
        let cells = nonempty(row);
        let count = cells.len();
        let unique = cells.iter().collect::<HashSet<_>>().len();
        if count == 0 || (width > 1 && unique <= 1) {
            continue;
        }
        // An axis followed by consecutive periods is a label row even when
        // Excel encoded most of it as numbers or dates.
        if chosen.is_none() && matrix(&cells) {
            return (r, 1);
        }
        let text = cells.iter().filter(|v| is_label(v)).count() as f32 / count as f32;
        if text < 0.5 {
            continue;
        }
        let next = rows.get(r + 1);
        if metadata(&cells)
            && next.is_some_and(|next| {
                let fields = nonempty(next);
                fields.len() >= 2 && (matrix(&fields) || fields.iter().all(|v| is_label(v)))
            })
        {
            continue;
        }
        let score =
            0.40 * count as f32 / width as f32 + 0.30 * text + 0.20 * unique as f32 / count as f32
                - 0.035 * r as f32
                + if next.is_some_and(|next| next.iter().any(|v| !v.is_empty() && !is_label(v))) {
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

fn field_label(value: &str) -> bool {
    matches!(
        value,
        "部门"
            | "姓名"
            | "区域"
            | "岗位"
            | "项目"
            | "合同"
            | "客户"
            | "门店"
            | "地区"
            | "国家"
            | "状态"
            | "产品"
            | "负责人"
            | "数量"
            | "备注"
            | "说明"
            | "类别"
            | "分区"
            | "单位"
            | "类型"
            | "城市"
            | "单价"
            | "总价"
            | "工号"
            | "序号"
    ) || [
        "编码",
        "编号",
        "名称",
        "日期",
        "时间",
        "金额",
        "合同号",
        "订单号",
        "客户名",
        "项目名",
        "电话",
        "地址",
        "邮箱",
    ]
    .iter()
    .any(|suffix| value.ends_with(suffix))
}

pub(super) enum Boundary {
    Split,
    Preserve,
    Continue,
}

pub(super) fn boundary(previous: &[Vec<String>], after: &[Vec<String>]) -> Boundary {
    let Some((start, row)) = after
        .iter()
        .take(3)
        .enumerate()
        .find(|(_, r)| r.iter().filter(|s| !s.trim().is_empty()).take(2).count() >= 2)
    else {
        return Boundary::Continue;
    };
    let labels = nonempty(row);
    if !matrix(&labels) && !labels.iter().all(|s| is_label(s)) {
        return Boundary::Continue;
    }
    let Some(next) = after.get(start + 1) else {
        return Boundary::Continue;
    };
    if next.iter().all(|s| s.trim().is_empty()) {
        return Boundary::Preserve;
    }
    // Repeated employee or customer records are valid data. Only compare to
    // the previous block's inferred header, never to its first N data rows.
    let (r, depth) = header(previous);
    let repeated = depth > 0 && previous.get(r) == Some(row);
    let fields = labels.iter().filter(|v| field_label(v)).count();
    let contrast = row
        .iter()
        .zip(next)
        .any(|(a, b)| is_label(a.trim()) && !b.trim().is_empty() && !is_label(b.trim()));
    // One empty date or number in the following record isn't enough to
    // turn it into a header. Require a title, known label or layout change.
    let title = start == 1 && nonempty(&after[0]).len() == 1;
    let layout_change = depth > 0
        && previous[r]
            .iter()
            .zip(row)
            .any(|(a, b)| a.trim().is_empty() != b.trim().is_empty())
        && labels.len() > nonempty(&previous[r]).len();
    if (start == 0 || title)
        && (repeated
            || fields >= 2
            || matrix(&labels)
            || (contrast && (fields > 0 || title || layout_change)))
    {
        Boundary::Split
    } else {
        Boundary::Preserve
    }
}

// A wide merged group must have a peer outside the merge and multiple
// sub-headings under it. A lone report title still stays out of the headers.
pub(super) fn parent_group(grid: &[Vec<String>], row: usize, first: usize, last: usize) -> bool {
    let Some(below) = grid.get(row + 1) else {
        return false;
    };
    let label = grid[row][first].trim();
    is_label(label)
        && grid[row]
            .iter()
            .enumerate()
            .any(|(i, v)| (i < first || i > last) && is_label(v.trim()) && v.trim() != label)
        && below[first..=last]
            .iter()
            .filter(|v| is_label(v.trim()))
            .count()
            >= 2
}
