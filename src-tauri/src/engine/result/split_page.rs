//! Single split-block lookup, either linked or by a simple search term. An exact count already visits every candidate.
//! Retain just the accepted positions so a page change never needs to rescan
//! millions of 100-column rows. Each page reads fresh rows (including pins)
//! from the public view inside the same read transaction.
use super::*;
use std::sync::Arc;
mod order;
mod output;
pub(super) use output::Output;
mod scan;

// A sheet is one contiguous run of rowids. The (sheet_id,excel_row_num)
// index can otherwise make SQLite sort *all* values_json in temp_store
// before returning the first row, even when the caller only reads a key.
const ROW_WINDOW: &str = "SELECT id,values_json FROM rows NOT INDEXED
                         WHERE id BETWEEN ?1 AND ?2 AND sheet_id=?3 ORDER BY id";
const SPARSE: usize = 512;
const MAX_SPAN: usize = 32 * 1024 * 1024;

#[derive(PartialEq, Eq)]
struct Key {
    revision: i64,
    sheet: i64,
    lo: i64,
    hi: i64,
    lookup: [u8; 32],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_row_window_does_not_materialize_a_temp_sort() -> Fallible<()> {
        let c = Connection::open_in_memory()?;
        c.execute_batch("CREATE TABLE rows(id INTEGER PRIMARY KEY, sheet_id INTEGER, excel_row_num INTEGER, values_json TEXT, UNIQUE(sheet_id,excel_row_num));")?;
        let mut stmt = c.prepare(&format!("EXPLAIN QUERY PLAN {ROW_WINDOW}"))?;
        let plan = stmt
            .query_map([1, 10_000_000, 1], |r| r.get::<_, String>(3))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert!(plan.iter().all(|s| !s.contains("TEMP B-TREE")), "{plan:?}");
        assert!(
            plan.iter().any(|s| s.contains("INTEGER PRIMARY KEY")),
            "{plan:?}"
        );
        Ok(())
    }
    #[test]
    fn ranks_across_sparse_to_dense_conversion_and_the_last_partial_word() {
        for n in [0, 1, 63, 64, 65, SPARSE, SPARSE + 1, 1_003] {
            let list: Vec<u32> = (0..n).map(|i| (7 * i + 2) as u32).collect();
            let mut pos = Positions::default();
            for i in &list {
                pos.push(*i as usize, n * 7)
            }
            for offset in [0, 1, 63, 64, 512, n.saturating_sub(10), n, usize::MAX] {
                assert_eq!(
                    pos.page(offset, 50),
                    list.iter()
                        .copied()
                        .skip(offset)
                        .take(50)
                        .collect::<Vec<_>>()
                );
            }
            assert_eq!(pos.bits.is_empty(), n <= SPARSE);
        }
    }
}

#[derive(Default)]
struct Positions {
    count: usize,
    small: Vec<u32>,
    bits: Vec<u64>,
}

impl Positions {
    fn push(&mut self, offset: usize, span: usize) {
        self.count += 1;
        if self.count <= SPARSE {
            self.small.push(offset as u32);
            return;
        }
        if self.bits.is_empty() {
            self.bits.resize(span.div_ceil(64), 0);
            for i in self.small.drain(..).map(|v| v as usize) {
                self.bits[i / 64] |= 1 << (i % 64);
            }
        }
        self.bits[offset / 64] |= 1 << (offset % 64);
    }

    fn page(&self, mut skip: usize, limit: usize) -> Vec<u32> {
        if limit == 0 || skip >= self.count {
            return Vec::new();
        }
        if self.bits.is_empty() {
            return self.small.iter().skip(skip).take(limit).copied().collect();
        }
        let mut page = Vec::with_capacity(limit.min(self.count - skip));
        for (index, &word) in self.bits.iter().enumerate() {
            let n = word.count_ones() as usize;
            if skip >= n {
                skip -= n;
                continue;
            }
            let mut left = word;
            while left != 0 {
                if skip > 0 {
                    skip -= 1;
                } else {
                    page.push(index as u32 * 64 + left.trailing_zeros());
                    if page.len() == limit {
                        return page;
                    }
                }
                left &= left - 1;
            }
        }
        page
    }
}

pub(in crate::engine) struct Matches {
    key: Key,
    rows: Positions,
    empty: Vec<bool>,
}

