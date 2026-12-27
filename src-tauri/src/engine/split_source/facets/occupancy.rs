//! Blank-cell counts and bitmaps for the leading columns of wide snapshots.
//! This is separate from the value dictionaries: even a column containing
//! millions of distinct IDs can answer "is it empty in this region?".
//! Negative column keys reserve a disjoint namespace in the same transaction.
use super::*;

const LIMIT: usize = 128;
const WORDS: usize = BAND / 64;
fn ordinal(i: usize) -> i64 {
    -1 - i as i64
}

struct Column {
    bits: Vec<u64>,
    blank: usize,
    in_band: usize,
}
#[derive(Default)]
pub(super) struct Writer(Vec<Column>);

impl Writer {
    pub fn new(width: usize) -> Self {
        Self(
            (0..width.min(LIMIT))
                .map(|_| Column {
                    bits: vec![0; WORDS],
                    blank: 0,
                    in_band: 0,
                })
                .collect(),
        )
    }

    pub fn push(&mut self, row: &[String], offset: usize) {
        let offset = offset % BAND;
        let bit = 1 << (offset % 64);
        for (col, value) in self.0.iter_mut().zip(row) {
            if value.trim().is_empty() {
                col.bits[offset / 64] |= bit;
                col.in_band += 1;
            }
        }
    }

    pub fn flush(&mut self, c: &Connection, sheet: i64, seen: usize, last: bool) -> Fallible<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        let tail = seen % BAND;
        let take = if tail == 0 { BAND } else { tail };
        let mut write = c.prepare_cached(
            "INSERT INTO split_facets_v1(sheet_id,col,part,payload) VALUES(?1,?2,?3,?4)",
        )?;
        for (i, col) in self.0.iter_mut().enumerate() {
            let idx = ordinal(i);
            if !last || tail != 0 {
                let data = if col.in_band == 0 {
                    vec![0]
                } else if col.in_band == take {
                    vec![1]
                } else {
                    let raw = col.bits[..take.div_ceil(64)]
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect::<Vec<_>>();
                    compress_to_vec(&raw, 1)
                };
                write.execute(params![sheet, idx, seen.div_ceil(BAND), data])?;
                if col.in_band != 0 {
                    col.blank += col.in_band;
                    col.in_band = 0;
                    col.bits.fill(0);
                }
            }
            if last {
                write.execute(params![
                    sheet,
                    idx,
                    0,
                    serde_json::to_vec(&(seen, col.blank))?
                ])?;
            }
        }
        Ok(())
    }
}

