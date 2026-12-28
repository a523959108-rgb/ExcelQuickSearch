//! Count and filter a published snapshot, projecting only the columns used
//! by this request. Values for the returned page still come from the view.
use super::*;
use crate::engine::split_source::facets::{cell_counts, han_columns, Dictionary};
use alignment::projection::Projection;
use source_filter::{Mask, Plan};

impl Test<'_> {
    fn column(&self) -> Option<usize> {
        match self {
            Test::Link(cell) => cell.target_column(),
            Test::Column(p, ..) => Some(p.key),
            _ => None,
        }
    }
    fn matches(&self, raw: &str) -> bool {
        match self {
            Test::Link(cell) => cell.scalar(raw),
            Test::Column(_, word, exact) => query::matches_text(raw, word, *exact),
            _ => false,
        }
    }
}

// Raw spellings may normalize to a single value. Keep the spelling from
// its first surviving row, not from the first row in the whole table.
fn summarize(
    c: &Connection,
    dict: &Dictionary,
    mask: &Mask,
    choice: &mut dyn source_filter::ValueMenu,
    check: &impl Fn() -> Fallible<()>,
) -> Fallible<()> {
    let mut stats = vec![(usize::MAX, 0usize); dict.labels.len()];
    dict.scan(c, check, |base, ids| {
        for (i, &code) in ids.iter().enumerate() {
            if mask.accepts(i + base) {
                let (first, count) = &mut stats[usize::from(code)];
                *first = (*first).min(i + base);
                *count += 1;
            }
        }
    })?;
    let mut ordered: Vec<_> = stats.iter().zip(&dict.labels).collect();
    ordered.sort_unstable_by_key(|v| v.0 .0);
    for ((_, count), s) in ordered {
        if *count > 0 {
            choice.add_count(s, *count)
        }
    }
    Ok(())
}

struct Presence {
    empty: Vec<bool>,
    pending: Vec<usize>,
}
impl Presence {
    fn new(flags: &str) -> Self {
        Self {
            empty: vec![true; flags.len()],
            pending: flags
                .bytes()
                .enumerate()
                .filter(|(_, b)| *b == b'1')
                .map(|(i, _)| i)
                .collect(),
        }
    }
    fn see(&mut self, raw: &[u8], sample: &mut Hit) -> Fallible<()> {
        if !self.pending.is_empty() {
            replace_values(raw, sample)?;
            self.pending.retain(|&i| {
                self.empty[i] = sample.values.get(i).is_none_or(|s| s.trim().is_empty());
                self.empty[i]
            });
        }
        Ok(())
    }
}

