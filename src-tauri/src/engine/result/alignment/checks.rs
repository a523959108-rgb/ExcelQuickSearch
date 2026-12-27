//! Field comparisons operate on original cell text. Only the join key uses the
//! alias, width and case normalization in linked::alignment_key.
use super::*;

#[derive(Default)]
pub struct Fields {
    pub left: Vec<usize>,
    pub right: Vec<usize>,
}

pub fn value_filter(status: &str) -> bool {
    matches!(status, "different" | "same" | "bothBlank")
}

impl Fields {
    pub fn parse(a: &Value, left: &Side, right: &Side) -> Fallible<Self> {
        let mut fields = Self::default();
        let mut seen = HashSet::new();
        if !a["checks"].is_null() && !a["checks"].is_array() {
            return Err("核对字段配置无效，请重新选择".into());
        }
        let position = |side: &Side, name: &Value| {
            side.headers
                .iter()
                .position(|header| Some(header.as_str()) == name.as_str())
                .ok_or("核对字段不在所选工作表中，请重新选择")
        };
        for pair in list(&a["checks"]) {
            let l = position(left, &pair["source"])?;
            let r = position(right, &pair["target"])?;
            if !seen.insert((l, r)) {
                return Err("核对字段组合重复，请删除重复项".into());
            }
            fields.left.push(l);
            fields.right.push(r);
        }
        for (side, cols) in [(left, &fields.left), (right, &fields.right)] {
            if let Some(&col) = cols.iter().find(|i| side.hidden.contains(i)) {
                return Err(format!(
                    "核对字段「{}」在原表中已隐藏，请换列或关闭「仅原表可见区域」",
                    side.headers[col]
                )
                .into());
            }
        }
        Ok(fields)
    }

    pub fn enabled(&self) -> bool {
        !self.left.is_empty()
    }

    pub fn compare(&self, left: &[String], right: &[String]) -> (&'static str, Vec<usize>) {
        let mut changed = vec![];
        let mut blank = true;
        for (i, (&l, &r)) in self.left.iter().zip(&self.right).enumerate() {
            let a = left[l].trim();
            let b = right[r].trim();
            blank &= a.is_empty() && b.is_empty();
            if a != b {
                changed.push(i);
            }
        }
        let verdict = if !changed.is_empty() {
            "different"
        } else if blank {
            "bothBlank"
        } else {
            "same"
        };
        (verdict, changed)
    }

    pub fn annotate(&self, item: &mut Value, left: &[String], right: &[String]) {
        if self.enabled() && !right.is_empty() {
            let (verdict, changed) = self.compare(left, right);
            item["verdict"] = verdict.into();
            item["changed"] = changed.into();
        }
    }
}

// A vector preserves field boundaries even if the text contains separators,
// empty cells, tabs, or embedded newlines. Never cast codes or money to f64.
pub type Token = Vec<String>;
pub fn token(values: &[String], columns: &[usize]) -> Token {
    columns
        .iter()
        .map(|&i| values[i].trim().to_owned())
        .collect()
}

pub struct Group {
    ordinals: Vec<u32>,
    count: usize,
    blank: bool,
}

// Each group belongs to one primary key and one exact tuple of values. The
// accelerated plan discards the text dictionary after the source scan.
#[derive(Default)]
pub struct Groups {
    ids: HashMap<(u32, Token), u32>,
    pub sets: Vec<Group>,
}

impl Groups {
    pub fn register(&mut self, key: u32, values: Token, cost: &mut usize) -> Option<u32> {
        if values.is_empty() {
            return None;
        }
        let entry = self.ids.entry((key, values));
        Some(*entry.or_insert_with_key(|(_, cells)| {
            *cost += 152 + cells.iter().map(|c| c.len() + 24).sum::<usize>();
            let id = self.sets.len() as u32;
            self.sets.push(Group {
                blank: cells.iter().all(String::is_empty),
                ordinals: vec![],
                count: 0,
            });
            id
        }))
    }

    pub fn add(&mut self, key: u32, values: Token, ordinal: u32, cost: &mut usize) {
        if let Some(id) = self.register(key, values, cost) {
            self.record(id, ordinal, true, cost);
        }
    }

    pub fn record(&mut self, id: u32, ordinal: u32, cache: bool, cost: &mut usize) {
        let group = &mut self.sets[id as usize];
        group.count += 1;
        if cache {
            super::push_position(&mut group.ordinals, ordinal, cost);
        }
    }

