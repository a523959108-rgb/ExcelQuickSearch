//! Stream sorted/ranged selections without holding the full result in RAM.
//! Projections depend only on positions, row IDs and the sheet's schema.
use super::*;
use std::ops::Range;

impl Selection<'_> {
    // Explicit row IDs can occur anywhere in the sorted view. With only
    // ranges, jump directly to the first selected rank, even on the last page.
    fn window(&self, group: &str, total: usize) -> Range<usize> {
        let ranges = list(&self.sel["ranges"]);
        if ranges.is_empty() || yes(&self.sel["all"]) || !self.ids.is_empty() {
            return 0..total;
        }
        let (mut lo, mut hi) = (total, 0);
        for r in ranges {
            if text(&r["group"]) != group {
                continue;
            }
            let first = r["first"].as_u64().unwrap_or_default() as usize;
            let last = r["last"].as_u64().unwrap_or_default() as usize;
            lo = lo.min(first.min(last));
            hi = hi.max(first.max(last).saturating_add(1));
        }
        lo..hi.min(total).max(lo)
    }
    fn seek(&mut self, group: &str, first: usize) {
        self.positions.insert(group.to_owned(), first);
    }
}

pub(in crate::engine::result) struct Output<'a> {
    pub rectangles: bool,
    pub send: &'a mut dyn FnMut(Hit) -> Fallible<()>,
}

impl Positions {
    fn each(
        &self,
        range: &Range<usize>,
        mut see: impl FnMut(usize, u32) -> Fallible<()>,
    ) -> Fallible<()> {
        if range.is_empty() {
            return Ok(());
        }
        if self.bits.is_empty() {
            for (rank, &offset) in self
                .small
                .iter()
                .enumerate()
                .take(range.end)
                .skip(range.start)
            {
                see(rank, offset)?;
            }
        } else {
            let mut rank = 0;
            for (i, &word) in self.bits.iter().enumerate() {
                if rank >= range.end {
                    break;
                }
                let next = rank + word.count_ones() as usize;
                if next <= range.start {
                    rank = next;
                    continue;
                }
                let mut rest = word;
                while rest != 0 {
                    if range.contains(&rank) {
                        see(rank, i as u32 * 64 + rest.trailing_zeros())?;
                    }
                    rest &= rest - 1;
                    rank += 1;
                }
            }
        }
        Ok(())
    }
}

impl Request<'_> {
    pub(super) fn deliver(
        &self,
        positions: &Positions,
        sample: &Hit,
        output: Output<'_>,
        fetch: &mut impl FnMut(u32) -> Fallible<Option<Hit>>,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<()> {
        let mut selection = Selection::new(self.a);
        let window = selection.window(&sample.group, positions.count);
        selection.seek(&sample.group, window.start);
        let mut descriptor = Hit {
            headers: sample.headers.clone(),
            group: sample.group.clone(),
            ..Hit::default()
        };
        // Disjoint rectangles share a header. Collect its union before the
        // first callback, never fetching any unselected row payloads.
        let mut union = None;
        if output.rectangles {
            let mut columns = HashSet::new();
            positions.each(&window, |rank, offset| {
                if rank.is_multiple_of(4096) {
                    check()?;
                }
                descriptor.id = self.bounds.lo + i64::from(offset);
                if selection.includes(&mut descriptor) {
                    if descriptor.projection.is_empty() {
                        return Err("请至少选择一列".into());
                    }
                    columns.extend(descriptor.projection.drain(..));
                }
                Ok(())
            })?;
            selection.seek(&sample.group, window.start);
            union = Some(columns);
        }
        positions.each(&window, |rank, offset| {
            if rank.is_multiple_of(4096) {
                check()?;
            }
            descriptor.id = self.bounds.lo + i64::from(offset);
            if !selection.includes(&mut descriptor) {
                return Ok(());
            }
            let mut hit = fetch(offset)?.ok_or("导出选区已更新，请重新选择")?;
            if hit.id != descriptor.id
                || hit.group != descriptor.group
                || hit.headers != descriptor.headers
            {
                return Err("导出选区已更新，请重新选择".into());
            }
            // The page optimization is restricted to one simple sheet,
            // without a union or a primary-field layout.
            hit.schema.clone_from(&hit.group);
            hit.projection = std::mem::take(&mut descriptor.projection);
            selection.project_hit(&mut hit, union.as_ref())?;
            (output.send)(hit)
        })
    }
}
