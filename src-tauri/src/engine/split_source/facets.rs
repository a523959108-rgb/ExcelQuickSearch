//! Optional low-cardinality indexes owned by the immutable split sheet.
//! Snapshot transactions publish (or discard) the entire sheet including
//! its indexes. A previous library need not migrate or re-attach anything.
mod han;
mod occupancy;
use super::*;
pub(in crate::engine) use han::candidates as han_columns;
use miniz_oxide::{deflate::compress_to_vec, inflate::decompress_to_vec_with_limit};
pub(in crate::engine) use occupancy::counts as cell_counts;
use std::collections::HashMap;

const MIN_ROWS: usize = 8192;
const SAMPLE: usize = 4096;
const MAX_SAMPLE_COLUMNS: usize = 256;
const MAX_COLUMNS: usize = 24;
const MAX_VALUES: usize = 128;
const MAX_VALUE_BYTES: usize = 96;
const BAND: usize = 65_536;
const BROKEN: &str = "拆分快照的筛选索引不完整，请刷新拆分库。";

// Page zero is the dictionary, written last. All positive pages hold one
// bounded block of raw byte IDs, compressed independently. A missing page
// zero never authorizes skipping any actual row.
const CREATE: &str = "CREATE TABLE IF NOT EXISTS split_facets_v1 (
  sheet_id INTEGER NOT NULL REFERENCES sheets(id) ON DELETE CASCADE,
  col INTEGER NOT NULL, part INTEGER NOT NULL, payload BLOB NOT NULL,
  PRIMARY KEY(sheet_id,col,part)
) WITHOUT ROWID";

struct Column {
    index: usize,
    ids: HashMap<String, u8>,
    codes: Vec<u8>,
    part: usize,
}

impl Column {
    fn add(&mut self, value: &str) -> bool {
        if value.len() > MAX_VALUE_BYTES {
            return false;
        }
        let id = if let Some(&id) = self.ids.get(value) {
            id
        } else {
            if self.ids.len() >= MAX_VALUES {
                return false;
            }
            let id = self.ids.len() as u8;
            self.ids.insert(value.to_owned(), id);
            id
        };
        self.codes.push(id);
        true
    }

    fn write(&self, c: &Connection, sheet: i64, part: usize, payload: &[u8]) -> Fallible<()> {
        c.execute(
            "INSERT INTO split_facets_v1(sheet_id,col,part,payload) VALUES(?1,?2,?3,?4)",
            params![sheet, self.index, part, payload],
        )?;
        Ok(())
    }

    fn flush(&mut self, c: &Connection, sheet: i64) -> Fallible<()> {
        if !self.codes.is_empty() {
            self.part += 1;
            self.write(c, sheet, self.part, &compress_to_vec(&self.codes, 1))?;
            self.codes.clear();
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Builder {
    columns: Vec<Column>,
    occupancy: occupancy::Writer,
    han: han::Writer,
    seen: usize,
}

impl Builder {
    pub(super) fn start(c: &Connection, width: usize, total: usize) -> Fallible<Self> {
        if total < MIN_ROWS {
            return Ok(Self::default());
        }
        c.execute_batch(CREATE)?;
        Ok(Self {
            occupancy: occupancy::Writer::new(width),
            han: han::Writer::new(width),
            columns: (0..width.min(MAX_SAMPLE_COLUMNS))
                .map(|index| Column {
                    index,
                    ids: HashMap::new(),
                    codes: Vec::new(),
                    part: 0,
                })
                .collect(),
            seen: 0,
        })
    }

    pub(super) fn push(
        &mut self,
        c: &Connection,
        sheet: i64,
        rows: &[Vec<String>],
    ) -> Fallible<()> {
        for row in rows {
            self.occupancy.push(row, self.seen);
            self.han.push(row);
            let mut i = 0;
            while i < self.columns.len() {
                let col = &mut self.columns[i];
                if !col.add(&row[col.index]) {
                    // A mostly blank prefix can be followed by unique IDs.
                    // Drop that entire index, even after intermediate commits.
                    if col.part != 0 {
                        c.execute(
                            "DELETE FROM split_facets_v1 WHERE sheet_id=?1 AND col=?2",
                            params![sheet, col.index],
                        )?;
                    }
                    self.columns.swap_remove(i);
                    continue;
                }
                if col.codes.len() == BAND {
                    col.flush(c, sheet)?;
                }
                i += 1;
            }
            self.seen += 1;
            if self.seen.is_multiple_of(BAND) {
                self.occupancy.flush(c, sheet, self.seen, false)?;
            }
            if self.seen == SAMPLE {
                // Prefer non-constant categories over identifiers or all-empty fields.
                self.columns
                    .sort_unstable_by_key(|c| (c.ids.len() <= 1, c.ids.len(), c.index));
                self.columns.truncate(MAX_COLUMNS);
            }
        }
        Ok(())
    }

    pub(super) fn finish(&mut self, c: &Connection, sheet: i64) -> Fallible<()> {
        self.occupancy.flush(c, sheet, self.seen, true)?;
        self.han.finish(c, sheet, self.seen)?;
        for col in &mut self.columns {
            col.flush(c, sheet)?;
            let mut labels = vec![""; col.ids.len()];
            for (name, &code) in &col.ids {
                labels[usize::from(code)] = name;
            }
            let header = serde_json::to_vec(&(self.seen, labels))?;
            col.write(c, sheet, 0, &header)?;
        }
        Ok(())
    }
}

pub(in crate::engine) struct Dictionary {
    sheet: i64,
    column: usize,
    count: usize,
    pub labels: Vec<String>,
}

fn available(c: &Connection, count: usize) -> Fallible<bool> {
    Ok(count>=MIN_ROWS && c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='split_facets_v1')",
            [], |r| r.get::<_,bool>(0))?)
}
impl Dictionary {
    pub fn index(&self) -> usize {
        self.column
    }

