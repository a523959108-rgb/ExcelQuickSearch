//! A key with millions of distinct check tuples would concentrate them all in
//! one partition. Split that key again by the full tuple, preserving the first
//! source row, its excluded ordinals and the first different source row. No
//! second wide-row scan, and no change to first-qualifying-row semantics.
use super::*;

#[derive(Default)]
pub(super) struct Key {
    pub targets: Span,
    pub uses: u32,
    first: u32,
    first_value: Vec<u8>,
    first_equal: Matches,
    different: u32,
    ordinal: u32,
}

impl Key {
    pub fn observe(&mut self, row: u32, tuple: &[u8]) {
        if self.first == 0 {
            self.first = row;
            self.first_value = tuple.to_owned();
        } else if self.different == 0 && self.first_value != tuple {
            self.different = row;
        }
    }

    fn record(&self, row: u32) -> Record {
        Record {
            row,
            target: self.targets,
            uses: self.uses,
            flags: if row == self.first { FIRST } else { 0 },
            extra: if row == self.different {
                self.first_equal.span
            } else {
                Span::default()
            },
            ..Default::default()
        }
    }
}

pub(super) fn join(
    plan: &mut Plan,
    input: &mut Store,
    pair: &Pair,
    mut keys: HashMap<Vec<u8>, Key>,
    task: u64,
    budget: usize,
) -> Fallible<()> {
    let mut nested = Store::new()?;
    let hash = RandomState::new();
    let mut parts: Vec<Pair> = (0..PARTITIONS).map(|_| Pair::default()).collect();
    let bucket = |key: &[u8], tuple: &[u8]| (hash.hash_one((key, tuple)) as usize) % PARTITIONS;
    let mut bytes = 0;
    entries(&pair.target, input, task, |_, key, tuple| {
        if let Some(h) = keys.get_mut(key) {
            if h.first_value == tuple {
                h.first_equal.push(h.ordinal, &mut bytes);
                if bytes > budget / 2 {
                    return Err(Capacity.into());
                }
            } else {
                let batch = &mut parts[bucket(key, tuple)].target;
                encode_bytes(batch, &mut nested, h.ordinal, key, tuple)?;
            }
            h.ordinal += 1;
        }
        Ok(())
    })?;
    for h in keys.values_mut() {
        h.first_equal.save(plan, task)?;
    }
    entries(&pair.source, input, task, |row, key, tuple| {
        if let Some(h) = keys.get_mut(key) {
            if h.first_value == tuple {
                let mut record = h.record(row);
                record.mark(tuple, Some(&mut h.first_equal));
                plan.push(record)?;
            } else {
                let batch = &mut parts[bucket(key, tuple)].source;
                encode_bytes(batch, &mut nested, row, key, tuple)?;
            }
        }
        Ok(())
    })?;
    for part in &mut parts {
        part.source.finish(&mut nested)?;
        part.target.finish(&mut nested)?;
    }
    for part in parts {
        check(task)?;
        let mut maps = HashMap::<Vec<u8>, Tuples>::new();
        let mut cost = 0;
        entries(&part.target, &mut nested, task, |ordinal, key, tuple| {
            let groups = match maps.get_mut(key) {
                Some(groups) => groups,
                None => maps.entry(key.to_owned()).or_default(),
            };
            cost -= groups.bytes;
            groups.add(tuple, ordinal);
            cost += groups.bytes;
            if cost > budget * 3 / 4 {
                return Err(Capacity.into());
            }
            Ok(())
        })?;
        for groups in maps.values_mut() {
            groups.save(plan, task)?;
        }
        entries(&part.source, &mut nested, task, |row, key, tuple| {
            let mut record = keys[key].record(row);
            record.mark(
                tuple,
                maps.get_mut(key).and_then(|groups| groups.find(tuple)),
            );
            plan.push(record)
        })?;
    }
    Ok(())
}
