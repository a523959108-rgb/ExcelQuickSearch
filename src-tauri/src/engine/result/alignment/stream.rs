//! Keep the smaller dictionary when one side is a temporary table. If both
//! dictionaries are large, finish consecutive windows of filtered source rows
//! in order. A scan never produces the Cartesian product or a scratch file.
use super::*;
use accelerated::Scan;
use std::ops::Range;

struct Scope<'a> {
    c: &'a Connection,
    a: &'a Value,
    left: &'a Side,
    right: &'a Side,
    fields: &'a checks::Fields,
    source_key: &'a (dyn Fn(&str) -> String + Sync),
    target_key: &'a (dyn Fn(&str) -> String + Sync),
    filter: &'a str,
    task: u64,
    budget: usize,
}

#[derive(Default)]
struct Run {
    rows: Vec<u32>,
    count: usize,
    uses: usize,
}

struct Source {
    row: u32,
    code: Option<u32>,
    equal: Option<u32>,
    blank: bool,
}

#[derive(Default)]
struct Window {
    keys: HashMap<String, u32>,
    runs: Vec<Run>,
    groups: checks::Groups,
    sources: Vec<Source>,
    bytes: usize,
}

impl Window {
    fn register(&mut self, key: String) -> u32 {
        *self.keys.entry(key).or_insert_with_key(|key| {
            let code = self.runs.len() as u32;
            self.bytes += 144 + key.capacity();
            self.runs.push(Run::default());
            code
        })
    }

    // With a small target, index it once and stream an arbitrarily large
    // source. In the opposite direction only collect rows for keys present in
    // this source window. An unrelated target tuple cannot equal a source cell.
    fn targets(&mut self, s: &Scope<'_>, restricted: bool) -> Fallible<bool> {
        if restricted && self.keys.is_empty() {
            return Ok(true);
        }
        let mut scan = Scan::new(s.c, s.a, s.fields, s.task)?;
        scan.keys(s.c, s.right, false, s.target_key, |row, key, cells| {
            if key.is_empty() {
                return Ok(true);
            }
            let (code, equal) = if restricted {
                let Some(&code) = self.keys.get(&key) else {
                    return Ok(true);
                };
                (code, self.groups.find(code, cells))
            } else {
                let code = self.register(key);
                (code, self.groups.register(code, cells, &mut self.bytes))
            };
            let run = &mut self.runs[code as usize];
            let cache = self.bytes < s.budget;
            if let Some(group) = equal {
                self.groups
                    .record(group, run.count as u32, cache, &mut self.bytes);
            }
            if cache {
                push_position(&mut run.rows, row, &mut self.bytes);
            }
            run.count += 1;
            Ok(restricted || self.bytes <= s.budget && cache)
        })
    }

    fn source(&mut self, row: u32, key: String, cells: checks::Token, collect: bool) -> Source {
        let blank = key.is_empty();
        let code = if collect && !blank {
            Some(self.register(key))
        } else {
            self.keys.get(&key).copied()
        };
        let equal = code.and_then(|code| {
            if collect {
                self.groups.register(code, cells, &mut self.bytes)
            } else {
                self.groups.find(code, cells)
            }
        });
        Source {
            row,
            code,
            equal,
            blank,
        }
    }

    // Ordinary duplicate runs support arithmetic paging. If even the compact
    // position vectors exceed the budget, keep exact counts and recover only
    // the requested matches from the same snapshot, in original target order.
    fn visit(
        &self,
        s: &Scope<'_>,
        code: u32,
        pick: Pick,
        range: Range<usize>,
        mut emit: impl FnMut(usize, u32) -> Fallible<bool>,
    ) -> Fallible<()> {
        if range.is_empty() {
            return Ok(());
        }
        let run = &self.runs[code as usize];
        if run.rows.len() == run.count {
            for pos in range {
                if pos % 4096 == 0 {
                    check(s.task)?;
                }
                let ordinal = pick.ordinal(pos, &self.groups.sets);
                if !emit(ordinal, run.rows[ordinal])? {
                    break;
                }
            }
            return Ok(());
        }
        let mut scan = Scan::new(s.c, s.a, s.fields, s.task)?;
        let (mut ordinal, mut pos) = (0usize, 0usize);
        scan.keys(s.c, s.right, false, s.target_key, |row, key, cells| {
            if self.keys.get(&key) == Some(&code) {
                let selected = pick.includes(self.groups.find(code, cells));
                if selected {
                    if pos >= range.start && !emit(ordinal, row)? {
                        return Ok(false);
                    }
                    pos += 1;
                }
                ordinal += 1;
            }
            Ok(pos < range.end)
        })?;
        Ok(())
    }
}

