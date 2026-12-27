//! Symmetric comparison for two very large sheets. Each wide SQLite row is
//! projected once. Encrypted hash partitions preserve row order on each side.
//! Hashes route rows only: full keys and exact field tuples decide matches.
//! Each resulting source descriptor goes to its original physical block.
use super::*;
use crate::engine::align_progress::report;
use accelerated::Scan;
use std::hash::{BuildHasher, RandomState};

mod heavy;
mod record;
pub(in crate::engine::result) mod store;
mod view;
use record::*;
use store::{Batch, Capacity, Positions, Span, Store};

const PARTITIONS: usize = 128;
const BLOCKS: usize = 512;
const MIN_BLOCK: usize = 512;

pub(in super::super) fn suitable(left: &Side, right: &Side) -> bool {
    #[cfg(test)]
    if tests::FORCE.get() {
        return true;
    }
    // Preserve the faster in-memory plans when either side fits comfortably.
    left.max_rows.min(right.max_rows) >= 100_000
        && left.max_rows.saturating_add(right.max_rows) >= 800_000
}

#[derive(Default)]
struct Pair {
    source: Batch,
    target: Batch,
}

#[derive(Default)]
struct Block {
    records: Batch,
    ends: Totals,
}

pub(in super::super) struct Plan {
    store: Store,
    positions: Positions,
    fields: checks::Fields,
    blocks: Vec<Block>,
    block_rows: u32,
    classes: [u32; 4],
    pub(in super::super) sources: usize,
    pub(in super::super) targets: usize,
    empty: [Option<Vec<usize>>; 8],
    current: Option<(usize, Vec<Record>)>,
}

// For a multi-field tuple preserve each field boundary, including NULs,
// separators and empty cells. The empty encoding denotes all-blank cells.
fn encode(
    batch: &mut Batch,
    store: &mut Store,
    row: u32,
    key: &str,
    cells: checks::Token,
) -> Fallible<()> {
    let tuple = if cells.iter().all(String::is_empty) {
        vec![]
    } else if cells.len() == 1 {
        cells.into_iter().next().unwrap().into_bytes()
    } else {
        let mut tuple = Vec::with_capacity(cells.iter().map(|s| s.len() + 4).sum());
        for cell in cells {
            tuple.extend_from_slice(&(cell.len() as u32).to_le_bytes());
            tuple.extend_from_slice(cell.as_bytes());
        }
        tuple
    };
    encode_bytes(batch, store, row, key.as_bytes(), &tuple)
}

fn encode_bytes(
    batch: &mut Batch,
    store: &mut Store,
    row: u32,
    key: &[u8],
    tuple: &[u8],
) -> Fallible<()> {
    let record = 12 + key.len() + tuple.len();
    let buf = batch.reserve(store, record)?;
    for word in [row, key.len() as u32, tuple.len() as u32] {
        buf.extend_from_slice(&word.to_le_bytes());
    }
    buf.extend_from_slice(key);
    buf.extend_from_slice(tuple);
    if record > 16 * 1024 {
        batch.flush(store)?;
    }
    Ok(())
}

fn entries(
    batch: &Batch,
    store: &mut Store,
    task: u64,
    mut emit: impl FnMut(u32, &[u8], &[u8]) -> Fallible<()>,
) -> Fallible<()> {
    batch.visit(store, task, |mut bytes| {
        while !bytes.is_empty() {
            let row = u32::from_le_bytes(bytes[..4].try_into()?);
            let key_len = u32::from_le_bytes(bytes[4..8].try_into()?) as usize;
            let tuple_len = u32::from_le_bytes(bytes[8..12].try_into()?) as usize;
            let (key, rest) = bytes[12..].split_at(key_len);
            let (tuple, rest) = rest.split_at(tuple_len);
            emit(row, key, tuple)?;
            bytes = rest;
        }
        Ok(())
    })
}

#[derive(Default)]
struct Matches {
    rows: Vec<u32>,
    span: Span,
    touched: bool,
}

impl Matches {
    fn len(&self) -> u32 {
        if self.rows.is_empty() {
            self.span.len
        } else {
            self.rows.len() as u32
        }
    }

    fn push(&mut self, value: u32, cost: &mut usize) {
        // Most unique codes require no position allocation at all.
        if self.span.len == 0 {
            self.span = Span {
                start: value,
                len: 1,
            };
            return;
        }
        if self.rows.is_empty() {
            push_position(&mut self.rows, self.span.start, cost);
        }
        push_position(&mut self.rows, value, cost);
    }

