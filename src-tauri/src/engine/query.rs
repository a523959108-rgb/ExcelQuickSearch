//! FTS is a candidate generator only. Every answer is checked within a single row/block.
use super::*;
use pinyin::ToPinyin;
use std::collections::HashSet;

use std::borrow::Cow;
use std::fmt::Write;

// The first two versions are still readable without re-importing any source.
// Rev 3 adds five- and eight-digit windows and Han/number boundaries.
// The old three- and six-character windows,
// single and adjacent Han characters and whole-cell hashes remain searchable.
pub(super) const INDEX_RULES: i64 = 3;

pub(super) fn fold(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars()
        .map(|ch| match ch {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(ch as u32 - 0xfee0).unwrap(),
            _ => ch,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

// The overwhelmingly common spreadsheet cells (numbers, symbols, lowercase
// ASCII and Han) need neither an owned copy nor a Unicode lowercase iterator.
fn normalized(s: &str) -> Cow<'_, str> {
    if s.chars().all(|c| match c {
        '\u{3400}'..='\u{9fff}' => true,
        _ => c.is_ascii() && !c.is_ascii_uppercase(),
    }) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(fold(s))
    }
}

// Only references into the folded cell are emitted. No Vec<char> per run,
// heap-allocated String per gram or double assembly of the resulting row.
fn grams<'a>(text: &'a str, index: bool, extended_grams: bool, mut emit: impl FnMut(&'a str)) {
    let mut start = 0;
    let mut kind = 0;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        let next = match c {
            '\u{3400}'..='\u{9fff}' => 2,
            c if c.is_ascii_alphanumeric() => 3,
            _ => 0,
        };
        if next == kind {
            continue;
        }
        let run = &text[start..i];
        if kind == 2 {
            // Each codepoint in this range occupies exactly three UTF-8 bytes.
            for j in (0..run.len()).step_by(3) {
                if index || run.len() == 3 {
                    emit(&run[j..j + 3]);
                }
                if j + 6 <= run.len() {
                    emit(&run[j..j + 6]);
                }
            }
        } else if kind == 3 {
            let mut digits: usize = 0;
            for (j, b) in run.bytes().enumerate() {
                let end = j + 1;
                digits = if b.is_ascii_digit() { digits + 1 } else { 0 };
                if end >= 3 {
                    emit(&run[end - 3..end]);
                }
                if extended_grams && digits >= 5 {
                    emit(&run[end - 5..end]);
                    // A short numeric suffix is common to many order, account
                    // and price fields. Keep the adjacent Han character when
                    // it is part of this cell (e.g. 客户00007 versus HT-00007).
                    if end == 5
                        && text[..start]
                            .chars()
                            .next_back()
                            .is_some_and(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
                    {
                        emit(&text[start - 3..start + end]);
                    }
                }
                if digits >= 6 {
                    emit(&run[end - 6..end]);
                }
                if extended_grams && digits >= 8 {
                    emit(&run[end - 8..end]);
                }
            }
        }
        kind = next;
        start = i;
    }
}

pub(super) fn tokens(values: &[String], meta: &Value) -> String {
    let formulas = list(&meta["formulas"])
        .iter()
        .filter(|_| yes(&meta["indexFormula"]))
        .filter_map(Value::as_str);
    let cells = values
        .iter()
        .map(String::as_str)
        .chain(formulas)
        .filter(|s| !s.is_empty())
        .map(normalized)
        .collect::<Vec<_>>();
    let mut distinct = HashSet::with_capacity(cells.len());
    let mut grams_seen = HashSet::with_capacity(cells.len() * 2);
    let mut out = String::with_capacity(cells.len() * 28);
    for value in &cells {
        let s = value.trim();
        if s.is_empty() || !distinct.insert(s) {
            continue;
        }
        // Pinyin, initials and nickname expansion are evaluated against the
        // current user dictionary by more(), never by the FTS query planner.
        // Do not store unused transliterations or arbitrary whole ASCII runs.
        write!(out, "eq{:016x} ", cell_hash(s)).unwrap();
        grams(s, true, true, |word| {
            if grams_seen.insert(word) {
                out.push_str(word);
                out.push(' ');
            }
        });
    }
    out.pop();
    out
}

// FTS only narrows down the candidates. Prefer long digit windows to avoid
// intersecting huge postings for every overlapping "000", "001", etc.
// Sorting bounded *query* tokens does not affect stream indexing memory.
pub(super) fn terms(value: &str, extended_grams: bool, limit: usize) -> Option<String> {
    let mut seen = HashSet::new();
    grams(value, false, extended_grams, |w| {
        seen.insert(w);
    });
    if seen.is_empty() {
        return None;
    }
    let mut words: Vec<_> = seen.into_iter().collect();
    words.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    let mut kept: Vec<&str> = Vec::new();
    for word in words {
        if !kept.iter().any(|w| w.contains(word)) {
            kept.push(word);
        }
        if kept.len() == limit {
            break;
        }
    }
    Some(
        kept.into_iter()
            .map(|s| format!("\"{s}\""))
            .collect::<Vec<_>>()
            .join(" AND "),
    )
}

#[derive(Debug)]
pub(super) enum Query {
    All,
    Term {
        field: String,
        value: String,
        exact: bool,
    },
    And(Vec<Query>),
    Or(Vec<Query>),
    Not(Box<Query>),
}

enum Token {
    Open,
    Close,
    Or,
    And,
    Not,
    Value(Query),
}

fn lex(source: &str, positions: &mut Vec<usize>) -> Res<Vec<Token>> {
    let mut input = source.chars().enumerate().peekable();
    let mut out = vec![];
    while let Some((pos, ch)) = input.next() {
        if ch.is_whitespace() {
            continue;
        }
        positions.push(pos + 1);
        if out.len() >= 250 {
            return Err("查询条件过多，请缩短搜索表达式".into());
        }
        match ch {
            '(' | '（' => out.push(Token::Open),
            ')' | '）' => out.push(Token::Close),
            '|' | '｜' => out.push(Token::Or),
            '-' | '－' => out.push(Token::Not),
            c if c.is_whitespace() => continue,
            _ => {
                let mut quoted = false;
                let mut literal = false;
                let mut text = String::new();
                let mut separator = None;
                let mut exact_marker = false;
                let mut cur = ch;
                loop {
                    match cur {
                        '"' => {
                            quoted = !quoted;
                            literal = true
                        }
                        '\\' if quoted && matches!(input.peek(), Some((_, '"'))) => {
                            input.next();
                            text.push('"');
                        }
                        ':' | '：' if !quoted && separator.is_none() => {
                            exact_marker = matches!(input.peek(), Some((_, '=' | '＝')));
                            separator = Some(text.len());
                            text.push(':')
                        }
                        _ => text.push(cur),
                    }
                    match input.peek() {
                        Some(&(_, c))
                            if quoted || !(c.is_whitespace() || "()|（）｜".contains(c)) =>
                        {
                            cur = input.next().unwrap().1
                        }
                        _ => break,
                    }
                }
                if quoted {
                    return Err("双引号未闭合".into());
                }
                let token = match text.as_str() {
                    "AND" if !literal => Token::And,
                    "OR" if !literal => Token::Or,
                    "NOT" if !literal => Token::Not,
                    _ => {
                        let (field, value) = match separator {
                            Some(0) => return Err("冒号前缺少列名".into()),
                            Some(i) => (&text[..i], &text[i + 1..]),
                            None => ("", text.as_str()),
                        };
                        let exact = !field.is_empty() && exact_marker;
                        let value = if exact {
                            value.strip_prefix(['=', '＝']).unwrap_or(value).trim()
                        } else {
                            value
                        };
                        if value.is_empty() {
                            return Err("请填写查询值".into());
                        }
                        Token::Value(Query::Term {
                            field: fold(field),
                            value: fold(value),
                            exact,
                        })
                    }
                };
                out.push(token)
            }
        }
    }
    Ok(out)
}

type Stream = std::iter::Peekable<std::vec::IntoIter<Token>>;
fn atom(it: &mut Stream, depth: u32) -> Res<Query> {
    if depth > 32 {
        return Err("查询嵌套层数过多".into());
    }
    match it.next() {
        Some(Token::Not) => Ok(Query::Not(Box::new(atom(it, depth + 1)?))),
        Some(Token::Open) => {
            let child = expression(it, depth + 1)?;
            if !matches!(it.next(), Some(Token::Close)) {
                return Err("缺少右括号".into());
            }
            Ok(child)
        }
        Some(Token::Value(q)) => Ok(q),
        _ => Err("运算符旁缺少查询条件".into()),
    }
}

fn expression(it: &mut Stream, depth: u32) -> Res<Query> {
    let mut alternatives = vec![];
    loop {
        let mut terms = vec![atom(it, depth)?];
        while !matches!(it.peek(), None | Some(Token::Or | Token::Close)) {
            if matches!(it.peek(), Some(Token::And)) {
                it.next();
            }
            terms.push(atom(it, depth)?);
        }
        alternatives.push(Query::And(terms));
        if matches!(it.peek(), Some(Token::Or)) {
            it.next();
        } else {
            break;
        }
    }
    Ok(Query::Or(alternatives))
}

impl Query {
    pub(super) fn parse(s: &str) -> Res<Self> {
        if s.len() > 16384 {
            return Err("单条查询过长".into());
        }
        let mut positions = vec![];
        let mut it = lex(s, &mut positions)
            .map_err(|e| format!("第 {} 个字符，{e}", positions.last().copied().unwrap_or(1)))?
            .into_iter()
            .peekable();
        if it.peek().is_none() {
            return Ok(Self::All);
        }
        let pos = |it: &Stream| positions[positions.len().saturating_sub(it.len() + 1)];
        let q = expression(&mut it, 0).map_err(|e| format!("第 {} 个字符，{e}", pos(&it)))?;
        if it.next().is_some() {
            return Err(format!("第 {} 个字符，多余的右括号", pos(&it)));
        }
        Ok(q)
    }

    /// A missing gram in any OR branch requires a full scan for that disjunction.
    pub(super) fn fts(&self, extended_grams: bool) -> Option<String> {
        match self {
            Self::Term {
                field,
                value,
                exact: true,
            } if !matches!(field.as_str(), "file" | "sheet") => {
                Some(format!("\"{}\"", cell_term(value)))
            }
            Self::Term { field, value, .. } if !matches!(field.as_str(), "file" | "sheet") => {
                terms(value, extended_grams, 24)
            }
            Self::And(terms) => {
                let parts: Vec<_> = terms.iter().filter_map(|q| q.fts(extended_grams)).collect();
                (!parts.is_empty()).then(|| format!("({})", parts.join(" AND ")))
            }
            Self::Or(terms) => {
                let parts: Vec<_> = terms
                    .iter()
                    .map(|q| q.fts(extended_grams))
                    .collect::<Option<_>>()?;
                Some(format!("({})", parts.join(" OR ")))
            }
            _ => None,
        }
    }
    // Expansion replaces positive value terms by a complete primary key.
    // Keep explicit source constraints and exclusions in the search syntax.
    pub(super) fn allows_related(&self, h: &mut Hit, pref: &Value, scope: &Value) -> bool {
        match self {
            Self::And(q) => q.iter().all(|t| t.allows_related(h, pref, scope)),
            Self::Or(q) => q.iter().any(|t| t.allows_related(h, pref, scope)),
            Self::Term { field, .. } if field != "file" && field != "sheet" => true,
            _ => self.accepts(h, pref, scope, false),
        }
    }
    pub(super) fn accepts(&self, h: &mut Hit, pref: &Value, scope: &Value, extended: bool) -> bool {
        match self {
            Self::All => true,
            Self::And(q) => q.iter().all(|expr| expr.accepts(h, pref, scope, extended)),
            Self::Or(q) => q.iter().any(|expr| {
                let (a, b) = (h.matched_columns.len(), h.reasons.len());
                let matched = expr.accepts(h, pref, scope, extended);
                if !matched {
                    h.matched_columns.truncate(a);
                    h.reasons.truncate(b);
                }
                matched
            }),
            Self::Not(q) => {
                let (a, b) = (h.matched_columns.len(), h.reasons.len());
                let neg = !q.accepts(h, pref, scope, false);
                h.matched_columns.truncate(a);
                h.reasons.truncate(b);
                neg
            }
            Self::Term {
                field,
                value,
                exact,
            } => {
                let test = |s: &str| {
                    if *exact {
                        normalized(s.trim()) == value.as_str()
                    } else {
                        normalized(s).contains(value)
                    }
                };
                match field.as_str() {
                    "file" => return test(&h.file),
                    "sheet" => return test(&h.sheet),
                    _ => {}
                }
                let mut found = false;
                for i in 0..h.values.len() {
                    if !allows(h, pref, scope, field, i) {
                        continue;
                    }
                    let field = &h.headers[i];
                    let direct = test(&h.values[i]);
                    let formula = (yes(&scope["searchFormulas"]) || yes(&h.meta["indexFormula"]))
                        && test(text(&h.meta["formulas"][i]));
                    let extra = if extended && !*exact {
                        more(field, &h.values[i], value, pref, scope)
                    } else {
                        vec![]
                    };
                    if direct || formula || !extra.is_empty() {
                        if !h.matched_columns.contains(field) {
                            h.matched_columns.push(field.clone())
                        }
                        if formula {
                            h.reasons.push(format!("{field} · 公式"))
                        }
                        for method in extra {
                            h.reasons.push(format!("{field} · {method}「{value}」"));
                        }
                        found = true;
                    }
                }
                found
            }
        }
    }
}

/// A compact FTS term for equality. Hash collisions only add candidates and never imply a match.
pub(super) fn cell_term(s: &str) -> String {
    format!("eq{:016x}", cell_hash(s))
}
fn cell_hash(s: &str) -> u64 {
    s.bytes().fold(14695981039346656037u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(1099511628211)
    })
}