    pub fn find(&self, key: u32, values: Token) -> Option<u32> {
        if values.is_empty() {
            return None;
        }
        self.ids.get(&(key, values)).copied()
    }
}

#[derive(Copy, Clone)]
pub enum Pick {
    All,
    None,
    Only(u32),
    Except(u32),
}

impl Pick {
    // Detail selection is independent of previous source rows. A compact
    // page index can reconstruct it for just one block at read time.
    pub fn detail(filter: &str, equal: Option<u32>, sets: &[Group]) -> Self {
        match filter {
            "different" => equal.map_or(Self::All, Self::Except),
            "same" | "bothBlank" => equal
                .filter(|&g| sets[g as usize].blank == (filter == "bothBlank"))
                .map_or(Self::None, Self::Only),
            _ => Self::All,
        }
    }

    pub fn count(self, n: usize, sets: &[Group]) -> usize {
        match self {
            Self::All => n,
            Self::None => 0,
            Self::Only(g) => sets[g as usize].count,
            Self::Except(g) => n - sets[g as usize].count,
        }
    }

    pub fn includes(self, group: Option<u32>) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::Only(g) => Some(g) == group,
            Self::Except(g) => Some(g) != group,
        }
    }

    // Select the k-th surviving target in original Excel order without walking
    // every matching row on earlier pages, even for very large duplicate runs.
    pub fn ordinal(self, k: usize, sets: &[Group]) -> usize {
        match self {
            Self::All => k,
            Self::Only(g) => sets[g as usize].ordinals[k] as usize,
            Self::Except(g) => {
                let excluded = &sets[g as usize].ordinals;
                let (mut lo, mut hi) = (0, excluded.len());
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    if excluded[mid] as usize - mid <= k {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                k + lo
            }
            Self::None => unreachable!("empty selection"),
        }
    }
}

#[derive(Default)]
pub struct Summary {
    same: u64,
    different: u64,
    blank: u64,
    seen: HashSet<u32>,
    pending: HashMap<u32, u32>,
}

impl Summary {
    pub fn counts(self) -> Self {
        Self {
            seen: HashSet::new(),
            pending: HashMap::new(),
            ..self
        }
    }

    pub fn write(&self, page: &mut Value) {
        page["same"] = self.same.into();
        page["different"] = self.different.into();
        page["bothBlank"] = self.blank.into();
    }

    // Return the matching pairs and the subset of newly encountered target
    // rows. Counts are computed before pagination and before de-duplication.
    pub fn select(
        &mut self,
        filter: &str,
        key: u32,
        first: bool,
        n: usize,
        equal: Option<u32>,
        sets: &[Group],
    ) -> (Pick, Pick) {
        let same = equal.map_or(0, |g| sets[g as usize].count);
        let blank = equal.is_some_and(|g| sets[g as usize].blank);
        self.different += (n - same) as u64;
        if blank {
            self.blank += same as u64;
        } else {
            self.same += same as u64;
        }
        let detail = Pick::detail(filter, equal, sets);
        if filter == "different" {
            // A first source row covers every target except its equal tuple.
            // The first different source tuple covers the entire remainder.
            let unique = if first {
                if let Some(g) = equal {
                    self.pending.insert(key, g);
                }
                detail
            } else if self.pending.get(&key).is_some_and(|&g| Some(g) != equal) {
                Pick::Only(self.pending.remove(&key).unwrap())
            } else {
                Pick::None
            };
            (detail, unique)
        } else if matches!(filter, "same" | "bothBlank") {
            let Pick::Only(g) = detail else {
                return (Pick::None, Pick::None);
            };
            (
                Pick::Only(g),
                if self.seen.insert(g) {
                    Pick::Only(g)
                } else {
                    Pick::None
                },
            )
        } else {
            (Pick::All, if first { Pick::All } else { Pick::None })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skipping_equal_ordinals_preserves_sparse_and_adjacent_targets() {
        for bits in 0..1024 {
            let ordinals: Vec<_> = (0..10).filter(|p| bits & (1 << p) != 0).collect();
            let sets = [Group {
                count: ordinals.len(),
                ordinals,
                blank: false,
            }];
            let remaining: Vec<_> = (0..10).filter(|p| bits & (1 << p) == 0).collect();
            let pick = Pick::Except(0);
            assert_eq!(pick.count(10, &sets), remaining.len());
            for (k, p) in remaining.into_iter().enumerate() {
                assert_eq!(pick.ordinal(k, &sets), p);
            }
        }
    }
}