// Only needed when the source itself spans multiple windows. Lazily allocate
// one bit per physical target row in blocks, so gaps in Excel row numbers do
// not cause an allocation proportional to the highest row number.
#[derive(Default)]
struct Seen {
    first: u32,
    blocks: HashMap<u32, Box<[u64; 64]>>,
}

impl Seen {
    fn insert(&mut self, row: u32, budget: usize) -> Option<bool> {
        use std::collections::hash_map::Entry;
        // Include room for the hash table alongside each 512-byte block.
        let room = self.blocks.len() < budget / 640;
        let block = match self.blocks.entry(row / 4096) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) if room => entry.insert(Box::new([0; 64])),
            Entry::Vacant(_) => return None,
        };
        let word = &mut block[(row / 64 % 64) as usize];
        let mask = 1 << (row % 64);
        let new = *word & mask == 0;
        *word |= mask;
        Some(new)
    }

    // A very sparse sheet can exhaust even the block budget. For uncached
    // blocks test this target against the earlier filtered source prefix.
    // Within the window Summary::select already returns a disjoint subset.
    fn is_new(&mut self, s: &Scope<'_>, row: u32) -> Fallible<bool> {
        if let Some(new) = self.insert(row, s.budget / 16) {
            return Ok(new);
        }
        let raw: String = s.c.query_row(
            "SELECT values_json FROM rows WHERE sheet_id=?1 AND excel_row_num=?2",
            params![s.right.id, row],
            |r| r.get(0),
        )?;
        let values: Vec<String> = serde_json::from_str(&raw)?;
        let target = (s.target_key)(&values[s.right.col]);
        let tuple = checks::token(&values, &s.fields.right);
        let mut found = false;
        let mut scan = Scan::new(s.c, s.a, s.fields, s.task)?;
        scan.keys(s.c, s.left, true, s.source_key, |rn, key, cells| {
            if rn >= self.first {
                return Ok(false);
            }
            found = key == target
                && match s.filter {
                    "different" => cells != tuple,
                    // Only targets that qualify for the current filter reach here.
                    "same" | "bothBlank" => cells == tuple,
                    _ => true,
                };
            Ok(!found)
        })?;
        Ok(!found)
    }
}

struct Output<'db, 'visitor> {
    get: rusqlite::Statement<'db>,
    empty: Option<Empty<'db>>,
    export: Option<report::Export<'visitor>>,
    wanted: Range<usize>,
    unique: bool,
    items: Vec<Value>,
    reply_bytes: usize,
    source: Hit,
    counts: [usize; 4],
    total: usize,
    details: usize,
    distinct: usize,
    summary: checks::Summary,
    seen: Option<Seen>,
}

impl Output<'_, '_> {
    fn fetch(&mut self, side: &Side, row: u32) -> Fallible<(Vec<String>, usize)> {
        let raw: String = self.get.query_row(params![side.id, row], |r| r.get(0))?;
        let mut values = serde_json::from_str::<Vec<String>>(&raw)?;
        side.mask(&mut values);
        Ok((values, raw.len()))
    }

    fn emit(
        &mut self,
        s: &Scope<'_>,
        src: &Source,
        status: &str,
        count: usize,
        ordinal: usize,
        row: Option<u32>,
    ) -> Fallible<()> {
        check(s.task)?;
        if self.source.row != src.row {
            self.source.values = self.fetch(s.left, src.row)?.0;
            self.source.row = src.row;
        }
        let (values, bytes) = match row {
            Some(row) => self.fetch(s.right, row)?,
            None => (vec![], 0),
        };
        if let Some(export) = &mut self.export {
            return export.push(&self.source, row, &values, status, s.fields);
        }
        let left = &self.source.values;
        self.reply_bytes += bytes + left.iter().map(String::len).sum::<usize>();
        if self.reply_bytes > 12 * 1024 * 1024 {
            return Err("本页长文本过多，请减少每页行数".into());
        }
        let mut item = json!({"left":left,"sourceRow":src.row,"right":values,"targetRow":row,
            "status":status,"ordinal":ordinal+1,"count":count,"key":(s.source_key)(&left[s.left.col])});
        s.fields.annotate(&mut item, left, &values);
        self.items.push(item);
        Ok(())
    }