/// Returns (rows, blanks), including the final partial word of a dense mask.
/// None means the accelerator is absent; the caller must inspect actual rows.
pub(in crate::engine) fn counts(
    c: &Connection,
    sheet: i64,
    column: usize,
    count: usize,
    mask: &[u64],
    check: &impl Fn() -> Fallible<()>,
) -> Fallible<Option<(usize, usize)>> {
    if column >= LIMIT || !available(c, count)? {
        return Ok(None);
    }
    let idx = ordinal(column);
    let mut meta = c.prepare_cached(
        "SELECT payload FROM split_facets_v1 WHERE sheet_id=?1 AND col=?2 AND part=0",
    )?;
    let mut row = meta.query(params![sheet, idx])?;
    let Some(header) = row.next()? else {
        return Ok(None);
    };
    let bytes = header.get_ref(0)?.as_bytes()?;
    if bytes.len() > 64 {
        return Err(BROKEN.into());
    }
    let (indexed, blank): (usize, usize) = serde_json::from_slice(bytes)?;
    if indexed != count {
        return Ok(None);
    }
    if blank > count {
        return Err(BROKEN.into());
    }
    if mask.is_empty() {
        return Ok(Some((count, blank)));
    }
    if mask.len() != count.div_ceil(64) {
        return Ok(None);
    }
    let n = mask.iter().map(|w| w.count_ones() as usize).sum::<usize>();
    if blank == 0 || n == 0 {
        return Ok(Some((n, 0)));
    }
    if blank == count {
        return Ok(Some((n, n)));
    }
    let mut stmt=c.prepare_cached("SELECT part,payload FROM split_facets_v1 WHERE sheet_id=?1 AND col=?2 AND part>0 ORDER BY part")?;
    let mut rows = stmt.query(params![sheet, idx])?;
    let mut empty = 0;
    for (part, segment) in mask.chunks(WORDS).enumerate() {
        check()?;
        let row = rows.next()?.ok_or(BROKEN)?;
        if row.get::<_, usize>(0)? != part + 1 {
            return Err(BROKEN.into());
        }
        match row.get_ref(1)?.as_bytes()? {
            [0] => {}
            [1] => {
                empty += segment
                    .iter()
                    .map(|w| w.count_ones() as usize)
                    .sum::<usize>()
            }
            blob => {
                let raw = decompress_to_vec_with_limit(blob, WORDS * 8).map_err(|_| BROKEN)?;
                if raw.len() != segment.len() * 8 {
                    return Err(BROKEN.into());
                }
                for (bytes, word) in raw.as_chunks::<8>().0.iter().zip(segment) {
                    let bits = u64::from_le_bytes(*bytes);
                    empty += (bits & word).count_ones() as usize;
                }
            }
        }
    }
    if rows.next()?.is_some() || empty > blank || n - empty > count - blank {
        return Err(BROKEN.into());
    }
    Ok(Some((n, empty)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Deliberately independent blanks. A repeating pattern understates the
    // storage cost of the auxiliary bitmaps in irregular extracts.
    fn mixed(n: usize, width: usize) -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("irregular.db");
        let c = Connection::open(&file)?;
        c.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE sheets(id INTEGER PRIMARY KEY); INSERT INTO sheets VALUES(1);")?;
        c.execute_batch(CREATE)?;
        let mut expected = vec![(0, 0); width];
        let mut mask = vec![0u64; n.div_ceil(64)];
        let mut selected = 0;
        let mut writer = Writer::new(width);
        let mut row = vec![String::with_capacity(3); width];
        let mut state = 0xef9cb7f4a7c15u64;
        let mut draw = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let tx = c.unchecked_transaction()?;
        for i in 0..n {
            let hit = draw() % 5 < 2;
            if hit {
                mask[i / 64] |= 1 << (i % 64);
                selected += 1;
            }
            for (col, value) in row.iter_mut().enumerate() {
                value.clear();
                let rnd = draw();
                if rnd & 1 == 1 {
                    if rnd & 2 == 2 {
                        value.push('\u{3000}');
                    }
                    expected[col].0 += 1;
                    expected[col].1 += usize::from(hit);
                } else {
                    value.push('x');
                }
            }
            writer.push(&row, i);
            if (i + 1) % BAND == 0 {
                writer.flush(&tx, 1, i + 1, false)?;
            }
        }
        writer.flush(&tx, 1, n, true)?;
        tx.commit()?;
        for (i, (blanks, matched)) in expected.into_iter().enumerate() {
            assert_eq!(counts(&c, 1, i, n, &[], &|| Ok(()))?, Some((n, blanks)));
            assert_eq!(
                counts(&c, 1, i, n, &mask, &|| Ok(()))?,
                Some((selected, matched))
            );
        }
        let bytes: i64 = c.query_row(
            "SELECT sum(length(payload)) FROM split_facets_v1",
            [],
            |r| r.get(0),
        )?;
        eprintln!(
            "irregular rows={n} cols={width} selected={selected} payload={bytes} db={}",
            fs::metadata(&file)?.len()
        );
        assert!(bytes as usize <= (n.div_ceil(8) + n.div_ceil(BAND) * 128 + 64) * width);
        c.execute(
            "UPDATE split_facets_v1 SET payload=x'0102' WHERE col=-1 AND part=1",
            [],
        )?;
        assert!(counts(&c, 1, 0, n, &mask, &|| Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn exact_mixed_blanks_in_full_and_partial_bands() -> Fallible<()> {
        mixed(BAND + 123, 11)?;
        mixed(BAND, 3)
    }
    #[test]
    #[ignore = "measures the auxiliary index at one billion cells"]
    fn billion_irregular_blanks() -> Fallible<()> {
        mixed(10_000_000, 100)
    }
}