pub(super) fn allows(h: &Hit, pref: &Value, scope: &Value, field: &str, i: usize) -> bool {
    if yes(&scope["visibleOnly"])
        && list(&h.meta["hiddenCols"])
            .iter()
            .any(|a| a.as_u64() == Some(i as u64))
    {
        return false;
    }
    if field.is_empty() {
        return true;
    }
    let name = normalized(&h.headers[i]);
    if let Some(raw) = field.strip_prefix('=') {
        return name == raw;
    }
    let mut best = None;
    let mut matched = false;
    for a in list(&pref["aliases"]) {
        if fold(text(&a["name"])) != field || !in_scope(h, a) {
            continue;
        }
        let rank = ["workspaceId", "fileId", "sheet", "block"]
            .iter()
            .enumerate()
            .map(|(i, &k)| if !a[k].is_null() { 1 << i } else { 0 })
            .sum::<i32>();
        if best.is_some_and(|v| rank < v) {
            continue;
        }
        if best != Some(rank) {
            matched = false;
        }
        best = Some(rank);
        matched |= list(&a["columns"]).iter().any(|v| fold(text(v)) == name);
    }
    if best.is_some() {
        return matched;
    }
    name.contains(field)
        || match field {
            "客户" => name.contains("公司名称"),
            "合同号" => name.contains("合同编号"),
            "订单号" => name.contains("订单编号"),
            _ => false,
        }
}
pub(super) fn in_scope(h: &Hit, a: &Value) -> bool {
    a["workspaceId"]
        .as_i64()
        .is_none_or(|n| n == 0 || n == h.workspace_id)
        && a["fileId"]
            .as_i64()
            .is_none_or(|n| n == 0 || n == h.file_id)
        && (text(&a["sheet"]).is_empty() || text(&a["sheet"]) == h.sheet)
        && (text(&a["block"]).is_empty() || text(&a["block"]) == h.block)
}