pub(super) struct Page {
    pub sample: Hit,
    pub hits: Vec<Hit>,
    pub empty: Vec<bool>,
    pub count: usize,
    pub complete: bool,
}

pub(super) struct Request<'a> {
    pub c: &'a Connection,
    pub a: &'a Value,
    pub pref: &'a Value,
    pub rev: i64,
    pub view: &'a str,
    pub cache: &'a coverage::Cache,
    pub bounds: &'a SplitWindow,
    pub terms: Option<&'a str>,
    pub offset: usize,
    pub limit: usize,
    pub quick: bool,
    pub by_source: bool,
    pub rules: &'a [column_filter::Rule<'a>],
}

fn term(q: &Query) -> Option<(&str, &str, bool)> {
    match q {
        Query::And(q) | Query::Or(q) if q.len() == 1 => term(&q[0]),
        Query::Term {
            field,
            value,
            exact,
        } if !matches!(field.as_str(), "file" | "sheet") => Some((field, value, *exact)),
        _ => None,
    }
}

enum Test<'a> {
    Master,
    Link(&'a linked::LinkedCell),
    Han(&'a str),
    Column(alignment::projection::Projection, &'a str, bool),
}

impl Test<'_> {
    fn passes(&self, raw: &[u8]) -> Fallible<bool> {
        match self {
            Self::Master => Ok(true),
            Self::Link(cell) => cell
                .projected(raw)?
                .ok_or_else(|| "联查列已更改，请刷新".into()),
            Self::Column(col, needle, exact) => Ok(col
                .read(raw, &|s| query::matches_text(s, needle, *exact))?
                .0),
            Self::Han(word) => {
                // A sequence of Han characters cannot cross the JSON cell
                // separators. Serialized \u escapes can hide a real match.
                if std::str::from_utf8(raw)?.contains(word) {
                    return Ok(true);
                }
                if !raw.contains(&b'\\') {
                    return Ok(false);
                }
                Ok(serde_json::from_slice::<Vec<String>>(raw)?
                    .iter()
                    .any(|s| s.contains(word)))
            }
        }
    }
}

impl Request<'_> {
    /// For disjoint snapshots the global FTS order is the concatenation of
    /// their individual orders. Consume the requested page only once, but
    /// collect counts and blank-column masks from every matching table.
    /// No output is streamed before all parts have agreed on the fast path.
    pub fn across(
        &self,
        windows: &[SplitWindow],
        q: &Query,
        filters: &[SourceFilter],
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<Option<Vec<Page>>> {
        let (mut offset, mut limit) = (self.offset, self.limit);
        let mut pages = Vec::with_capacity(windows.len());
        for bounds in windows {
            check()?;
            let req = Request {
                bounds,
                offset,
                limit,
                ..*self
            };
            let Some(page) = req.run(None, q, filters, None, None, check)? else {
                return Ok(None);
            };
            offset = offset.saturating_sub(page.count);
            limit = limit.saturating_sub(page.hits.len());
            pages.push(page);
        }
        Ok(Some(pages))
    }

    pub fn run(
        &self,
        mut cell: Option<&mut linked::LinkedCell>,
        q: &Query,
        filters: &[SourceFilter],
        choices: Option<&mut dyn source_filter::ValueMenu>,
        output: Option<Output<'_>>,
        check: &impl Fn() -> Fallible<()>,
    ) -> Fallible<Option<Page>> {
        let SplitWindow { sheet, flags, .. } = self.bounds;
        let (lo, hi) = (self.bounds.lo, self.bounds.hi);
        let span = (hi - lo + 1) as usize;
        if span <= SPARSE || span > MAX_SPAN {
            return Ok(None);
        }
        let key = Key {
            revision: self.rev,
            sheet: *sheet,
            lo,
            hi,
            lookup: Sha256::digest(serde_json::to_vec(&(
                &self.a["linkedCell"],
                &self.a["query"],
                &self.a["sourceFilters"],
                &self.a["filters"],
                &self.a["sort"],
                self.by_source,
                &self.pref["aliases"],
            ))?)
            .into(),
        };
        let prior = self.cache.split_page.lock().ok().and_then(|slot| {
            slot.as_ref()
                .filter(|m| choices.is_none() && m.key == key)
                .cloned()
        });
        if self.quick && prior.is_none() && filters.is_empty() && self.rules.is_empty() {
            // A cold first page must not wait for an exact count or mask.
            return Ok(None);
        }

        // In a published split snapshot, visibility and schema are constant
        // for a sheet. Recheck them even on a cache hit. Never widen a scope.
        let mut fetch = self.c.prepare(&format!(
            "SELECT {FIELDS} FROM {} a WHERE a.row_id=?1 AND a.sheet_id=?2",
            self.view
        ))?;
        let mut sample = {
            let mut rs = fetch.query([lo, *sheet])?;
            let Some(row) = rs.next()? else {
                return Ok(None);
            };
            let mut h = read(row, self.by_source)?;
            if !yes(&h.meta["splitSource"])
                || h.schema.is_empty()
                || !query::in_scope(&h, self.a)
                || (h.stale && yes(&self.a["onlineOnly"]))
                || (!text(&self.a["group"]).is_empty() && text(&self.a["group"]) != h.group)
                || flags.len() != h.headers.len()
                || !flags.bytes().all(|b| b == b'0' || b == b'1')
            {
                return Ok(None);
            }
            if let Some(cell) = cell.as_deref_mut() {
                cell.accepts(&mut h, self.pref, self.a);
                if cell.projected(row.get_ref(8)?.as_bytes()?)?.is_none() {
                    return Ok(None);
                }
            }
            h
        };
        let cold = prior.is_none();
        let choices_disabled = choices.is_none();
        let found = if let Some(saved) = prior {
            saved
        } else {
            let test = if let Some(lookup) = cell.as_deref() {
                Test::Link(lookup)
            } else if matches!(q, Query::All) {
                Test::Master
            } else if let Some((field, value, exact)) = term(q) {
                if field.is_empty()
                    && !exact
                    && !value.is_empty()
                    && value
                        .chars()
                        .all(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
                {
                    Test::Han(value)
                } else {
                    let mut cols = (0..sample.headers.len())
                        .filter(|&i| query::allows(&sample, self.pref, self.a, field, i));
                    let (Some(i), None) = (cols.next(), cols.next()) else {
                        return Ok(None);
                    };
                    Test::Column(
                        alignment::projection::Projection::new(i, &[], sample.headers.len()),
                        value,
                        exact,
                    )
                }
            } else {
                return Ok(None);
            };
            let Some((mut positions, empty)) =
                self.collect(&mut sample, &test, filters, choices, check)?
            else {
                return Ok(None);
            };
            if choices_disabled {
                positions.ranked(self, &sample, check)?;
            }
            Arc::new(Matches {
                key,
                rows: positions,
                empty,
            })
        };
        check()?;
        let mut hits = Vec::new();
        let mut fetch_hit = |offset: u32| -> Fallible<Option<Hit>> {
            check()?;
            let mut rs = fetch.query([lo + i64::from(offset), *sheet])?;
            let Some(row) = rs.next()? else {
                return Ok(None);
            };
            let mut h = read(row, self.by_source)?;
            let matches = match cell.as_deref_mut() {
                Some(cell) => cell.accepts(&mut h, self.pref, self.a),
                None => q.accepts(&mut h, self.pref, self.a, false),
            };
            if !matches
                || !filters.iter().all(|f| f.accepts(&h, self.pref, self.a))
                || !self.rules.iter().all(|r| r.accepts(&h, self.pref, self.a))
            {
                return Ok(None);
            }
            Ok(Some(h))
        };
        if let Some(output) = output {
            self.deliver(&found.rows, &sample, output, &mut fetch_hit, check)?;
        } else {
            for offset in found.rows.page(self.offset, self.limit) {
                let Some(h) = fetch_hit(offset)? else {
                    return Ok(None);
                };
                hits.push(h);
            }
        }
        check()?;
        if cold && found.rows.count > SPARSE {
            if let Ok(mut slot) = self.cache.split_page.lock() {
                *slot = Some(Arc::clone(&found));
            }
        }
        let end = self.offset.saturating_add(self.limit);
        let complete = !self.quick || found.rows.count <= end;
        Ok(Some(Page {
            hits,
            sample,
            complete,
            empty: found.empty.clone(),
            count: if complete { found.rows.count } else { end },
        }))
    }
}
