//! The split writer stores compact JSON arrays of strings. Borrow just the
//! selected fields from the nearest end, including the last cell of a wide
//! sheet. Unusual separators or escapes take the regular JSON decoder.
use super::*;

pub(in super::super) struct Projection {
    pub(in super::super) key: usize,
    checks: Vec<usize>,
    width: usize,
    split: usize,
    order: Vec<(usize, usize)>,
}

impl Projection {
    pub(in super::super) fn new(key: usize, checks: &[usize], width: usize) -> Self {
        let mut order = std::iter::once(key)
            .chain(checks.iter().copied())
            .enumerate()
            .map(|(i, col)| (col, i))
            .collect::<Vec<_>>();
        order.sort_unstable();
        if order.last().is_some_and(|&(col, _)| col >= width) {
            order.clear();
        }
        // Leave the largest unrequested interval untouched. A key in the
        // final column plus an amount near the front need just two short
        // walks, irrespective of how many wide columns are between them.
        let split = (0..=order.len())
            .min_by_key(|&i| {
                let prefix = if i > 0 { order[i - 1].0 + 1 } else { 0 };
                let suffix = order.get(i).map_or(0, |&(col, _)| width - col);
                prefix.saturating_add(suffix)
            })
            .unwrap_or_default();
        order[split..].reverse();
        for (col, _) in &mut order[split..] {
            *col = width - 1 - *col;
        }
        Self {
            key,
            checks: checks.to_vec(),
            width,
            split,
            order,
        }
    }

    fn edge<'a>(
        mut parts: impl Iterator<Item = &'a [u8]>,
        order: &[(usize, usize)],
        reverse: bool,
        key: &mut &'a str,
        cells: &mut [String],
    ) -> Option<()> {
        if order.is_empty() {
            return Some(());
        }
        let edge: &[u8] = if reverse { b"]" } else { b"[" };
        if parts.next()? != edge {
            return None;
        }
        let mut at = 0;
        let mut raw = parts.next()?;
        for &(col, i) in order {
            while at < col {
                // An escaped quote cannot delimit a cell. Falling back also
                // handles literal backslashes adjacent to a closing quote.
                if raw.last() == Some(&b'\\') || parts.next()? != b"," {
                    return None;
                }
                raw = parts.next()?;
                at += 1;
            }
            if raw.contains(&b'\\') {
                return None;
            }
            let value = std::str::from_utf8(raw).ok()?;
            if i == 0 {
                *key = value;
            } else {
                cells[i - 1] = value.trim().to_owned();
            }
        }
        // When walking backwards, the quote before the selected suffix
        // might be escaped. Its preceding fragment must be structural.
        let delimiter = parts.next()?;
        if delimiter != b"," && delimiter != if reverse { b"[" } else { b"]" } {
            return None;
        }
        Some(())
    }

    fn project<'a>(&self, raw: &'a [u8]) -> Option<(&'a str, checks::Token)> {
        // Even an all-empty canonical array occupies 3 bytes per field plus 1.
        if raw.len() <= self.width.saturating_mul(3) {
            return None;
        }
        let mut cells = vec![String::new(); self.checks.len()];
        let mut key = "";
        let (front, back) = self.order.split_at(self.split);
        let parts = raw.split(|b| *b == b'"');
        Self::edge(parts.clone(), front, false, &mut key, &mut cells)?;
        Self::edge(parts.rev(), back, true, &mut key, &mut cells)?;
        Some((key, cells))
    }

    pub(in super::super) fn read<T>(
        &self,
        raw: &[u8],
        convert: &impl Fn(&str) -> T,
    ) -> Fallible<(T, checks::Token)> {
        const WIDTH_ERROR: &str = "比对列与索引数据不一致，请重新索引";
        if self.order.is_empty() {
            return Err(WIDTH_ERROR.into());
        }
        if let Some((key, cells)) = self.project(raw) {
            return Ok((convert(key), cells));
        }
        let row: Vec<String> = serde_json::from_slice(raw)?;
        if row.len() != self.width {
            return Err(WIDTH_ERROR.into());
        }
        let key = row.get(self.key).ok_or(WIDTH_ERROR)?;
        Ok((convert(key), checks::token(&row, &self.checks)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_apart_fields_skip_the_middle_and_reject_missing_columns() -> Fallible<()> {
        let mut row = vec![String::new(); 100];
        row[5] = " 100 ".into();
        row[60] = "unused \"quoted\" cell".into();
        row[99] = "OP-99".into();
        let projection = Projection::new(99, &[5], 100);
        let raw = serde_json::to_vec(&row)?;
        assert_eq!(
            projection.project(&raw),
            Some(("OP-99", vec!["100".into()]))
        );
        assert!(projection.read(br#"["short"]"#, &str::to_owned).is_err());
        assert!(Projection::new(0, &[1], 1)
            .read(br#"["a"]"#, &str::to_owned)
            .is_err());
        assert!(Projection::new(0, &[], 0)
            .read(b"[]", &str::to_owned)
            .is_err());
        Ok(())
    }

    #[test]
    fn both_ends_preserve_escaped_and_repeated_fields() -> Fallible<()> {
        let mut row = (0..100).map(|i| format!(" 字段{i} ")).collect::<Vec<_>>();
        row[0] = " \"中文\\\t".to_owned();
        row[4] = "OP-000001".to_owned();
        row[67] = "逗号,嵌入\",\"引号".to_owned();
        row[88] = "行\n内".to_owned();
        row[96] = "\\".to_owned();
        row[98] = "倒序\"结尾".to_owned();
        row[99] = "尾列".to_owned();
        for raw in [serde_json::to_vec(&row)?, serde_json::to_vec_pretty(&row)?] {
            for key in 0..row.len() {
                for cols in [&[][..], &[5, 4, 5], &[99, 90, 88], &[0, 99, 88, 67]] {
                    let p = Projection::new(key, cols, row.len());
                    let result = p.read(&raw, &str::to_owned)?;
                    assert_eq!(result, (row[key].clone(), checks::token(&row, cols)));
                }
            }
        }
        Ok(())
    }
}
