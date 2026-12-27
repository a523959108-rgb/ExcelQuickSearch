//! A short-lived comparison of two published table blocks. The dictionary of
//! normalized strings exists only while preparing the plan. GPU input and output
//! never contain text, SQLite row IDs or workbook locations.
use super::*;
use alignment::{
    checks::{self, Pick},
    is_hidden, partition, Side,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub(super) const BUDGET: usize = 160 * 1024 * 1024;
const GPU_ROWS: usize = 1 << 20;
const PAGE_BLOCK: usize = 256;
const NO_GROUP: u32 = u32::MAX;
const TTL: Duration = Duration::from_secs(90);
const EXPIRED: &str = "比对计划已过期，请重新比对";
const PARTITIONED: &str = "两表数据量较大，已使用本机 CPU 加密分区比对";
const STREAM: &str = "比对数据超过加速内存预算，已使用流式 CPU 比对";
const STATUSES: [&str; 4] = ["blank", "none", "one", "many"];
static CACHE: Mutex<Option<Plan>> = Mutex::new(None);
// A desktop process intentionally owns one active plan. Keep independent
// prepare → page test sessions from evicting one another under cargo test.
#[cfg(test)]
pub(super) static TEST_SESSION: Mutex<()> = Mutex::new(());
static POOL: LazyLock<Option<rayon::ThreadPool>> = LazyLock::new(|| {
    let n = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    rayon::ThreadPoolBuilder::new().num_threads(n).build().ok()
});

// SQLite can spell an opened path differently from the native picker,
// e.g. /private/var vs /var. Match both spellings for reuse and invalidation.
fn same_library(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

pub(crate) fn invalidate_alignment(path: &Path) {
    let mut plan = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if plan.as_ref().is_some_and(|p| same_library(&p.path, path)) {
        *plan = None;
    }
}

struct Plan {
    id: String,
    path: PathBuf,
    scope: [u8; 32],
    last: Instant,
    index: Option<Index>,
    large: Option<partition::Plan>,
}

// An unclosed dialog must not retain the anonymous encrypted file indefinitely.
// All calls to this function hold CACHE. The expiry check takes the same lock
// after sleeping, so a long build, page read or export cannot expire in use.
fn arm_large_cleanup() {
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    if ACTIVE.swap(true, AtomicOrdering::AcqRel) {
        return;
    }
    let cleaner = std::thread::Builder::new()
        .name("eqs-compare-expiry".into())
        .spawn(|| {
            let mut wait = TTL;
            loop {
                std::thread::sleep(wait);
                let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(plan) = cache.as_ref().filter(|p| p.large.is_some()) {
                    wait = TTL.saturating_sub(plan.last.elapsed());
                    if !wait.is_zero() {
                        continue;
                    }
                    *cache = None;
                }
                ACTIVE.store(false, AtomicOrdering::Release);
                break;
            }
        });
    if cleaner.is_err() {
        // The usual explicit drop, invalidation and lazy TTL still apply.
        ACTIVE.store(false, AtomicOrdering::Release);
    }
}

#[derive(Default)]
struct Index {
    // Physical row numbers are unique within each validated sheet snapshot.
    left: Vec<u32>,
    right: Vec<u32>,
    // Large targets are indexed only for the filtered source keys. Preserve
    // the original target count, but never offer a partial key set to WebGPU.
    by_key: Vec<Vec<u32>>,
    target_count: usize,
    keys: Vec<u32>,
    // Key 0 means empty, 1 means a nonempty source missing from the target.
    // Other IDs map to consecutive ranges in right, in original Excel order.
    spans: Vec<[u32; 2]>,
    fields: checks::Fields,
    groups: Vec<checks::Group>,
    equal: Vec<u32>,
    threads: usize,
    reason: Option<&'static str>,
    offered: bool,
    verified: Option<Vec<[u32; 2]>>,
    view: Option<View>,
}

struct View {
    status: String,
    // Inclusive totals every PAGE_BLOCK source rows. For unique targets,
    // keep only sources introducing at least one previously unseen target.
    // There can be at most min(source rows, target rows) such sources.
    ends: Vec<u64>,
    counts: [usize; 4],
    unique: bool,
    details: u64,
    distinct: u64,
    uses: Vec<u32>,
    empty: Option<Vec<usize>>,
    summary: checks::Summary,
    picks: Vec<(u32, Pick)>,
}

pub(super) struct Scan<'a> {
    args: &'a Value,
    fields: &'a checks::Fields,
    task: u64,
    threads: usize,
    parallel: bool,
    pub(super) progress: bool,
    filters: Vec<SourceFilter>,
    q: Query,
    pref: Value,
}

struct Input {
    row: u32,
    raw: String,
    meta: Option<String>,
}

impl<'a> Scan<'a> {
    pub(super) fn new(
        c: &Connection,
        args: &'a Value,
        fields: &'a checks::Fields,
        task: u64,
    ) -> Fallible<Self> {
        Ok(Self {
            args,
            fields,
            task,
            threads: 1,
            parallel: false,
            progress: false,
            filters: SourceFilter::parse(args, None)?,
            q: Query::parse(text(&args["query"]))?,
            pref: manage::prefs(c)?,
        })
    }

    // Only the snapshot owner touches SQLite. Rayon processes bounded chunks,
    // preserving input order. Unfiltered scans never materialize whole Hits.
    pub(super) fn keys<T: Send>(
        &mut self,
        c: &Connection,
        side: &Side,
        source: bool,
        convert: impl Fn(&str) -> T + Sync,
        mut append: impl FnMut(u32, T, checks::Token) -> Fallible<bool>,
    ) -> Fallible<bool> {
        let mut scanned = 0usize;
        let mut advance = || -> Fallible<()> {
            if self.progress {
                scanned += 1;
                if scanned.is_multiple_of(8192) {
                    crate::engine::align_progress::report(
                        if source { "source" } else { "target" },
                        scanned,
                        side.max_rows,
                    )?;
                }
            }
            Ok(())
        };
        // Split snapshots contain plain text cells without Excel visibility
        // or formula metadata. Their workspace identity comes from SQLite.
        let visible = !side.split && yes(&self.args["visibleOnly"]);
        let full =
            source && (!matches!(self.q, Query::All) || (!side.split && !self.filters.is_empty()));
        let columns = if source {
            &self.fields.left
        } else {
            &self.fields.right
        };
        if side.split && !full {
            let filters = if source { self.filters.as_slice() } else { &[] };
            let Some(plan) = source_filter::Plan::new(
                c,
                side.id,
                side.max_rows,
                &side.headers,
                filters,
                &|| check(self.task),
            )?
            else {
                return Ok(true);
            };
            // SQLite json_extract parses a whole wide row even for column 1.
            // Borrow its compact byte array and avoid cloning it for Rayon.
            let projection =
                alignment::projection::Projection::new(side.col, columns, side.headers.len());
            let mut stmt = c.prepare(
                "SELECT excel_row_num,values_json FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num"
            )?;
            let mut rows = stmt.query([side.id])?;
            while let Some(row) = rows.next()? {
                check(self.task)?;
                advance()?;
                let row_num: u32 = row.get(0)?;
                let raw = row.get_ref(1)?.as_bytes()?;
                if !filters.is_empty() && !plan.accepts((row_num - 1) as usize, raw)? {
                    continue;
                }
                let (key, cells) = projection.read(raw, &convert)?;
                if !append(row_num, key, cells)? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        let values = full || !columns.is_empty();
        let template = if full {
            let mut stmt=c.prepare(&format!(
                "SELECT {FIELDS} FROM active_rows a WHERE a.sheet_id=?1 ORDER BY a.excel_row_num LIMIT 1"
            ))?;
            let mut rows = stmt.query([side.id])?;
            let Some(row) = rows.next()? else {
                return Ok(true);
            };
            let mut h = read(row, true)?;
            h.values.clear();
            h.meta = Value::Null;
            h
        } else {
            Hit::default()
        };
        let mut stmt=c.prepare("SELECT excel_row_num,CASE WHEN ?2 THEN values_json ELSE json_extract(values_json,?3) END,
            CASE WHEN ?4 THEN cell_meta_json END FROM rows WHERE sheet_id=?1 ORDER BY excel_row_num")?;
        let mut rows = stmt.query(params![
            side.id,
            values,
            format!("$[{}]", side.col),
            visible || (full && !side.split)
        ])?;
        let transform = |h: &mut Hit,
                         row: u32,
                         raw: &str,
                         meta: Option<&str>|
         -> Result<Option<(u32, T, checks::Token)>, serde_json::Error> {
            if let Some(raw) = meta {
                h.meta = serde_json::from_str(raw)?;
                if visible && is_hidden(&h.meta, side.col) {
                    return Ok(None);
                }
            }
            if !values {
                return Ok(Some((row, convert(raw), vec![])));
            }
            h.row = row;
            let mut data = serde_json::Deserializer::from_str(raw);
            Deserialize::deserialize_in_place(&mut data, &mut h.values)?;
            data.end()?;
            h.matched_columns.clear();
            h.reasons.clear();
            if !full
                || self
                    .filters
                    .iter()
                    .all(|f| f.accepts(h, &self.pref, self.args))
                    && self.q.accepts(h, &self.pref, self.args, false)
            {
                return Ok(Some((
                    row,
                    convert(&h.values[side.col]),
                    checks::token(&h.values, columns),
                )));
            }
            Ok(None)
        };
        if !self.parallel {
            // The plain mode stays single-threaded. Borrow the SQLite buffer
            // directly so wide cells are not copied into a parallel work queue.
            let mut h = template;
            while let Some(row) = rows.next()? {
                check(self.task)?;
                advance()?;
                let meta = row.get_ref(2)?.as_str_or_null()?;
                if let Some((rn, key, cells)) =
                    transform(&mut h, row.get(0)?, row.get_ref(1)?.as_str()?, meta)?
                {
                    if !append(rn, key, cells)? {
                        return Ok(false);
                    }
                }
            }
            return Ok(true);
        }
        let transform =
            |h: &mut Hit, input: Input| transform(h, input.row, &input.raw, input.meta.as_deref());
        loop {
            check(self.task)?;
            let mut chunk = Vec::with_capacity(1024);
            let mut bytes = 0;
            while chunk.len() < 1024 && bytes < 2 * 1024 * 1024 {
                let Some(row) = rows.next()? else { break };
                advance()?;
                let input = Input {
                    row: row.get(0)?,
                    raw: row.get(1)?,
                    meta: row.get(2)?,
                };
                bytes += input.raw.len() + input.meta.as_ref().map_or(0, String::len);
                chunk.push(input);
            }
            if chunk.is_empty() {
                break;
            }
            if let Some(pool) = POOL.as_ref().filter(|_| chunk.len() >= 128) {
                self.threads = pool.current_num_threads();
                let keys: Vec<_> = pool.install(|| {
                    chunk
                        .into_par_iter()
                        .map_init(|| template.clone(), transform)
                        .collect()
                });
                for result in keys {
                    if let Some((rn, k, cells)) = result? {
                        if !append(rn, k, cells)? {
                            return Ok(false);
                        }
                    }
                }
            } else {
                let mut h = template.clone();
                for input in chunk {
                    if let Some((rn, k, cells)) = transform(&mut h, input)? {
                        if !append(rn, k, cells)? {
                            return Ok(false);
                        }
                    }
                }
            }
        }
        Ok(true)
    }
}

fn build(
    c: &Connection,
    a: &Value,
    left: &Side,
    right: &Side,
    budget: usize,
) -> Fallible<Option<Index>> {
    let task = ticket();
    let fields = checks::Fields::parse(a, left, right)?;
    let mut groups = checks::Groups::default();
    let mut scan = Scan::new(c, a, &fields, task)?;
    scan.parallel = true;
    let count = |s: &Side| {
        if s.split {
            // Each published split snapshot is validated as a dense 1..=N.
            return Ok(s.max_rows);
        }
        c.query_row("SELECT count(*) FROM rows WHERE sheet_id=?1", [s.id], |r| {
            r.get::<_, usize>(0)
        })
    };
    let (n, m) = (count(left)?, count(right)?);
    if m > budget / 144 && n < m / 2 {
        let index = source_first(c, &mut scan, left, right, n, budget)?;
        return Ok(index.map(|out| Index { fields, ..out }));
    }
    // Account conservatively for both the temporary key dictionary and the
    // later pagination/range buffers. Fall back before allocating large vectors.
    let mut cost = if n > GPU_ROWS {
        // One u32 each for the source position, key, and optional comparison
        // group. The unique view and join runs are bounded by the small side.
        n.saturating_mul(if fields.enabled() { 12 } else { 8 })
            .saturating_add(n.div_ceil(PAGE_BLOCK).saturating_mul(8))
            .saturating_add(m.saturating_mul(64))
    } else {
        n.saturating_mul(if fields.enabled() { 64 } else { 40 })
            .saturating_add(m.saturating_mul(36))
    };
    if cost > budget {
        return Ok(None);
    }
    let mut out = Index {
        left: Vec::with_capacity(n),
        keys: Vec::with_capacity(n),
        spans: Vec::with_capacity(m + 2),
        equal: Vec::with_capacity(if fields.enabled() { n } else { 0 }),
        ..Default::default()
    };
    out.spans.resize(2, [0, 0]);
    let mut target = Vec::with_capacity(m);
    let mut dict = HashMap::<Box<str>, u32>::new();
    let (source_key, target_key) =
        linked::alignment_keys(a, &left.headers[left.col], &right.headers[right.col])?;
    if !scan.keys(c, right, false, target_key, |rn, key, cells| {
        if key.is_empty() {
            return Ok(true);
        }
        let code = if let Some(&k) = dict.get(key.as_str()) {
            k
        } else {
            cost += 72 + key.len();
            if cost > budget {
                return Ok(false);
            }
            let next = out.spans.len() as u32;
            dict.insert(key.into_boxed_str(), next);
            out.spans.push([0, 0]);
            next
        };
        groups.add(code, cells, out.spans[code as usize][1], &mut cost);
        if cost > budget {
            return Ok(false);
        }
        target.push((code, rn));
        out.spans[code as usize][1] += 1;
        Ok(true)
    })? {
        return Ok(None);
    }
    scan.keys(
        c,
        left,
        true,
        |raw| {
            let key = source_key(raw);
            if key.is_empty() {
                0
            } else {
                dict.get(key.as_str()).copied().unwrap_or(1)
            }
        },
        |rn, code, cells| {
            out.left.push(rn);
            out.keys.push(code);
            if fields.enabled() {
                out.equal.push(groups.find(code, cells).unwrap_or(NO_GROUP));
            }
            Ok(true)
        },
    )?;
    drop(dict);
    check(task)?;
    // Stable counting sort: fill each target run backwards, ending with its
    // exact start address. No reliance on SQLite row IDs being consecutive.
    let mut end = 0;
    for [start, count] in &mut out.spans {
        end += *count;
        *start = end;
    }
    out.right = vec![0; target.len()];
    for (code, id) in target.into_iter().rev() {
        let start = &mut out.spans[code as usize][0];
        *start -= 1;
        out.right[*start as usize] = id;
    }
    out.threads = scan.threads;
    out.target_count = out.right.len();
    out.fields = fields;
    out.groups = groups.sets;
    Ok(Some(out))
}

// A small source and a very large target can still reuse a CPU plan across
// pages and status changes. Keep only the matching physical row numbers and
// relevant comparison ordinals. The text dictionaries die with this build.
fn source_first(
    c: &Connection,
    scan: &mut Scan<'_>,
    left: &Side,
    right: &Side,
    n: usize,
    budget: usize,
) -> Fallible<Option<Index>> {
    let checked = scan.fields.enabled();
    let mut cost = n.saturating_mul(if checked { 64 } else { 40 });
    if cost > budget {
        return Ok(None);
    }
    let (source_key, target_key) = linked::alignment_keys(
        scan.args,
        &left.headers[left.col],
        &right.headers[right.col],
    )?;
    let mut out = Index {
        left: Vec::with_capacity(n),
        keys: Vec::with_capacity(n),
        equal: Vec::with_capacity(if checked { n } else { 0 }),
        by_key: vec![vec![], vec![]],
        ..Index::default()
    };
    let mut dict = HashMap::<Box<str>, u32>::new();
    let mut groups = checks::Groups::default();
    if !scan.keys(c, left, true, source_key, |row, key, cells| {
        let code = if key.is_empty() {
            0
        } else if let Some(&code) = dict.get(key.as_str()) {
            code
        } else {
            cost += 144 + key.len();
            let code = out.by_key.len() as u32;
            dict.insert(key.into_boxed_str(), code);
            out.by_key.push(vec![]);
            code
        };
        out.left.push(row);
        out.keys.push(code);
        if checked {
            out.equal.push(if code == 0 {
                NO_GROUP
            } else {
                groups.register(code, cells, &mut cost).unwrap_or(NO_GROUP)
            });
        }
        Ok(cost <= budget)
    })? {
        return Ok(None);
    }
    if !scan.keys(
        c,
        right,
        false,
        |raw| {
            let key = target_key(raw);
            if key.is_empty() {
                0
            } else {
                dict.get(key.as_str()).copied().unwrap_or(1)
            }
        },
        |row, code, cells| {
            if code != 0 {
                out.target_count += 1;
            }
            if code >= 2 {
                let rows = &mut out.by_key[code as usize];
                if checked {
                    if let Some(group) = groups.find(code, cells) {
                        groups.record(group, rows.len() as u32, true, &mut cost);
                    }
                }
                alignment::push_position(rows, row, &mut cost);
            }
            Ok(cost <= budget)
        },
    )? {
        return Ok(None);
    }
    out.spans = out
        .by_key
        .iter()
        .map(|rows| [0, rows.len() as u32])
        .collect();
    for code in &mut out.keys {
        if *code >= 2 && out.by_key[*code as usize].is_empty() {
            *code = 1;
        }
    }
    out.groups = groups.sets;
    out.threads = scan.threads;
    Ok(Some(out))
}

fn encoded(words: impl Iterator<Item = u32>, count: usize) -> String {
    let mut bytes = Vec::with_capacity(count * 4);
    bytes.extend(words.flat_map(u32::to_le_bytes));
    STANDARD.encode(bytes)
}

impl Index {
    fn offer(&mut self, requested: bool, encrypted: bool, reply: &mut Value) {
        reply["sourceCount"] = self.left.len().into();
        reply["targetCount"] = self.target_count.into();
        reply["threads"] = self.threads.into();
        if !requested {
            return;
        }
        self.reason = if encrypted {
            Some("加密资料库仅在本机 CPU 上比对")
        } else if self.left.is_empty() || self.target_count == 0 {
            Some("缺少可比对的行，已使用 CPU")
        } else if self.left.len().max(self.target_count) > GPU_ROWS {
            Some("行数超过 GPU 传输上限，已使用 CPU")
        } else if !self.by_key.is_empty() {
            Some("已在 CPU 上按主表键筛选目标行")
        } else {
            self.offered = true;
            reply["sourceKeys"] = encoded(self.keys.iter().copied(), self.keys.len()).into();
            let sorted = self
                .spans
                .iter()
                .enumerate()
                .flat_map(|(id, s)| std::iter::repeat_n(id as u32, s[1] as usize));
            reply["targetKeys"] = encoded(sorted, self.right.len()).into();
            None
        };
        if let Some(reason) = self.reason {
            reply["reason"] = reason.into()
        }
    }

    // Treat GPU output as untrusted. Reject even a single wrong duplicate
    // count, blank range, offset or truncated payload. Never index with it
    // until every range matches the independently constructed target spans.
    fn verify(&self, raw: &str) -> Option<Vec<[u32; 2]>> {
        let size = self.keys.len() * 8;
        if raw.len() != size.div_ceil(3) * 4 {
            return None;
        }
        let bytes = STANDARD.decode(raw).ok()?;
        if bytes.len() != size {
            return None;
        }
        bytes
            .as_chunks::<8>()
            .0
            .iter()
            .zip(&self.keys)
            .map(|(pair, &k)| {
                let range = [
                    u32::from_le_bytes(pair[..4].try_into().ok()?),
                    u32::from_le_bytes(pair[4..].try_into().ok()?),
                ];
                (range == self.spans[k as usize]).then_some(range)
            })
            .collect()
    }

    fn apply(&mut self, a: &Value) {
        if !self.offered || (a.get("ranges").is_none() && self.view.is_some()) {
            return;
        }
        self.verified = a["ranges"].as_str().and_then(|v| self.verify(v));
        self.reason = if self.verified.is_some() {
            None
        } else if a.get("ranges").is_some() {
            Some("GPU 返回的匹配范围未通过校验，已使用 CPU")
        } else {
            Some("未收到 GPU 结果，已使用 CPU")
        };
    }

    fn range(&self, i: usize) -> [u32; 2] {
        self.verified
            .as_ref()
            .map_or_else(|| self.spans[self.keys[i] as usize], |r| r[i])
    }

    fn targets(&self, i: usize) -> &[u32] {
        if self.by_key.is_empty() {
            let [start, n] = self.range(i);
            &self.right[start as usize..(start + n) as usize]
        } else {
            &self.by_key[self.keys[i] as usize]
        }
    }

    fn class(&self, i: usize) -> usize {
        match self.range(i)[1] {
            0 if self.keys[i] == 0 => 0,
            0 => 1,
            1 => 2,
            _ => 3,
        }
    }

    fn view(
        &self,
        status: &str,
        task: u64,
        unique: bool,
        mut empty: Option<alignment::Empty<'_>>,
    ) -> Fallible<View> {
        let count = if unique {
            self.left.len().min(self.target_count)
        } else {
            self.left.len().div_ceil(PAGE_BLOCK)
        };
        let mut ends = Vec::with_capacity(count);
        let mut counts = [0; 4];
        let mut total = 0u64;
        let (mut details, mut distinct) = (0u64, 0u64);
        let mut uses = vec![0u32; self.spans.len()];
        let mut summary = checks::Summary::default();
        let by_value = checks::value_filter(status);
        let mut picks = Vec::with_capacity(if unique { count } else { 0 });
        for i in 0..self.left.len() {
            if i % 4096 == 0 {
                check(task)?;
            }
            let class = self.class(i);
            counts[class] += 1;
            let [_, n] = self.range(i);
            let key = self.keys[i];
            let (all, new) = if key >= 2 {
                uses[key as usize] += 1;
                let first = uses[key as usize] == 1;
                if self.fields.enabled() {
                    summary.select(
                        status,
                        key,
                        first,
                        n as usize,
                        self.equal_group(i),
                        &self.groups,
                    )
                } else {
                    (Pick::All, if first { Pick::All } else { Pick::None })
                }
            } else {
                (if by_value { Pick::None } else { Pick::All }, Pick::None)
            };
            let selected = if unique { new } else { all };
            if by_value || status == "all" || status == STATUSES[class] {
                let size = n as usize;
                details += all.count(size, &self.groups) as u64;
                distinct += new.count(size, &self.groups) as u64;
                let add = selected.count(size.max(1), &self.groups) as u64;
                total += add;
                if unique && add != 0 {
                    picks.push((i as u32, selected));
                    ends.push(total);
                }
                if let Some(empty) = &mut empty {
                    empty.include(self.targets(i), new, &self.groups, task)?;
                }
            }
            if !unique && ((i + 1) % PAGE_BLOCK == 0 || i + 1 == self.left.len()) {
                ends.push(total);
            }
        }
        Ok(View {
            status: status.into(),
            ends,
            counts,
            unique,
            details,
            distinct,
            uses,
            empty: empty.map(alignment::Empty::finish),
            summary: summary.counts(),
            picks,
        })
    }

    fn equal_group(&self, i: usize) -> Option<u32> {
        self.equal.get(i).copied().filter(|&g| g != NO_GROUP)
    }

    fn locate(&self, view: &View, pos: u64) -> (usize, usize) {
        let block = view.ends.partition_point(|&end| end <= pos);
        let previous = if block == 0 { 0 } else { view.ends[block - 1] };
        let mut local = (pos - previous) as usize;
        if view.unique {
            let (i, pick) = view.picks[block];
            return (i as usize, pick.ordinal(local, &self.groups));
        }
        let status = view.status.as_str();
        let by_value = checks::value_filter(status);
        let start = block * PAGE_BLOCK;
        for i in start..self.left.len().min(start + PAGE_BLOCK) {
            let n = self.range(i)[1] as usize;
            let pick = if by_value && n != 0 {
                Pick::detail(status, self.equal_group(i), &self.groups)
            } else if status == "all" || status == STATUSES[self.class(i)] {
                Pick::All
            } else {
                continue;
            };
            let count = pick.count(n.max(1), &self.groups);
            if local < count {
                return (i, pick.ordinal(local, &self.groups));
            }
            local -= count;
        }
        unreachable!("position within validated block totals");
    }

    fn page(
        &mut self,
        c: &Connection,
        a: &Value,
        left: &Side,
        right: &Side,
        rev: i64,
    ) -> Fallible<Value> {
        let task = ticket();
        let (filter, offset, limit) = alignment::paging(a)?;
        let status = if filter.is_empty() { "all" } else { filter };
        self.apply(a);
        let unique = yes(&a["uniqueTargets"]);
        let hide_empty = yes(&a["hideEmpty"]);
        let view = match self.view.take() {
            Some(v)
                if v.status == status
                    && v.unique == unique
                    && (!hide_empty || v.empty.is_some()) =>
            {
                v
            }
            _ => self.view(
                status,
                task,
                unique,
                hide_empty
                    .then(|| alignment::Empty::new(c, right))
                    .transpose()?,
            )?,
        };
        let mut empty = vec![];
        if hide_empty {
            empty.extend(view.empty.iter().flatten().map(|&i| &right.headers[i]));
        }
        empty.extend(right.hidden.iter().map(|&i| &right.headers[i]));
        let [blank, none, one, many] = view.counts;
        let total = view.ends.last().copied().unwrap_or_default();
        let mut get =
            c.prepare("SELECT values_json FROM rows WHERE sheet_id=?1 AND excel_row_num=?2")?;
        let mut fetch = |side: &Side, rn: u32| -> Fallible<(u32, String)> {
            Ok((rn, get.query_row(params![side.id, rn], |r| r.get(0))?))
        };
        let (source_key, _) =
            linked::alignment_keys(a, &left.headers[left.col], &right.headers[right.col])?;
        let mut items = Vec::with_capacity(limit);
        let mut bytes = 0usize;
        for pos in offset as u64..total.min(offset.saturating_add(limit) as u64) {
            check(task)?;
            let (i, seq) = self.locate(&view, pos);
            let [_, n] = self.range(i);
            let (source_row, src) = fetch(left, self.left[i])?;
            let mut src: Vec<String> = serde_json::from_str(&src)?;
            left.mask(&mut src);
            bytes += src.iter().map(String::len).sum::<usize>();
            let (target_row, mut dst) = if n != 0 {
                let (row, raw) = fetch(right, self.targets(i)[seq])?;
                bytes += raw.len();
                (Some(row), serde_json::from_str::<Vec<String>>(&raw)?)
            } else {
                (None, vec![])
            };
            right.mask(&mut dst);
            if bytes > 12 * 1024 * 1024 {
                return Err("本页长文本过多，请减少每页行数".into());
            }
            let mut item = json!({"left":src,"right":dst,"sourceRow":source_row,"targetRow":target_row,
                "sourceCount":view.uses[self.keys[i] as usize],"key":source_key(&src[left.col]),"status":STATUSES[self.class(i)],"count":n,"ordinal":seq+1});
            self.fields.annotate(&mut item, &src, &dst);
            items.push(item);
        }
        let (details, distinct) = (view.details, view.distinct);
        let backend = if self.verified.is_some() {
            "gpu"
        } else {
            "cpu"
        };
        let mut result = json!({"total":total,"details":details,"distinct":distinct,"one":one,"many":many,"none":none,"blank":blank,
            "revision":rev,"stale":left.stale||right.stale,"empty":empty,"backend":backend,"threads":self.threads});
        if self.fields.enabled() {
            view.summary.write(&mut result);
        }
        self.view = Some(view);
        result["items"] = items.into();
        if let Some(reason) = self.reason {
            result["reason"] = reason.into()
        }
        Ok(result)
    }
}

fn signature(a: &Value, db_id: &str, rev: i64) -> Fallible<[u8; 32]> {
    // Paging, view status, and the hide-empty option are independent of keys.
    Ok(Sha256::digest(serde_json::to_vec(&json!([
        db_id,
        rev,
        a["source"],
        a["target"],
        a["checks"],
        a["keyMode"],
        a["sourceFilters"],
        a["query"],
        a["visibleOnly"],
        a["onlineOnly"],
        a["searchFormulas"]
    ]))?)
    .into())
}

fn reusable(plan: &Plan, path: &Path, scope: &[u8; 32]) -> bool {
    plan.large.is_some()
        && same_library(&plan.path, path)
        && &plan.scope == scope
        && plan.last.elapsed() <= TTL
}

// The ordinary comparison, preview and export use the same revision-bound
// plan as accelerated pages. Never serve a cached descriptor across libraries.
pub(super) fn standalone(
    c: &Connection,
    a: &Value,
    visitor: Option<&mut dyn FnMut(Hit) -> Res<()>>,
    limit: usize,
) -> Fallible<(Value, usize)> {
    let task = ticket();
    let (db_id, rev) = revision(c, a)?;
    let (left, right) = alignment::sides(c, a)?;
    if partition::suitable(&left, &right) {
        alignment::paging(a)?;
        let interactive = visitor.is_none() && !text(&a["comparisonId"]).is_empty();
        let scope = signature(a, &db_id, rev)?;
        let path = c.path().filter(|s| !s.is_empty()).map(Path::new);
        let mut cache = CACHE.lock().map_err(|_| "无法读取比对计划")?;
        if let Some(plan) = cache
            .as_mut()
            .filter(|p| path.is_some_and(|db| reusable(p, db, &scope)))
        {
            let mut out = plan
                .large
                .as_mut()
                .unwrap()
                .serve(c, a, visitor, limit, task)?;
            check(task)?;
            if interactive {
                out.0["planId"] = plan.id.clone().into();
            }
            plan.last = Instant::now();
            return Ok(out);
        }
        *cache = None;
        if let Some(mut large) = partition::Plan::build(c, a, &left, &right, task)? {
            let mut result = large.serve(c, a, visitor, limit, task)?;
            check(task)?;
            if let Some(path) = path {
                let id: String =
                    c.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
                if interactive {
                    result.0["planId"] = id.clone().into();
                }
                arm_large_cleanup();
                *cache = Some(Plan {
                    id,
                    path: path.to_owned(),
                    scope,
                    last: Instant::now(),
                    index: None,
                    large: Some(large),
                });
            }
            return Ok(result);
        }
        check(task)?;
    }
    alignment::stream::run(c, a, visitor, limit, BUDGET)
}

pub(crate) fn dispatch(db: &Path, c: &Connection, op: &str, a: &Value) -> Fallible<Value> {
    let mut cache = CACHE.lock().map_err(|_| "无法读取比对计划")?;
    let same = !text(&a["planId"]).is_empty()
        && cache
            .as_ref()
            .is_some_and(|p| p.id == text(&a["planId"]) && same_library(&p.path, db));
    if op == "align_drop" {
        if same {
            *cache = None;
        }
        return Ok(Value::Null);
    }
    let (db_id, rev) = revision(c, a)?;
    if a["dbId"] != db_id || a["revision"] != rev {
        return Err("缺少资料库或索引版本".into());
    }
    let scope = signature(a, &db_id, rev)?;
    let (left, right) = alignment::sides(c, a)?;
    if op == "align_prepare" {
        let task = ticket();
        let old = cache.take().filter(|p| reusable(p, db, &scope));
        let (mut index, large) = if let Some(old) = old {
            (None, old.large)
        } else if partition::suitable(&left, &right) {
            (None, partition::Plan::build(c, a, &left, &right, task)?)
        } else {
            (build(c, a, &left, &right, BUDGET)?, None)
        };
        let id: String = c.query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))?;
        let mut reply =
            json!({"planId":id,"revision":rev,"sourceCount":0,"targetCount":0,"threads":1});
        if let Some(index) = &mut index {
            index.offer(yes(&a["gpu"]), crate::database::encrypted(db), &mut reply);
        } else if let Some(plan) = &large {
            reply["sourceCount"] = plan.sources.into();
            reply["targetCount"] = plan.targets.into();
            reply["reason"] = PARTITIONED.into();
        } else {
            reply["reason"] = STREAM.into();
        }
        check(task)?;
        if large.is_some() {
            arm_large_cleanup();
        }
        *cache = Some(Plan {
            id,
            path: db.to_owned(),
            scope,
            last: Instant::now(),
            index,
            large,
        });
        return Ok(reply);
    }
    if !same {
        return Err(EXPIRED.into());
    }
    let plan = cache.as_mut().ok_or(EXPIRED)?;
    if plan.last.elapsed() > TTL || plan.scope != scope {
        *cache = None;
        return Err(EXPIRED.into());
    }
    let page = if let Some(index) = &mut plan.index {
        index.page(c, a, &left, &right, rev)?
    } else {
        let (mut page, reason) = if let Some(large) = &mut plan.large {
            (large.serve(c, a, None, 0, ticket())?.0, PARTITIONED)
        } else {
            (alignment::stream::run(c, a, None, 0, BUDGET)?.0, STREAM)
        };
        page["backend"] = "cpu".into();
        page["threads"] = 1.into();
        page["reason"] = reason.into();
        page
    };
    plan.last = Instant::now();
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_equivalent(db: &Path, args: &Value, backend: &str) -> Fallible<Value> {
        let mut page = command(db, "align_page", args.clone())?;
        assert_eq!(page["backend"], backend);
        assert!((1..=4).contains(&page["threads"].as_u64().unwrap()));
        let obj = page.as_object_mut().unwrap();
        for k in ["backend", "threads", "reason"] {
            obj.remove(k);
        }
        assert_eq!(page, command(db, "align", args.clone())?);
        Ok(page)
    }

    #[test]
    fn verified_ranges_preserve_order_filters_and_scope() -> Fallible<()> {
        let _session = TEST_SESSION.lock().unwrap();
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("来源");
        fs::create_dir(&root)?;
        let db = dir.path().join("app.db");
        fs::write(root.join("A.csv"), "CRM 机会点编码,分区,项目\nＯＰ-１,北区,甲\nOP-2,北区,乙\nOP-1,南区,丙\n,北区,丁\nOP-3,北区,戊\n")?;
        fs::write(root.join("B.csv"), "机会点编/名称,明细,零,空\nop-1 / 甲,1,,\nOP-3,4,0,\nOP-1/乙,2,,\n,3,,\nOP-4,5,1,备注\n")?;
        init(&db)?;
        sync(&db, Some(&root), |_, _, _| {})?;
        let cat = command(&db, "catalog", json!({}))?;
        let info = command(&db, "get", json!({}))?;
        let side = |file: &str| {
            list(&cat)
                .iter()
                .find(|s| text(&s["file"]) == file)
                .unwrap()
                .clone()
        };
        let mut a = json!({"dbId":info["dbId"],"revision":info["revision"],
            "source":side("A.csv"),"target":side("B.csv"),"hideEmpty":true,"gpu":true,
            "sourceFilters":[{"column":"分区","values":["北区"]}],"limit":1});
        a["source"]["column"] = "CRM 机会点编码".into();
        let names = command(
            &db,
            "linked_targets",
            json!({
                "column": a["source"]["column"], "names":a["target"]["headers"]
            }),
        )?;
        assert_eq!(names, json!(["机会点编/名称"]));
        a["target"]["column"] = names[0].clone();
        let prepare = |db: &Path, a: &mut Value| -> Fallible<Value> {
            let p = command(db, "align_prepare", a.clone())?;
            a["planId"] = p["planId"].clone();
            Ok(p)
        };
        let p = prepare(&db, &mut a)?;
        assert_eq!(p["sourceCount"], 4);
        assert_eq!(p["targetCount"], 4);
        assert_eq!(p["sourceKeys"], encoded([2, 1, 0, 3].into_iter(), 4));
        assert_eq!(p["targetKeys"], encoded([2, 2, 3, 4].into_iter(), 4));
        a["ranges"] = encoded([0, 2, 0, 0, 0, 0, 2, 1].into_iter(), 8).into();
        assert_eq!(assert_equivalent(&db, &a, "gpu")?["empty"], json!(["空"]));
        a.as_object_mut().unwrap().remove("ranges");
        for status in ["all", "one", "many", "none", "blank"] {
            a["status"] = status.into();
            for offset in [0, 1, 2, 4, 10] {
                a["offset"] = offset.into();
                assert_equivalent(&db, &a, "gpu")?;
            }
        }
        a["status"] = "all".into();
        a["uniqueTargets"] = true.into();
        a["offset"] = 0.into();
        let unique = assert_equivalent(&db, &a, "gpu")?;
        assert_eq!(unique["total"], 3);
        assert_eq!(unique["items"][0]["key"], "op-1");
        a["uniqueTargets"] = false.into();
        a["offset"] = 1.into();
        for bad in [
            json!(123),
            json!("bad"),
            encoded([u32::MAX, 2, 0, 0, 0, 0, 2, 1].into_iter(), 8).into(),
            encoded([0, 1, 0, 0, 0, 0, 2, 1].into_iter(), 8).into(),
            encoded([0, 2, 0, 0, 0, 0, 2, 1, 0].into_iter(), 9).into(),
        ] {
            a["ranges"] = bad;
            assert_eq!(
                assert_equivalent(&db, &a, "cpu")?["items"][0]["targetRow"],
                4
            );
        }
        a.as_object_mut().unwrap().remove("ranges");
        prepare(&db, &mut a)?;
        assert_equivalent(&db, &a, "cpu")?;
        a["sourceFilters"] = Value::Null;
        assert_eq!(command(&db, "align_page", a.clone()).unwrap_err(), EXPIRED);
        a["gpu"] = false.into();
        a["query"] = "丙".into();
        assert!(prepare(&db, &mut a)?["sourceKeys"].is_null());
        assert_eq!(assert_equivalent(&db, &a, "cpu")?["total"], 2);
        command(&db, "align_drop", json!({"planId":p["planId"]}))?;
        assert_equivalent(&db, &a, "cpu")?;
        command(&db, "align_drop", json!({"planId":a["planId"]}))?;
        assert_eq!(command(&db, "align_page", a.clone()).unwrap_err(), EXPIRED);
        prepare(&db, &mut a)?;
        CACHE.lock().unwrap().as_mut().unwrap().last -= TTL;
        assert_eq!(command(&db, "align_page", a.clone()).unwrap_err(), EXPIRED);

        let encrypted = dir.path().join("加密.db");
        crate::database::duplicate(&db, &encrypted, Some("private"))?;
        crate::database::unlock(&encrypted, "private".into());
        a["gpu"] = true.into();
        let p = prepare(&encrypted, &mut a)?;
        assert!(p["sourceKeys"].is_null() && p["targetKeys"].is_null());
        assert!(text(&p["reason"]).contains("加密"));
        assert_equivalent(&encrypted, &a, "cpu")?;
        crate::database::lock(&encrypted);
        crate::database::unlock(&encrypted, "private".into());
        assert_eq!(
            command(&encrypted, "align_page", a.clone()).unwrap_err(),
            EXPIRED
        );
        crate::database::lock(&encrypted);

        prepare(&db, &mut a)?;
        fs::write(root.join("C.csv"), "甲,乙\n1,2\n")?;
        sync(&db, Some(&root), |_, _, _| {})?;
        assert!(command(&db, "align_page", a.clone()).is_err());
        a["revision"] = command(&db, "get", json!({}))?["revision"].clone();
        assert_eq!(command(&db, "align_page", a.clone()).unwrap_err(), EXPIRED);
        prepare(&db, &mut a)?;
        a["checks"] = json!([{"source":"项目","target":"明细"}]);
        assert_eq!(command(&db, "align_page", a).unwrap_err(), EXPIRED);
        Ok(())
    }

    #[test]
    fn checked_pages_match_streaming_across_filters_and_verified_gpu_ranges() -> Fallible<()> {
        let (_tmp, db, mut a) = alignment::field_tests::fixture()?;
        let c = open(&db)?;
        let (left, right) = alignment::sides(&c, &a)?;
        let (_, rev) = revision(&c, &a)?;
        let mut plan = build(&c, &a, &left, &right, BUDGET)?.unwrap();
        let mut reply = json!({});
        plan.offer(true, false, &mut reply);
        // No field values or names should be added to the device request.
        assert_eq!(reply.as_object().unwrap().len(), 5);
        let ranges = encoded(
            plan.keys.iter().flat_map(|&k| plan.spans[k as usize]),
            2 * plan.keys.len(),
        );
        a["ranges"] = ranges.into();
        a["limit"] = 2.into();
        for status in [
            "all",
            "one",
            "many",
            "none",
            "blank",
            "different",
            "same",
            "bothBlank",
        ] {
            a["status"] = status.into();
            for unique in [false, true] {
                a["uniqueTargets"] = unique.into();
                for (offset, hide) in [
                    (0, false),
                    (1, true),
                    (3, false),
                    (5, true),
                    (9, true),
                    (13, false),
                ] {
                    a["offset"] = offset.into();
                    a["hideEmpty"] = hide.into();
                    let mut fast = plan.page(&c, &a, &left, &right, rev)?;
                    assert_eq!(fast["backend"], "gpu");
                    a.as_object_mut().unwrap().remove("ranges");
                    for field in ["threads", "backend"] {
                        fast.as_object_mut().unwrap().remove(field);
                    }
                    assert_eq!(fast, alignment::align(&c, &a)?);
                }
            }
        }
        a["status"] = "different".into();
        a["offset"] = 0.into();
        a["ranges"] = "bad".into();
        let fallback = plan.page(&c, &a, &left, &right, rev)?;
        assert_eq!(fallback["backend"], "cpu");
        assert_eq!(fallback["total"], 5);
        assert_eq!(fallback["items"], alignment::align(&c, &a)?["items"]);
        Ok(())
    }

    #[test]
    #[ignore = "生成两张十万行表，检查百亿条组合的尾页和 64 位计数"]
    fn checked_hundred_thousand_by_hundred_thousand() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("test.db");
        let rows = "0001,001,甲\n0001,1,甲\n0001,,\n0001,0,乙\n".repeat(25_000);
        fs::write(
            tmp.path().join("A.csv"),
            format!("CRM机会点编码,金额,负责人\n{rows}"),
        )?;
        fs::write(
            tmp.path().join("B.csv"),
            format!("机会点编码,合同金额,销售\n{rows}"),
        )?;
        init(&db)?;
        sync(&db, Some(tmp.path()), |_, _, _| {})?;
        let cat = command(&db, "catalog", json!({}))?;
        let side = |name: &str| list(&cat).iter().find(|s| s["file"] == name).unwrap();
        let mut a = json!({"source":side("A.csv"), "target":side("B.csv"),
            "checks":[{"source":"金额","target":"合同金额"},{"source":"负责人","target":"销售"}],
            "status":"different","offset":7_499_999_999u64,"limit":2});
        a["source"]["column"] = "CRM机会点编码".into();
        a["target"]["column"] = "机会点编码".into();
        let c = open(&db)?;
        let (l, r) = alignment::sides(&c, &a)?;
        let (db_id, rev) = revision(&c, &a)?;
        a["dbId"] = db_id.into();
        a["revision"] = rev.into();
        let begin = Instant::now();
        let mut plan = build(&c, &a, &l, &r, BUDGET)?.unwrap();
        assert_eq!(plan.groups.len(), 4);
        let mut page = plan.page(&c, &a, &l, &r, rev)?;
        let indexed = begin.elapsed();
        let next = Instant::now();
        assert_eq!(page["different"], 7_500_000_000u64);
        assert_eq!(page["same"], 1_875_000_000u64);
        assert_eq!(page["bothBlank"], 625_000_000u64);
        assert_eq!(page["distinct"], 100_000);
        assert_eq!(page["items"][0]["sourceRow"], 100_001);
        assert_eq!(page["items"][0]["targetRow"], 100_000);
        assert_eq!(page["items"][0]["ordinal"], 99_999);
        assert_eq!(page, plan.page(&c, &a, &l, &r, rev)?);
        let cached = next.elapsed();
        page.as_object_mut().unwrap().remove("backend");
        page.as_object_mut().unwrap().remove("threads");
        let start = Instant::now();
        assert_eq!(page, alignment::align(&c, &a)?);
        eprintln!(
            "100k × 100k · indexed {indexed:?}, cached {cached:?}, streaming {:?}",
            start.elapsed()
        );
        let begin = Instant::now();
        let mut export = a.clone();
        export["expectedRows"] = 7_500_000_000u64.into();
        let preview =
            crate::output::command(&db, "export_preview", json!({"args":{"alignment":export}}))?;
        assert_eq!(preview["total"], 7_500_000_000u64);
        assert_eq!(preview["groups"][0]["count"], 7_500_000_000u64);
        assert_eq!(list(&preview["first"]).len(), 6);
        assert_eq!(list(&preview["groups"][0]["sample"]).len(), 6);
        eprintln!("7.5B pairs · 6-row preview {:?}", begin.elapsed());
        a["uniqueTargets"] = true.into();
        a["offset"] = 99_999.into();
        let unique = plan.page(&c, &a, &l, &r, rev)?;
        assert_eq!(unique["total"], 100_000);
        assert_eq!(unique["items"][0]["sourceRow"], 3);
        assert_eq!(unique["items"][0]["targetRow"], 99_998);
        Ok(())
    }

    #[test]
    fn duplicate_key_totals_use_original_target_rows_across_pages() -> Fallible<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("test.db");
        fs::write(
            dir.path().join("A.csv"),
            "机会点编码,客户\nOP-1,甲\nOP-1,乙\nOP-2,丙\nOP-2,丁\nOP-3,戊\nOP-4,己\n,庚\n",
        )?;
        fs::write(dir.path().join("B.csv"),"机会点编/名称,金额\nOP-1 / 甲,100\nOP-2 - 乙 / 试点,200\nOP-2 - 北区，乙,300\nOP-3,400\n")?;
        init(&db)?;
        sync(&db, Some(dir.path()), |_, _, _| {})?;
        let cat = command(&db, "catalog", json!({}))?;
        let info = command(&db, "get", json!({}))?;
        let side = |file: &str| {
            list(&cat)
                .iter()
                .find(|s| text(&s["file"]) == file)
                .unwrap()
                .clone()
        };
        let mut a = json!({"dbId":info["dbId"],"revision":info["revision"],"source":side("A.csv"),"target":side("B.csv"),"limit":2});
        a["source"]["column"] = "机会点编码".into();
        a["target"]["column"] = "机会点编/名称".into();
        // A local plan avoids racing other tests using the desktop plan slot.
        let c = open(&db)?;
        let (left, right) = alignment::sides(&c, &a)?;
        let mut index = build(&c, &a, &left, &right, BUDGET)?.unwrap();
        for (unique, total, amount) in [(false, 9, 1600), (true, 4, 1000)] {
            a["uniqueTargets"] = unique.into();
            let mut sum = 0;
            for offset in (0..total).step_by(2) {
                a["offset"] = offset.into();
                let page = command(&db, "align", a.clone())?;
                let fast = index.page(&c, &a, &left, &right, number(&info["revision"])?)?;
                for k in ["items", "details", "distinct", "total"] {
                    assert_eq!(page[k], fast[k]);
                }
                assert_eq!(page["total"], total);
                assert_eq!(page["details"], 7);
                assert_eq!(page["distinct"], 4);
                if offset == 0 {
                    assert_eq!(page["items"][0]["sourceCount"], 2);
                }
                for item in list(&page["items"]) {
                    sum += text(&item["right"][1]).parse::<i32>().unwrap_or_default();
                }
            }
            assert_eq!(sum, amount);
        }
        Ok(())
    }

    #[test]
    fn small_side_plans_keep_only_needed_rows_and_page_over_empty_blocks() -> Fallible<()> {
        let tmp = tempfile::tempdir()?;
        let db = tmp.path().join("test.db");
        fs::write(
            tmp.path().join("A.csv"),
            "编号,金额,备注\nA,001,\nA,2,\nC,,\nD,10,\n,0,\n",
        )?;
        let mut rows = "编号,金额,备注\n".to_owned();
        for i in 0..1025 {
            match i {
                254 | 255 => rows.push_str("Ａ,001,\n"),
                256 => rows.push_str("A,2,有值\n"),
                1000 => rows.push_str("C,,\n"),
                1024 => rows.push_str(",0,\n"),
                _ => rows.push_str(&format!("other-{i},{i},无关\n")),
            }
        }
        fs::write(tmp.path().join("B.csv"), rows)?;
        init(&db)?;
        sync(&db, Some(tmp.path()), |_, _, _| {})?;
        let cat = command(&db, "catalog", json!({}))?;
        let c = open(&db)?;
        let side = |name: &str| list(&cat).iter().find(|s| s["file"] == name).unwrap();
        for reverse in [false, true] {
            let (small, large) = (side("A.csv"), side("B.csv"));
            let (source, target) = if reverse {
                (large, small)
            } else {
                (small, large)
            };
            let mut a = json!({"source":source,"target":target,"limit":4,"hideEmpty":true,
                "checks":[{"source":"金额","target":"金额"}]});
            a["source"]["column"] = "编号".into();
            a["target"]["column"] = "编号".into();
            let (left, right) = alignment::sides(&c, &a)?;
            let (_, rev) = revision(&c, &a)?;
            let budget = if reverse { BUDGET } else { 8192 };
            let mut plan = build(&c, &a, &left, &right, budget)?.unwrap();
            if !reverse {
                assert_eq!(plan.by_key.iter().map(Vec::len).sum::<usize>(), 4);
                assert_eq!(plan.groups.len(), 4);
                let mut reply = json!({});
                plan.offer(true, false, &mut reply);
                assert_eq!(reply["targetCount"], 1024);
                assert!(reply["sourceKeys"].is_null() && reply["targetKeys"].is_null());
                assert!(build(&c, &a, &left, &right, 128)?.is_none());
            }
            for status in [
                "all",
                "many",
                "one",
                "none",
                "blank",
                "same",
                "different",
                "bothBlank",
            ] {
                a["status"] = status.into();
                for unique in [true, false] {
                    a["uniqueTargets"] = unique.into();
                    for offset in [0, 2, 255, 257, 1022] {
                        a["offset"] = offset.into();
                        let mut page = plan.page(&c, &a, &left, &right, rev)?;
                        for key in ["threads", "backend", "reason"] {
                            page.as_object_mut().unwrap().remove(key);
                        }
                        assert_eq!(
                            page,
                            alignment::align(&c, &a)?,
                            "{status} {unique} {offset}"
                        );
                        let view = plan.view.as_ref().unwrap();
                        if unique {
                            assert!(view.ends.len() <= 4);
                        } else {
                            assert_eq!(view.ends.len(), if reverse { 5 } else { 1 });
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn parallel_runs_skip_hidden_rows_and_do_not_expand_the_join() -> Fallible<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("app.db");
        let mut book = rust_xlsxwriter::Workbook::new();
        for name in ["主表", "目标表"] {
            let ws = book.add_worksheet();
            ws.set_name(name)?
                .write(0, 0, "编码")?
                .write(0, 1, "编号")?
                .write(0, 2, "内部说明")?
                .set_column_hidden(2)?;
            for i in 1..=1025 {
                ws.write(i, 0, "０００１")?
                    .write(i, 1, i)?
                    .write(i, 2, "不应返回")?;
            }
            ws.set_row_hidden(2)?;
        }
        book.save(dir.path().join("多行.xlsx"))?;
        init(&db)?;
        sync(&db, Some(dir.path()), |_, _, _| {})?;
        let catalog = command(&db, "catalog", json!({}))?;
        let mut a = json!({"source":catalog[0],"target":catalog[1],"visibleOnly":true,
            "offset":1048574,"limit":8,"query":"编号:1 | 编码:0001"});
        a["source"]["column"] = "编码".into();
        a["target"]["column"] = "编码".into();
        let c = open(&db)?;
        let (_, rev) = revision(&c, &a)?;
        let (l, r) = alignment::sides(&c, &a)?;
        assert!(build(&c, &a, &l, &r, 1)?.is_none());
        let mut index = build(&c, &a, &l, &r, BUDGET)?.unwrap();
        assert_eq!(
            index.threads,
            POOL.as_ref()
                .map_or(1, rayon::ThreadPool::current_num_threads)
        );
        assert_eq!((index.left.len(), index.right.len()), (1024, 1024));
        let mut page = index.page(&c, &a, &l, &r, rev)?;
        assert_eq!(page["total"], 1048576);
        assert_eq!(page["items"][1]["ordinal"], 1024);
        assert_eq!(page["items"][1]["left"][2], "");
        assert_eq!(page["items"][1]["right"][2], "");
        assert!(!page.to_string().contains("不应返回"));
        page.as_object_mut().unwrap().remove("backend");
        page.as_object_mut().unwrap().remove("threads");
        assert_eq!(page, alignment::align(&c, &a)?);
        a["checks"] = json!([{"source":"编号","target":"编号"}]);
        a["status"] = "different".into();
        a["offset"] = (1024 * 1023 - 1).into();
        let mut checked = build(&c, &a, &l, &r, BUDGET)?.unwrap();
        assert_eq!(checked.groups.len(), 1024);
        let mut diff = checked.page(&c, &a, &l, &r, rev)?;
        assert_eq!(diff["total"], 1024 * 1023);
        assert_eq!(diff["same"], 1024);
        assert_eq!(diff["distinct"], 1024);
        assert_eq!(diff["items"][0]["ordinal"], 1023);
        assert_eq!(diff["items"][0]["sourceRow"], 1026);
        assert_eq!(diff["items"][0]["targetRow"], 1025);
        diff.as_object_mut().unwrap().remove("backend");
        diff.as_object_mut().unwrap().remove("threads");
        assert_eq!(diff, alignment::align(&c, &a)?);
        Ok(())
    }
}
