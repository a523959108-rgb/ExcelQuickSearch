//! Sort only the selected column of a split snapshot. Keep row offsets as
//! the page index. A 10M-row order contains 40 MB, regardless of row width.
//! Full keys are discarded after a bounded external merge, never cached.
use super::*;
use crate::engine::split_source::facets::Dictionary;
use alignment::partition::store::{Batch, Forward, Store};
use alignment::projection::Projection;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

const RUN_ROWS: usize = 131_072;
const RUN_BYTES: usize = 12 * 1024 * 1024;
const WINDOW_BUDGET: usize = 32 * 1024 * 1024;
const LIMIT: &str = "此列排序所需的缓存过大，请先按来源或分区缩小范围";
const DAMAGED: &str = "排序临时数据不完整，请重新排序";

struct Record {
    field: SortField,
    offset: u32,
    desc: bool,
}
impl Ord for Record {
    fn cmp(&self, rhs: &Self) -> Cmp {
        self.desc
            .cmp(&rhs.desc)
            .then_with(|| self.field.compare(&rhs.field, self.desc))
            .then_with(|| self.offset.cmp(&rhs.offset))
    }
}
impl PartialOrd for Record {
    fn partial_cmp(&self, rhs: &Self) -> Option<Cmp> {
        Some(self.cmp(rhs))
    }
}
impl PartialEq for Record {
    fn eq(&self, rhs: &Self) -> bool {
        self.cmp(rhs).is_eq()
    }
}
impl Eq for Record {}

struct Run {
    reader: Forward,
    data: Vec<u8>,
    next: usize,
}
impl Run {
    fn pop(&mut self, store: &mut Store, sort: &Value) -> Fallible<Option<Record>> {
        if self.next == self.data.len() {
            if !self.reader.advance(store, &mut self.data)? {
                return Ok(None);
            }
            self.next = 0;
        }
        let raw = self.data.get(self.next..).ok_or(DAMAGED)?;
        let offset = u32::from_le_bytes(raw.get(..4).ok_or(DAMAGED)?.try_into()?);
        let size = u32::from_le_bytes(raw.get(4..8).ok_or(DAMAGED)?.try_into()?) as usize;
        let s = std::str::from_utf8(raw.get(8..8 + size).ok_or(DAMAGED)?)?;
        self.next += 8 + size;
        Ok(Some(Record {
            offset,
            field: SortField::new(s, sort),
            desc: yes(&sort["desc"]),
        }))
    }
}

#[derive(Default)]
struct Sorter {
    pending: Vec<Record>,
    bytes: usize,
    store: Option<Store>,
    runs: Vec<Run>,
    windows: usize,
}
impl Sorter {
    fn add(&mut self, row: Record, check: &impl Fn() -> Fallible<()>) -> Fallible<()> {
        let n = row.field.value.len() + 64;
        if !self.pending.is_empty()
            && (self.pending.len() >= RUN_ROWS || self.bytes + n > RUN_BYTES)
        {
            self.flush(check)?;
        }
        self.bytes += n;
        self.pending.push(row);
        Ok(())
    }
    fn flush(&mut self, check: &impl Fn() -> Fallible<()>) -> Fallible<()> {
        check()?;
        if self.store.is_none() {
            self.store =
                Some(Store::new().map_err(|_| "无法创建排序缓存，请检查临时目录空间和权限")?);
        }
        let file = self.store.as_mut().ok_or(DAMAGED)?;
        self.pending.sort_unstable();
        let mut batch = Batch::default();
        let mut widest = 16 * 1024;
        for (i, row) in self.pending.drain(..).enumerate() {
            if i.is_multiple_of(4096) {
                check()?;
            }
            let src = row.field.value.as_bytes();
            widest = widest.max(src.len() + 8);
            let buf = batch.reserve(file, src.len() + 8).map_err(|_| LIMIT)?;
            buf.extend_from_slice(&row.offset.to_le_bytes());
            buf.extend_from_slice(&(src.len() as u32).to_le_bytes());
            buf.extend_from_slice(src);
        }
        self.windows += 2 * widest;
        if self.windows > WINDOW_BUDGET {
            return Err(LIMIT.into());
        }
        self.runs.push(Run {
            reader: batch.into_reader(file).map_err(|_| LIMIT)?,
            data: Vec::new(),
            next: 0,
        });
        self.bytes = 0;
        Ok(())
    }