    fn save(&mut self, plan: &mut Plan, task: u64) -> Fallible<()> {
        if !self.rows.is_empty() {
            self.span = plan.positions.add(&mut plan.store, &self.rows, task)?;
            self.rows = Vec::new();
        }
        Ok(())
    }
}

#[derive(Default)]
struct Tuples {
    // Store the first field tuple inline, without a second hash table per
    // singleton key. Allocate a dictionary only for additional distinct tuples.
    first: Option<(Vec<u8>, Matches)>,
    rest: HashMap<Vec<u8>, Matches>,
    bytes: usize,
}

impl Tuples {
    fn add(&mut self, value: &[u8], ordinal: u32) {
        let (first, group) = self.first.get_or_insert_with(|| {
            self.bytes += value.len();
            (value.to_vec(), Matches::default())
        });
        let group = if value == first {
            group
        } else if let Some(group) = self.rest.get_mut(value) {
            group
        } else {
            self.bytes += 160 + value.len();
            self.rest.entry(value.to_vec()).or_default()
        };
        group.push(ordinal, &mut self.bytes);
    }

    fn find(&mut self, value: &[u8]) -> Option<&mut Matches> {
        let (first, group) = self.first.as_mut()?;
        if value == first {
            Some(group)
        } else {
            self.rest.get_mut(value)
        }
    }

