//! One fixed-size descriptor per filtered source row, irrespective of the
//! size of the join. Single matches and singleton ordinals are stored inline.
use super::*;

pub(super) const STATUS: [&str; 8] = [
    "all",
    "blank",
    "none",
    "one",
    "many",
    "same",
    "different",
    "bothBlank",
];
pub(super) const ALL: usize = 0;
pub(super) const BLANK: usize = 1;
pub(super) const NONE: usize = 2;
pub(super) const ONE: usize = 3;
pub(super) const MANY: usize = 4;
pub(super) const SAME: usize = 5;
pub(super) const DIFFERENT: usize = 6;
pub(super) const BOTH: usize = 7;

pub(super) const FIRST: u32 = 1;
pub(super) const FIRST_EQUAL: u32 = 2;
pub(super) const EMPTY_TUPLE: u32 = 4;
pub(super) const EMPTY_KEY: u32 = 8;

#[derive(Default, Clone, Copy)]
pub(super) struct Record {
    pub row: u32,
    pub flags: u32,
    pub uses: u32,
    pub target: Span,
    pub equal: Span,
    // A later source tuple can expose the equal group that was excluded
    // by the first source row under "different" exactly once.
    pub extra: Span,
}

#[derive(Clone, Copy)]
pub(super) enum Selection {
    All,
    None,
    Only(Span),
    Except(Span),
}

impl Selection {
    pub fn count(self, n: u32) -> u32 {
        match self {
            Self::None => 0,
            Self::All => n.max(1),
            Self::Only(group) => group.len,
            Self::Except(group) => n - group.len,
        }
    }

    pub fn ordinal(
        self,
        positions: &mut Positions,
        store: &mut Store,
        k: u32,
        skipped: &mut u32,
    ) -> Fallible<u32> {
        match self {
            Self::All => Ok(k),
            Self::Only(group) => positions.get(store, group, k),
            Self::Except(group) => {
                // Sequential export and empty-column checks retain their last
                // exclusion cursor. Binary-search only when jumping ahead or
                // walking past a long contiguous run of excluded targets.
                let (mut lo, mut hi) = (*skipped, group.len);
                for _ in 0..8 {
                    if lo == hi || positions.get(store, group, lo)? - lo > k {
                        *skipped = lo;
                        return Ok(k + lo);
                    }
                    lo += 1;
                }
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    if positions.get(store, group, mid)? - mid <= k {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                *skipped = lo;
                Ok(k + lo)
            }
            Self::None => unreachable!("empty selection"),
        }
    }
}

impl Record {
    pub const SIZE: usize = 9 * 4;

    pub fn write(self, buf: &mut Vec<u8>) {
        for word in [
            self.row,
            self.flags,
            self.uses,
            self.target.start,
            self.target.len,
            self.equal.start,
            self.equal.len,
            self.extra.start,
            self.extra.len,
        ] {
            buf.extend_from_slice(&word.to_le_bytes());
        }
    }

    pub fn read(raw: &[u8; Self::SIZE]) -> Self {
        let get = |i: usize| u32::from_le_bytes(raw.as_chunks::<4>().0[i]);
        let span = |i| Span {
            start: get(i),
            len: get(i + 1),
        };
        Self {
            row: get(0),
            flags: get(1),
            uses: get(2),
            target: span(3),
            equal: span(5),
            extra: span(7),
        }
    }

    pub fn class(self) -> usize {
        match self.target.len {
            0 if self.flags & EMPTY_KEY != 0 => BLANK,
            0 => NONE,
            1 => ONE,
            _ => MANY,
        }
    }

    pub fn select(self, status: usize, unique: bool) -> Selection {
        use self::Selection::*;
        let first = self.flags & FIRST != 0;
        if status == ALL || status == self.class() {
            return if !unique || first { All } else { None };
        }
        if self.target.len == 0 {
            return None;
        }
        match status {
            DIFFERENT if !unique || first => Except(self.equal),
            DIFFERENT => Only(self.extra),
            SAME | BOTH
                if (status == BOTH) == (self.flags & EMPTY_TUPLE != 0)
                    && (!unique || self.flags & FIRST_EQUAL != 0) =>
            {
                Only(self.equal)
            }
            _ => None,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Totals {
    pub rows: [u64; 8],
    pub unique: [u64; 8],
}

impl Totals {
    pub fn observe(&mut self, r: Record) {
        let n = r.target.len as u64;
        let class = r.class();
        self.rows[class] += n.max(1);
        self.rows[ALL] += n.max(1);
        if n == 0 {
            return;
        }
        let first = r.flags & FIRST != 0;
        if first {
            self.unique[class] += n;
            self.unique[ALL] += n;
        }
        let equal = r.equal.len as u64;
        let verdict = if r.flags & EMPTY_TUPLE == 0 {
            SAME
        } else {
            BOTH
        };
        self.rows[verdict] += equal;
        self.rows[DIFFERENT] += n - equal;
        if r.flags & FIRST_EQUAL != 0 {
            self.unique[verdict] += equal;
        }
        self.unique[DIFFERENT] += if first { n - equal } else { r.extra.len as u64 };
    }

    pub fn add(&mut self, other: Self) {
        for i in 0..STATUS.len() {
            self.rows[i] += other.rows[i];
            self.unique[i] += other.unique[i];
        }
    }

    pub fn count(&self, status: usize, unique: bool) -> u64 {
        if unique {
            self.unique[status]
        } else {
            self.rows[status]
        }
    }

    pub fn details(&self, status: usize) -> u64 {
        match status {
            BLANK | NONE => 0,
            ALL => self.rows[ONE] + self.rows[MANY],
            _ => self.rows[status],
        }
    }
}