    fn finish(
        mut self,
        n: usize,
        sort: &Value,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<Vec<u32>> {
        check()?;
        if self.runs.is_empty() {
            self.pending.sort_unstable();
            return Ok(self.pending.into_iter().map(|r| r.offset).collect());
        }
        if !self.pending.is_empty() {
            self.flush(check)?;
        }
        drop(self.pending);
        let file = self.store.as_mut().ok_or(DAMAGED)?;
        let mut heap = BinaryHeap::with_capacity(self.runs.len());
        for (i, run) in self.runs.iter_mut().enumerate() {
            check()?;
            heap.push(Reverse((run.pop(file, sort)?.ok_or(DAMAGED)?, i)));
        }
        let mut result = Vec::with_capacity(n);
        // A run emits increasing keys. Replacing the head in-place needs
        // one heap repair rather than a remove followed by another insert.
        while let Some(mut head) = heap.peek_mut() {
            if result.len().is_multiple_of(4096) {
                check()?;
            }
            let Reverse((row, run)) = &mut *head;
            result.push(row.offset);
            if let Some(next) = self.runs[*run].pop(file, sort)? {
                *row = next;
            } else {
                std::collections::binary_heap::PeekMut::pop(head);
            }
        }
        Ok(result)
    }
}

impl Positions {
    fn contains(&self, i: usize) -> bool {
        if self.bits.is_empty() {
            return self.small.binary_search(&(i as u32)).is_ok();
        }
        self.bits[i / 64] & (1 << (i % 64)) != 0
    }