    // A positive witness only. A non-match here says nothing about other
    // columns (including those dropped at the distinct-value limit).
    pub fn containing(
        c: &Connection,
        sheet: i64,
        count: usize,
        word: &str,
    ) -> Fallible<Option<Self>> {
        if !available(c, count)? {
            return Ok(None);
        }
        let mut cols = c.prepare_cached(
            "SELECT col FROM split_facets_v1
             WHERE sheet_id=?1 AND col>=0 AND part=0 ORDER BY col LIMIT ?2",
        )?;
        let mut rows = cols.query(params![sheet, MAX_COLUMNS])?;
        while let Some(row) = rows.next()? {
            if let Some(dict) = Self::open(c, sheet, row.get(0)?, count)? {
                if dict.labels.iter().any(|s| s.contains(word)) {
                    return Ok(Some(dict));
                }
            }
        }
        Ok(None)
    }

    pub fn open(c: &Connection, sheet: i64, column: usize, count: usize) -> Fallible<Option<Self>> {
        if !available(c, count)? {
            return Ok(None);
        }
        let mut st = c.prepare_cached(
            "SELECT payload FROM split_facets_v1 WHERE sheet_id=?1 AND col=?2 AND part=0",
        )?;
        let mut rows = st.query(params![sheet, column])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let raw = row.get_ref(0)?.as_bytes()?;
        if raw.len() > MAX_VALUES * (MAX_VALUE_BYTES * 6 + 4) + 64 {
            return Err(BROKEN.into());
        }
        let (indexed, labels): (usize, Vec<String>) = serde_json::from_slice(raw)?;
        if indexed != count {
            // Row IDs in the captured envelope may have holes. This index
            // uses ordinals and must only be applied to a dense range.
            return Ok(None);
        }
        if labels.is_empty()
            || labels.len() > MAX_VALUES
            || labels.iter().any(|s| s.len() > MAX_VALUE_BYTES)
        {
            return Err(BROKEN.into());
        }
        Ok(Some(Self {
            sheet,
            column,
            count,
            labels,
        }))
    }