    fn consume(&mut self, s: &Scope<'_>, w: &mut Window, src: Source) -> Fallible<()> {
        let n = src.code.map_or(0, |k| w.runs[k as usize].count);
        let class = match n {
            0 if src.blank => 0,
            0 => 1,
            1 => 2,
            _ => 3,
        };
        self.counts[class] += 1;
        let status = ["blank", "none", "one", "many"][class];
        let selected = matches!(s.filter, "" | "all") || s.filter == status;
        if n == 0 {
            if !self.unique && selected {
                if self.wanted.contains(&self.total) {
                    self.emit(s, &src, status, 0, 0, None)?;
                }
                self.total += 1;
            }
            return Ok(());
        }
        let code = src.code.unwrap();
        let run = &mut w.runs[code as usize];
        run.uses += 1;
        let first = run.uses == 1;
        let sets = &w.groups.sets;
        let (all, new) = if s.fields.enabled() {
            self.summary
                .select(s.filter, code, first, n, src.equal, sets)
        } else {
            (Pick::All, if first { Pick::All } else { Pick::None })
        };
        if !selected && !checks::value_filter(s.filter) {
            return Ok(());
        }
        self.details += all.count(n, sets);
        let fresh = new.count(n, sets);
        if self.seen.is_some() {
            // A row can qualify for the first time in a later window, even
            // when its key appeared earlier. Mark after applying the verdict.
            w.visit(s, code, new, 0..fresh, |ordinal, row| {
                if self.seen.as_mut().unwrap().is_new(s, row)? {
                    self.distinct += 1;
                    if let Some(empty) = &mut self.empty {
                        empty.observe(row)?;
                    }
                    if self.unique {
                        if self.wanted.contains(&self.total) {
                            self.emit(s, &src, status, n, ordinal, Some(row))?;
                        }
                        self.total += 1;
                    }
                }
                Ok(true)
            })?;
            if self.unique {
                return Ok(());
            }
        } else {
            self.distinct += fresh;
            if let Some(empty) = self.empty.as_mut().filter(|e| !e.candidates.is_empty()) {
                w.visit(s, code, new, 0..fresh, |_, row| {
                    empty.observe(row)?;
                    Ok(!empty.candidates.is_empty())
                })?;
            }
        }
        let pick = if self.unique { new } else { all };
        let start = self.total;
        self.total += pick.count(n, sets);
        let lo = self.wanted.start.saturating_sub(start);
        let hi = self.wanted.end.min(self.total).saturating_sub(start);
        w.visit(s, code, pick, lo..hi, |ordinal, row| {
            self.emit(s, &src, status, n, ordinal, Some(row))?;
            Ok(true)
        })
    }

    fn window(&mut self, s: &Scope<'_>, w: &mut Window) -> Fallible<()> {
        if let Some(seen) = &mut self.seen {
            seen.first = w.sources[0].row;
            w.bytes += s.budget / 16;
        }
        w.targets(s, true)?;
        self.summary = std::mem::take(&mut self.summary).counts();
        for src in std::mem::take(&mut w.sources) {
            self.consume(s, w, src)?;
        }
        Ok(())
    }