    // Distinct labels can have equal sort keys ("1", "01", " 1.0 ").
    // Count by equivalence class, not label, and keep the physical order
    // inside each class even when sorting in descending order.
    fn by_dictionary(
        &self,
        dict: &Dictionary,
        c: &Connection,
        sort: &Value,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<Vec<u32>> {
        let desc = yes(&sort["desc"]);
        let mut labels: Vec<_> = dict
            .labels
            .iter()
            .enumerate()
            .map(|(id, s)| (id, SortField::new(s, sort)))
            .collect();
        labels.sort_unstable_by(|a, b| a.1.compare(&b.1, desc));
        let mut bucket = vec![0; labels.len()];
        let mut class = 0usize;
        for (i, (id, key)) in labels.iter().enumerate() {
            if i > 0 && !key.compare(&labels[i - 1].1, desc).is_eq() {
                class += 1;
            }
            bucket[*id] = class;
        }
        let mut cursor = vec![0usize; class + 1];
        dict.scan(c, check, |base, ids| {
            for (i, &code) in ids.iter().enumerate() {
                if self.contains(base + i) {
                    cursor[bucket[usize::from(code)]] += 1;
                }
            }
        })?;
        let mut total = 0;
        for count in &mut cursor {
            let n = *count;
            *count = total;
            total += n;
        }
        if total != self.count {
            return Err(DAMAGED.into());
        }
        let mut order = vec![0u32; total];
        dict.scan(c, check, |base, ids| {
            for (i, &code) in ids.iter().enumerate() {
                if self.contains(base + i) {
                    let pos = &mut cursor[bucket[usize::from(code)]];
                    order[*pos] = (base + i) as u32;
                    *pos += 1;
                }
            }
        })?;
        Ok(order)
    }
    pub(super) fn ranked(
        &mut self,
        req: &Request<'_>,
        sample: &Hit,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<()> {
        let sort = &req.a["sort"];
        if self.count < 2 || text(&sort["column"]).is_empty() {
            return Ok(());
        }
        let Some(column) = sample
            .headers
            .iter()
            .position(|s| s == text(&sort["column"]))
        else {
            return Ok(());
        };
        let (sheet, _) = req.bounds.single.as_ref().ok_or(DAMAGED)?;
        let (lo, hi) = (req.bounds.lo, req.bounds.hi);
        let span = (hi - lo + 1) as usize;
        let c = req.c;
        let desc = yes(&sort["desc"]);
        let order = if let Some(dict) = Dictionary::open(c, *sheet, column, span)? {
            self.by_dictionary(&dict, c, sort, check)?
        } else {
            let proj = Projection::new(column, &[], sample.headers.len());
            let mut sorter = Sorter::default();
            let mut add = |offset: u32, raw: &[u8]| -> Fallible<()> {
                let field = proj.read(raw, &|s| SortField::new(s, sort))?.0;
                sorter.add(
                    Record {
                        field,
                        offset,
                        desc,
                    },
                    check,
                )
            };
            // Avoid a full table scan when filters leave only a few rows.
            if self.count < span / 8 {
                let mut fetch =
                    c.prepare("SELECT values_json FROM rows WHERE id=?1 AND sheet_id=?2")?;
                let mut visit = |offset: u32| -> Fallible<()> {
                    let mut rows = fetch.query([lo + i64::from(offset), *sheet])?;
                    let row = rows.next()?.ok_or(DAMAGED)?;
                    add(offset, row.get_ref(0)?.as_bytes()?)
                };
                if self.bits.is_empty() {
                    for &offset in &self.small {
                        check()?;
                        visit(offset)?;
                    }
                } else {
                    for (i, &word) in self.bits.iter().enumerate() {
                        if i.is_multiple_of(64) {
                            check()?;
                        }
                        let mut rest = word;
                        while rest != 0 {
                            visit(i as u32 * 64 + rest.trailing_zeros())?;
                            rest &= rest - 1;
                        }
                    }
                }
            } else {
                let mut st = c.prepare(ROW_WINDOW)?;
                let mut rows = st.query([lo, hi, *sheet])?;
                while let Some(row) = rows.next()? {
                    let offset = (row.get::<_, i64>(0)? - lo) as usize;
                    if offset.is_multiple_of(4096) {
                        check()?;
                    }
                    if self.contains(offset) {
                        add(offset as u32, row.get_ref(1)?.as_bytes()?)?;
                    }
                }
            }
            sorter.finish(self.count, sort, check)?
        };
        if order.len() != self.count {
            return Err(DAMAGED.into());
        }
        self.small = order;
        self.bits = Vec::new();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_encrypted_runs_preserves_ties_and_blank_order() -> Fallible<()> {
        let long = "分".repeat(28_000);
        let keys = [
            "1", "  ", " 1.00", "001", "0", "-0", "1,234", "a", "中文", &long, "NaN", "∞", "-0.5",
        ];
        for (desc, mode) in [(false, "auto"), (true, "auto"), (false, "text")] {
            let sort = json!({"column":"金额","desc":desc,"type":mode});
            let mut sorter = Sorter::default();
            let mut expected = Vec::new();
            for offset in 0..6_000u32 {
                if offset > 0 && offset.is_multiple_of(1777) {
                    sorter.flush(&|| Ok(()))?;
                }
                let key = if offset == 400 || offset == 4000 {
                    keys[9]
                } else {
                    keys[(offset * 5 % 9) as usize]
                };
                expected.push((SortField::new(key, &sort), offset));
                sorter.add(
                    Record {
                        field: SortField::new(key, &sort),
                        offset,
                        desc,
                    },
                    &|| Ok(()),
                )?;
            }
            expected.sort_by(|a, b| a.0.compare(&b.0, desc));
            let result = sorter.finish(expected.len(), &sort, &|| Ok(()))?;
            assert_eq!(
                result,
                expected.into_iter().map(|x| x.1).collect::<Vec<_>>()
            );
        }
        let mut abort = Sorter::default();
        assert!(abort.flush(&|| Err("取消".into())).is_err());
        Ok(())
    }
}