impl Request<'_> {
    // Most hits for a common name such as 北区 can be proved from a
    // low-cardinality column. Never assume this is the only such column.
    // Verify all other FTS candidates against the original cells. If those
    // are numerous, keep the old streaming path and leave the mask intact.
    fn prove_han(
        &self,
        sheet: i64,
        span: usize,
        width: usize,
        mask: &mut Mask,
        test: &Test<'_>,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<bool> {
        let (Test::Han(word), Some(terms)) = (test, self.terms) else {
            return Ok(false);
        };
        let c = self.c;
        let possible = han_columns(c, sheet, span, width, word)?;
        if possible.as_ref().is_some_and(Vec::is_empty) {
            mask.0 = vec![0; span.div_ceil(64)];
            return Ok(true);
        }
        let Some(dict) = Dictionary::containing(c, sheet, span, word)? else {
            return Ok(false);
        };
        let mut proven = Mask::default();
        proven.intersect(c, span, &dict, |s| s.contains(*word), check)?;
        for (bits, allowed) in proven.0.iter_mut().zip(&mask.0) {
            *bits &= allowed;
        }
        if possible.as_deref() == Some(&[dict.index()][..]) {
            *mask = proven;
            return Ok(true);
        }
        let (lo, hi) = (self.bounds.lo, self.bounds.hi);
        let mut st = c.prepare(
            "SELECT rowid FROM rows_fts WHERE rows_fts MATCH ?1
             AND rowid BETWEEN ?2 AND ?3 ORDER BY rowid",
        )?;
        let mut rs = st.query(params![terms, lo, hi])?;
        let mut extra = Vec::new();
        let mut scanned = 0_usize;
        while let Some(row) = rs.next()? {
            if scanned.is_multiple_of(4096) {
                check()?
            }
            scanned += 1;
            let i = (row.get::<_, i64>(0)? - lo) as usize;
            if mask.accepts(i) && !proven.accepts(i) {
                if extra.len() == 8192 {
                    return Ok(false);
                }
                extra.push(i);
            }
        }
        let mut fetch =
            c.prepare_cached("SELECT values_json FROM rows WHERE id=?1 AND sheet_id=?2")?;
        for (n, i) in extra.into_iter().enumerate() {
            if n.is_multiple_of(256) {
                check()?
            }
            let mut rows = fetch.query(params![lo + i as i64, sheet])?;
            let Some(row) = rows.next()? else {
                return Ok(false);
            };
            if test.passes(row.get_ref(0)?.as_bytes()?)? {
                proven.0[i / 64] |= 1u64 << (i % 64);
            }
        }
        *mask = proven;
        Ok(true)
    }

    pub(super) fn collect(
        &self,
        sample: &mut Hit,
        test: &Test<'_>,
        filters: &[SourceFilter],
        mut choices: Option<&mut dyn source_filter::ValueMenu>,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<Option<(Positions, Vec<bool>)>> {
        let SplitWindow { sheet, flags, .. } = self.bounds;
        let (lo, hi) = (self.bounds.lo, self.bounds.hi);
        let span = (hi - lo + 1) as usize;
        let c = self.c;
        let active = filters
            .iter()
            .chain(self.rules.iter().filter_map(|r| r.for_group(sample)))
            .collect::<Vec<_>>();
        // A missing or hidden field isn't the same as a present blank cell.
        // Let the ordinary row matcher decide in that case.
        if active
            .iter()
            .any(|f| source_filter::column_index(sample, &f.column, self.pref, self.a).is_none())
        {
            return Ok(None);
        }
        if let Test::Column(col, word, _) = test {
            if han_columns(c, *sheet, span, flags.len(), word)?
                .is_some_and(|columns| !columns.contains(&col.key))
            {
                return Ok(Some((Positions::default(), vec![true; flags.len()])));
            }
        }
        let unfiltered = active.is_empty();
        let Some(mut plan) = Plan::new(c, *sheet, span, &sample.headers, active, check)? else {
            return Ok(None);
        };
        let mut indexed = matches!(test, Test::Master);
        if let Some(column) = test.column() {
            if let Some(dict) = Dictionary::open(c, *sheet, column, span)? {
                plan.mask
                    .intersect(c, span, &dict, |s| test.matches(s), check)?;
                indexed = true;
            }
        }
        if !indexed && plan.indexed() && choices.is_none() {
            indexed = self.prove_han(*sheet, span, flags.len(), &mut plan.mask, test, check)?;
        }
        let mut positions = Positions::default();
        let mut presence = Presence::new(flags);
        // The snapshot records its exact row count in last_row_num. An ID
        // envelope with gaps must collect actual IDs via ROW_WINDOW below.
        if unfiltered
            && matches!(test, Test::Master)
            && choices.is_none()
            && c.query_row(
                "SELECT last_row_num FROM sheets WHERE id=?1",
                [sheet],
                |r| r.get::<_, usize>(0),
            )? == span
        {
            positions.bits = vec![u64::MAX; span.div_ceil(64)];
            if !span.is_multiple_of(64) {
                if let Some(last) = positions.bits.last_mut() {
                    *last = (1u64 << (span % 64)) - 1;
                }
            }
            positions.count = span;
            return Ok(Some((
                positions,
                flags.bytes().map(|b| b == b'0').collect(),
            )));
        }
        let projection = if let Some(choice) = choices.as_mut() {
            let Some(i) = source_filter::column_index(sample, choice.column(), self.pref, self.a)
            else {
                return Ok(None);
            };
            if plan.indexed() {
                if let Some(dict) = Dictionary::open(c, *sheet, i, span)? {
                    summarize(c, &dict, &plan.mask, *choice, check)?;
                    return Ok(Some((positions, presence.empty)));
                }
            }
            Some(Projection::new(i, &[], sample.headers.len()))
        } else {
            None
        };
        if choices.is_none() && plan.indexed() && indexed && !plan.mask.0.is_empty() {
            positions.bits = plan.mask.0;
            positions.count = positions.bits.iter().map(|w| w.count_ones() as usize).sum();
            // Presence is relative to the filtered set. Stop fetching as
            // soon as all possibly non-empty columns have witnesses.
            let mut st =
                c.prepare_cached("SELECT values_json FROM rows WHERE id=?1 AND sheet_id=?2")?;
            let mut probes = 0;
            'words: for (index, &word) in positions.bits.iter().enumerate() {
                if index.is_multiple_of(1024) {
                    check()?;
                }
                let mut rest = word;
                while rest != 0 {
                    // Region-specific fields can stay blank for millions of
                    // matches. A few witnesses usually suffice. Resolve only
                    // the remaining columns from the bounded blank bitmaps.
                    if probes == 64 {
                        for i in std::mem::take(&mut presence.pending) {
                            if let Some((n, blank)) =
                                cell_counts(c, *sheet, i, span, &positions.bits, check)?
                            {
                                presence.empty[i] = blank == n;
                            } else {
                                presence.pending.push(i);
                            }
                        }
                    }
                    if presence.pending.is_empty() {
                        break 'words;
                    }
                    probes += 1;
                    let offset = index * 64 + rest.trailing_zeros() as usize;
                    let mut rows = st.query(params![lo + offset as i64, sheet])?;
                    let Some(row) = rows.next()? else {
                        return Ok(None);
                    };
                    presence.see(row.get_ref(0)?.as_bytes()?, sample)?;
                    rest &= rest - 1;
                }
            }
            return Ok(Some((positions, presence.empty)));
        }
        let narrowed = if self.terms.is_none() {
            let rules:i64=c.query_row("SELECT v.rules_revision FROM file_versions v JOIN sheets s ON s.version_id=v.id WHERE s.id=?1",[sheet],|r|r.get(0))?;
            let extended = rules >= query::INDEX_RULES;
            if rules >= 2 {
                let mut narrowed = None;
                if let (Some(choice), Some(p)) = (choices.as_mut(), &projection) {
                    if let Some(words) = choice.terms(extended) {
                        if !choice.needs_counts() {
                            narrowed = Some(words);
                        } else if indexed && plan.indexed() {
                            if let Some((n, blank)) =
                                cell_counts(c, *sheet, p.key, span, &plan.mask.0, check)?
                            {
                                choice.preset_counts(n, blank);
                                narrowed = Some(words);
                            }
                        }
                    }
                }
                narrowed.or_else(|| plan.terms(extended))
            } else {
                None
            }
        } else {
            None
        };
        let terms = self.terms.or(narrowed.as_deref());
        let mut stmt = c.prepare(if terms.is_some() {
            "SELECT r.id,r.values_json FROM rows_fts
                 CROSS JOIN rows r ON r.id=rows_fts.rowid
                 WHERE rows_fts MATCH ?1 AND rows_fts.rowid BETWEEN ?2 AND ?3
                 AND r.sheet_id=?4 ORDER BY rows_fts.rowid"
        } else {
            ROW_WINDOW
        })?;
        let mut rs = if let Some(terms) = terms {
            stmt.query(params![terms, lo, hi, sheet])?
        } else {
            stmt.query(params![lo, hi, sheet])?
        };
        let mut scanned = 0usize;
        while let Some(row) = rs.next()? {
            if scanned.is_multiple_of(256) {
                check()?
            }
            scanned += 1;
            let raw = row.get_ref(1)?.as_bytes()?;
            let index = (row.get::<_, i64>(0)? - lo) as usize;
            if !plan.accepts(index, raw)? || (!indexed && !test.passes(raw)?) {
                continue;
            }
            if let (Some(choice), Some(p)) = (choices.as_mut(), &projection) {
                let (value, _) = p.read(raw, &str::to_owned)?;
                choice.add_count(&value, 1);
            } else {
                positions.push(index, span);
                presence.see(raw, sample)?;
            }
        }
        Ok(Some((positions, presence.empty)))
    }
}