    fn source_counts(&mut self, s: &Scope<'_>, w: &Window) -> Fallible<()> {
        if self.seen.is_none() {
            for item in &mut self.items {
                let code = w.keys.get(text(&item["key"]));
                item["sourceCount"] = code.map_or(0, |&k| w.runs[k as usize].uses).into();
            }
            return Ok(());
        }
        // Only the at most 100 displayed keys need a cross-window count.
        let mut counts: HashMap<_, usize> = self
            .items
            .iter()
            .filter(|item| item["targetRow"].is_number())
            .map(|item| (text(&item["key"]).to_owned(), 0))
            .collect();
        if !counts.is_empty() {
            let fields = checks::Fields::default();
            let mut scan = Scan::new(s.c, s.a, &fields, s.task)?;
            scan.keys(s.c, s.left, true, s.source_key, |_, key, _| {
                if let Some(n) = counts.get_mut(&key) {
                    *n += 1;
                }
                Ok(true)
            })?;
        }
        for item in &mut self.items {
            item["sourceCount"] = counts.get(text(&item["key"])).copied().unwrap_or(0).into();
        }
        Ok(())
    }
}

pub(in super::super) fn run(
    c: &Connection,
    a: &Value,
    visitor: Option<&mut dyn FnMut(Hit) -> Res<()>>,
    export_limit: usize,
    budget: usize,
) -> Fallible<(Value, usize)> {
    let task = ticket();
    let (_, revision) = revision(c, a)?;
    let (left, right) = sides(c, a)?;
    let (filter, offset, limit) = paging(a)?;
    let fields = checks::Fields::parse(a, &left, &right)?;
    let (source_key, target_key) =
        linked::alignment_keys(a, &left.headers[left.col], &right.headers[right.col])?;
    let s = Scope {
        c,
        a,
        left: &left,
        right: &right,
        fields: &fields,
        source_key: &source_key,
        target_key: &target_key,
        filter,
        task,
        budget,
    };
    let mut out = Output {
        get: c.prepare("SELECT values_json FROM rows WHERE sheet_id=?1 AND excel_row_num=?2")?,
        empty: (visitor.is_none() && yes(&a["hideEmpty"]))
            .then(|| Empty::new(c, &right))
            .transpose()?,
        wanted: if visitor.is_some() {
            0..export_limit
        } else {
            offset..offset.saturating_add(limit)
        },
        export: visitor
            .map(|emit| report::Export::new(a, &left, &right, emit))
            .transpose()?,
        unique: yes(&a["uniqueTargets"]),
        items: vec![],
        reply_bytes: 0,
        source: Hit::default(),
        counts: [0; 4],
        total: 0,
        details: 0,
        distinct: 0,
        summary: checks::Summary::default(),
        seen: None,
    };
    let mut scan = Scan::new(c, a, &fields, task)?;
    let mut w = Window::default();
    let direct = (right.max_rows <= budget / 144 || right.max_rows <= left.max_rows)
        && w.targets(&s, false)?;
    if !direct {
        w = Window::default();
    }
    scan.keys(c, &left, true, &source_key, |row, key, cells| {
        let src = w.source(row, key, cells, !direct);
        if direct {
            out.consume(&s, &mut w, src)?;
        } else {
            w.sources.push(src);
            w.bytes += 2 * size_of::<Source>();
            // Reserve most of the memory for matching target positions,
            // including exact-tuple ordinals on a heavily duplicated key.
            if w.bytes > budget / 3 {
                if out.export.is_none() || out.unique {
                    out.seen.get_or_insert_with(Seen::default);
                }
                out.window(&s, &mut w)?;
                w = Window::default();
            }
        }
        Ok(true)
    })?;
    if !w.sources.is_empty() {
        out.window(&s, &mut w)?;
    }
    let total = out.total;
    if out.export.is_some() {
        if a["expectedRows"]
            .as_u64()
            .is_some_and(|n| n != total as u64)
        {
            return Err("比对结果已变化，请重新比对后导出".into());
        }
        return Ok((Value::Null, total));
    }
    out.source_counts(&s, &w)?;
    let empty: Vec<_> = out
        .empty
        .into_iter()
        .flat_map(Empty::finish)
        .chain(right.hidden.iter().copied())
        .map(|i| &right.headers[i])
        .collect();
    let [blank, none, one, many] = out.counts;
    let mut result = json!({"total":total,"details":out.details,"distinct":out.distinct,
        "one":one,"many":many,"none":none,"blank":blank,"empty":empty,
        "revision":revision,"stale":left.stale||right.stale});
    result["items"] = out.items.into();
    if fields.enabled() {
        out.summary.write(&mut result);
    }
    Ok((result, total))
}