    fn save(&mut self, plan: &mut Plan, task: u64) -> Fallible<()> {
        if let Some((_, group)) = &mut self.first {
            group.save(plan, task)?;
        }
        for (i, group) in self.rest.values_mut().enumerate() {
            if i % 4096 == 0 {
                check(task)?;
            }
            group.save(plan, task)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Run {
    targets: Matches,
    groups: Tuples,
    pending: Span,
    uses: u32,
    heavy: Option<Box<heavy::Key>>,
}

impl Record {
    fn mark(&mut self, tuple: &[u8], group: Option<&mut Matches>) {
        if let Some(group) = group {
            self.equal = group.span;
            if tuple.is_empty() {
                self.flags |= EMPTY_TUPLE;
            }
            if !group.touched {
                group.touched = true;
                self.flags |= FIRST_EQUAL;
            }
        }
    }
}

impl Run {
    fn record(&mut self, row: u32, tuple: &[u8]) -> Record {
        let mut r = Record {
            row,
            uses: self.uses,
            target: self.targets.span,
            ..Default::default()
        };
        r.mark(tuple, self.groups.find(tuple));
        if !self.targets.touched {
            self.targets.touched = true;
            r.flags |= FIRST;
            self.pending = r.equal;
        } else if self.pending.len != 0 && self.pending != r.equal {
            r.extra = std::mem::take(&mut self.pending);
        }
        r
    }
}

impl Plan {
    pub(in super::super) fn build(
        c: &Connection,
        a: &Value,
        left: &Side,
        right: &Side,
        task: u64,
    ) -> Fallible<Option<Self>> {
        match Self::prepare(c, a, left, right, task, accelerated::BUDGET) {
            Ok(plan) => Ok(Some(plan)),
            Err(e) if e.is::<Capacity>() => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn prepare(
        c: &Connection,
        a: &Value,
        left: &Side,
        right: &Side,
        task: u64,
        budget: usize,
    ) -> Fallible<Self> {
        check(task)?;
        let fields = checks::Fields::parse(a, left, right)?;
        let (source_key, target_key) =
            linked::alignment_keys(a, &left.headers[left.col], &right.headers[right.col])?;
        let mut scan = Scan::new(c, a, &fields, task)?;
        scan.progress = true;
        let mut input = Store::new()?;
        let mut pairs: Vec<Pair> = (0..PARTITIONS).map(|_| Pair::default()).collect();
        let hash = RandomState::new();
        let bucket = |key: &str| (hash.hash_one(key) as usize) % PARTITIONS;
        let (mut sources, mut targets) = (0, 0);
        report("target", 0, right.max_rows)?;
        scan.keys(c, right, false, target_key, |row, key, tuple| {
            if !key.is_empty() {
                targets += 1;
                encode(
                    &mut pairs[bucket(&key)].target,
                    &mut input,
                    row,
                    &key,
                    tuple,
                )?;
            }
            Ok(true)
        })?;
        for pair in &mut pairs {
            pair.target.finish(&mut input)?;
        }
        report("target", right.max_rows, right.max_rows)?;
        report("source", 0, left.max_rows)?;
        scan.keys(c, left, true, source_key, |row, key, tuple| {
            sources += 1;
            encode(
                &mut pairs[bucket(&key)].source,
                &mut input,
                row,
                &key,
                tuple,
            )?;
            Ok(true)
        })?;
        for pair in &mut pairs {
            pair.source.finish(&mut input)?;
        }
        report("source", left.max_rows, left.max_rows)?;
        let block_rows = left.max_rows.div_ceil(BLOCKS).clamp(MIN_BLOCK, 65536) as u32;
        let mut plan = Self {
            store: Store::new()?,
            positions: Positions::default(),
            fields,
            blocks: vec![],
            block_rows,
            classes: [0; 4],
            sources,
            targets,
            empty: Default::default(),
            current: None,
        };
        report("match", 0, PARTITIONS)?;
        for (index, pair) in pairs.into_iter().enumerate() {
            check(task)?;
            plan.join(&mut input, pair, task, budget)?;
            report("match", index + 1, PARTITIONS)?;
        }
        drop(input);
        plan.positions.finish(&mut plan.store)?;
        let mut totals = Totals::default();
        for block in &mut plan.blocks {
            check(task)?;
            block.records.finish(&mut plan.store)?;
            totals.add(block.ends);
            block.ends = totals;
        }
        Ok(plan)
    }

    fn push(&mut self, record: Record) -> Fallible<()> {
        self.classes[record.class() - 1] += 1;
        let index = ((record.row - 1) / self.block_rows) as usize;
        if index >= BLOCKS * 2 {
            return Err(Capacity.into());
        }
        if index >= self.blocks.len() {
            self.blocks.resize_with(index + 1, Block::default);
        }
        let block = &mut self.blocks[index];
        block.ends.observe(record);
        record.write(block.records.reserve(&mut self.store, Record::SIZE)?);
        Ok(())
    }

    fn join(&mut self, input: &mut Store, pair: Pair, task: u64, budget: usize) -> Fallible<()> {
        let mut runs = HashMap::<Vec<u8>, Run>::new();
        let mut cost = 0;
        entries(&pair.target, input, task, |row, key, tuple| {
            let run = match runs.get_mut(key) {
                Some(run) => run,
                None => {
                    cost += 512 + key.len();
                    runs.entry(key.to_owned()).or_default()
                }
            };
            if self.fields.enabled() && run.heavy.is_none() {
                cost -= run.groups.bytes;
                run.groups.add(tuple, run.targets.len());
                if run.groups.bytes > budget / 64 && run.groups.rest.len() > 128 {
                    // One very common code with widely varying amounts must
                    // not force all other codes back to repeated table scans.
                    run.heavy = Some(Box::default());
                    run.groups = Tuples::default();
                }
                cost += run.groups.bytes;
            }
            run.targets.push(row, &mut cost);
            if cost > budget * 3 / 4 {
                return Err(Capacity.into());
            }
            Ok(())
        })?;
        // Count all uses, even for a page filtered to one verdict. A second
        // pass here touches only a compact encrypted projection, never SQLite.
        entries(&pair.source, input, task, |row, key, tuple| {
            if let Some(run) = runs.get_mut(key) {
                run.uses += 1;
                if let Some(h) = &mut run.heavy {
                    h.observe(row, tuple);
                }
            }
            Ok(())
        })?;
        let mut heavy = HashMap::new();
        for (i, (key, run)) in runs.iter_mut().enumerate() {
            if i % 4096 == 0 {
                check(task)?;
            }
            if run.uses == 0 {
                continue;
            }
            run.targets.save(self, task)?;
            if let Some(mut h) = run.heavy.take() {
                h.uses = run.uses;
                h.targets = run.targets.span;
                heavy.insert(key.clone(), *h);
            } else {
                run.groups.save(self, task)?;
            }
        }
        entries(&pair.source, input, task, |row, key, tuple| {
            let record = match runs.get_mut(key) {
                Some(_) if !heavy.is_empty() && heavy.contains_key(key) => return Ok(()),
                Some(run) => run.record(row, tuple),
                None => Record {
                    row,
                    flags: if key.is_empty() { EMPTY_KEY } else { 0 },
                    ..Default::default()
                },
            };
            self.push(record)
        })?;
        drop(runs);
        if !heavy.is_empty() {
            heavy::join(self, input, &pair, heavy, task, budget)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