fn romanize(value: &str, dict: &Value) -> (String, String) {
    let mut full = String::new();
    let mut initials = String::new();
    let mut rest = value;
    while !rest.is_empty() {
        if let Some((key, mapped)) = dict.as_object().and_then(|d| {
            d.iter()
                .filter(|(s, _)| !s.is_empty() && rest.starts_with(s.as_str()))
                .max_by_key(|(s, _)| s.len())
        }) {
            for token in text(mapped).split_whitespace() {
                full.push_str(token);
                initials.extend(token.chars().next())
            }
            rest = &rest[key.len()..];
            continue;
        }
        let ch = rest.chars().next().unwrap();
        if let Some(p) = ch.to_pinyin() {
            full.push_str(p.plain());
            initials.extend(p.plain().chars().next());
        } else if ch.is_ascii_alphanumeric() {
            full.push(ch);
            initials.push(ch);
        }
        rest = &rest[ch.len_utf8()..];
    }
    (full.to_ascii_lowercase(), initials.to_ascii_lowercase())
}
fn more(field: &str, val: &str, needle: &str, pref: &Value, a: &Value) -> Vec<&'static str> {
    let mut out = vec![];
    if val.is_empty() {
        return out;
    }
    let enabled = |s: &str| list(&a["enhancements"]).iter().any(|x| text(x) == s);
    let val = fold(val);
    if enabled("subsequence") {
        let mut input = val.chars();
        if needle.chars().all(|c| input.any(|x| x == c)) {
            out.push("按字序")
        }
    }
    if (enabled("pinyin") || enabled("initials"))
        && needle.is_ascii()
        && val.chars().any(|c| c.to_pinyin().is_some())
    {
        let (full, initials) = romanize(&val, &pref["pinyin"]);
        if enabled("pinyin") && full.contains(needle) {
            out.push("拼音")
        }
        if enabled("initials") && initials.contains(needle) {
            out.push("首字母")
        }
    }
    if enabled("abbr") {
        let short = strip_company(needle);
        if !short.is_empty()
            && (strip_company(&val) == short
                || list(&pref["abbr"][needle])
                    .iter()
                    .any(|n| fold(text(n)) == val))
        {
            out.push("企业简称")
        }
    }
    if enabled("typo")
        && needle.chars().count() >= 4
        && ["名", "公司", "客户", "项目", "负责人", "企业"]
            .iter()
            .any(|v| field.contains(v))
        && ![
            "金额",
            "编号",
            "编码",
            "证件",
            "身份证",
            "单号",
            "电话",
            "价格",
            "代码",
        ]
        .iter()
        .any(|v| field.contains(v))
        && one_edit(strip_company(&val), strip_company(needle))
    {
        out.push("相差一字")
    }
    out
}
fn strip_company(s: &str) -> &str {
    for suffix in ["股份有限公司", "有限责任公司", "有限公司", "公司"] {
        if let Some(v) = s.strip_suffix(suffix) {
            return v;
        }
    }
    s
}
fn one_edit(a: &str, b: &str) -> bool {
    let (mut x, mut y) = (a.chars().collect::<Vec<_>>(), b.chars().collect::<Vec<_>>());
    if x.len() < y.len() {
        std::mem::swap(&mut x, &mut y);
    }
    if x.len() == y.len() {
        return x.iter().zip(y).filter(|(l, r)| **l != *r).count() == 1;
    }
    if x.len() != y.len() + 1 {
        return false;
    }
    let p = x.iter().zip(&y).take_while(|(l, r)| l == r).count();
    x[p + 1..] == y[p..]
}