    pub fn scan(
        &self,
        c: &Connection,
        check: &impl Fn() -> Fallible<()>,
        mut see: impl FnMut(usize, &[u8]),
    ) -> Fallible<()> {
        let mut st=c.prepare_cached("SELECT part,payload FROM split_facets_v1 WHERE sheet_id=?1 AND col=?2 AND part>0 ORDER BY part")?;
        let mut rows = st.query(params![self.sheet, self.column])?;
        let mut offset = 0;
        while let Some(row) = rows.next()? {
            check()?;
            let block = row.get_ref(1)?.as_bytes()?;
            if offset >= self.count
                || row.get::<_, usize>(0)? != offset / BAND + 1
                || block.len() > BAND * 2
            {
                return Err(BROKEN.into());
            }
            let values = decompress_to_vec_with_limit(block, BAND).map_err(|_| BROKEN)?;
            if values.len() != BAND.min(self.count - offset)
                || values
                    .iter()
                    .any(|&id| usize::from(id) >= self.labels.len())
            {
                return Err(BROKEN.into());
            }
            see(offset, &values);
            offset += values.len();
        }
        if offset != self.count {
            return Err(BROKEN.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bands_are_bounded_cancellable_and_discard_late_high_cardinality() -> Fallible<()> {
        let c = Connection::open_in_memory()?;
        c.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE sheets(id INTEGER PRIMARY KEY); INSERT INTO sheets VALUES (1),(2);")?;
        let n = BAND + 256;
        let mut builder = Builder::start(&c, 3, n)?;
        let first = vec![vec!["Ａ".to_owned(), String::new(), "x".to_owned()]; 256];
        for _ in 0..BAND / 256 {
            builder.push(&c, 1, &first)?;
        }
        let tail = (0..256)
            .map(|v| vec!["a".into(), v.to_string(), "大".repeat(MAX_VALUE_BYTES)])
            .collect::<Vec<_>>();
        builder.push(&c, 1, &tail)?;
        builder.finish(&c, 1)?;
        assert!(Dictionary::open(&c, 1, 1, n)?.is_none());
        assert_eq!(han_columns(&c, 1, n, 3, "大")?, Some(vec![2]));
        assert_eq!(han_columns(&c, 1, n, 3, "大Ａ")?, Some(vec![2]));
        assert_eq!(han_columns(&c, 1, n, 3, "小")?, Some(vec![]));
        assert_eq!(han_columns(&c, 1, n + 1, 3, "大")?, None);
        assert_eq!(han_columns(&c, 1, n, 3, "a")?, None);
        assert_eq!(han_columns(&c, 2, n, 3, "大")?, None);
        assert!(Dictionary::open(&c, 1, 0, n + 1)?.is_none());
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM split_facets_v1 WHERE col>0",
                [],
                |r| r.get::<_, usize>(0)
            )?,
            0
        );
        assert_eq!(cell_counts(&c, 1, 1, n, &[], &|| Ok(()))?, Some((n, BAND)));
        let mut mask = vec![0; n.div_ceil(64)];
        mask[1] = 7;
        mask[BAND / 64] = 31;
        assert_eq!(cell_counts(&c, 1, 1, n, &mask, &|| Ok(()))?, Some((8, 3)));
        assert!(cell_counts(&c, 1, 1, n, &mask, &|| Err("cancel".into())).is_err());
        assert!(cell_counts(&c, 1, 1, n + 1, &mask, &|| Ok(()))?.is_none());
        let d = Dictionary::open(&c, 1, 0, n)?.unwrap();
        assert_eq!(d.labels, ["Ａ", "a"]);
        let mut bands = vec![];
        d.scan(&c, &|| Ok(()), |i, codes| {
            bands.push((i, codes.len(), codes[0]))
        })?;
        assert_eq!(bands, [(0, BAND, 0), (BAND, 256, 1)]);
        assert!(d
            .scan(&c, &|| Err("stop".into()), |_, _| panic!(
                "scan after cancellation"
            ))
            .is_err());
        c.execute("DELETE FROM split_facets_v1 WHERE part=2", [])?;
        assert!(cell_counts(&c, 1, 1, n, &mask, &|| Ok(())).is_err());
        assert!(d.scan(&c, &|| Ok(()), |_, _| {}).is_err());
        c.execute("DELETE FROM sheets WHERE id=1", [])?;
        assert_eq!(
            c.query_row("SELECT count(*) FROM split_facets_v1", [], |r| r
                .get::<_, usize>(0))?,
            0
        );
        let mut builder = Builder::start(&c, 300, MIN_ROWS)?;
        let mut data = vec![vec!["".into(); 300]; 256];
        data[0][200] = "低基数".to_string();
        for _ in 0..MIN_ROWS / 256 {
            builder.push(&c, 2, &data)?;
        }
        builder.finish(&c, 2)?;
        let cols = han_columns(&c, 2, MIN_ROWS, 300, "低基数")?.unwrap();
        assert!(cols.contains(&200) && cols.contains(&299) && !cols.contains(&0));
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM split_facets_v1 WHERE part=0 AND col>=0",
                [],
                |r| r.get::<_, usize>(0)
            )?,
            MAX_COLUMNS
        );
        assert!(cell_counts(&c, 2, 200, MIN_ROWS, &[], &|| Ok(()))?.is_none());
        assert!(Dictionary::open(&c, 2, 200, MIN_ROWS)?.is_some());
        assert!(Dictionary::open(&c, 2, 299, MIN_ROWS)?.is_none());
        Ok(())
    }
}
