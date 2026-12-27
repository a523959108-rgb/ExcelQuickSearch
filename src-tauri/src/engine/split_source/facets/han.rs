//! A negative test for common text found in the wrong field. Use a
//! fixed-size sketch per column, including identifiers too varied to keep
//! in a dictionary. Collisions only cause extra work, never a positive hit.
use super::*;

const SKETCH_ID: i64 = -1024; // separate from the 128 occupancy columns
type Bits = [u64; 4];

fn record(bits: &mut Bits, value: &str) {
    if !value.is_ascii() {
        for ch in value.chars() {
            if ('\u{3400}'..='\u{9fff}').contains(&ch) {
                let bit = (ch as u32).wrapping_mul(0x9e3779b1) >> 24;
                bits[bit as usize / 64] |= 1u64 << (bit % 64);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Writer(Vec<Bits>);

impl Writer {
    pub fn new(width: usize) -> Self {
        Self(vec![Bits::default(); width.min(MAX_SAMPLE_COLUMNS)])
    }
    pub fn push(&mut self, row: &[String]) {
        for (bits, value) in self.0.iter_mut().zip(row) {
            record(bits, value)
        }
    }
    pub fn finish(&self, c: &Connection, sheet: i64, count: usize) -> Fallible<()> {
        if !self.0.is_empty() {
            c.execute(
                "INSERT INTO split_facets_v1(sheet_id,col,part,payload) VALUES(?1,?2,0,?3)",
                params![sheet, SKETCH_ID, serde_json::to_vec(&(count, &self.0))?],
            )?;
        }
        Ok(())
    }
}

// Older snapshots, uncovered columns and uncertain row spans are always
// treated as possible matches. Normalization does not alter Han characters.
pub(in crate::engine) fn candidates(
    c: &Connection,
    sheet: i64,
    count: usize,
    width: usize,
    word: &str,
) -> Fallible<Option<Vec<usize>>> {
    let mut required = Bits::default();
    record(&mut required, word);
    if required == Bits::default() || !available(c, count)? {
        return Ok(None);
    }
    let mut st = c.prepare_cached(
        "SELECT payload FROM split_facets_v1 WHERE sheet_id=?1 AND col=?2 AND part=0",
    )?;
    let mut rs = st.query(params![sheet, SKETCH_ID])?;
    let Some(row) = rs.next()? else {
        return Ok(None);
    };
    let raw = row.get_ref(0)?.as_bytes()?;
    if raw.len() > MAX_SAMPLE_COLUMNS * 90 + 64 {
        return Err(BROKEN.into());
    }
    let (seen, bits): (usize, Vec<Bits>) = serde_json::from_slice(raw)?;
    if seen != count || bits.len() != width.min(MAX_SAMPLE_COLUMNS) {
        return Ok(None);
    }
    Ok(Some(
        (0..width)
            .filter(|&i| {
                bits.get(i).is_none_or(|b| {
                    b.iter()
                        .zip(required)
                        .all(|(&present, need)| present & need == need)
                })
            })
            .collect(),
    ))
}
