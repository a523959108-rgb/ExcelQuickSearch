//! FTS is a candidate generator only. Every answer is checked within a single row/block.
use super::{Hit, Res};
use std::collections::HashSet;

fn fold(s: &str) -> String {
    s.chars()
        .map(|ch| match ch {
            '\u{3000}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(ch as u32 - 0xfee0).unwrap(),
            _ => ch,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn grams(text: &str, index: bool, out: &mut HashSet<String>) {
    let mut run = Vec::new();
    let mut size = 0;
    for c in text.chars().chain([' ']) {
        let n = match c {
            '一'..='\u{9fff}' => 2,
            c if c.is_ascii_alphanumeric() => 3,
            _ => 0,
        };
        if size != n {
            if size > 0 {
                if size == 2 && (index || run.len() == 1) {
                    out.extend(run.iter().map(char::to_string));
                }
                if size == 3 && index && run.len() <= 128 {
                    out.insert(run.iter().collect());
                }
                // Never truncate sliding windows: an ID may be buried at the end of a long cell.
                out.extend(run.windows(size).map(|s| s.iter().collect::<String>()));
            }
            size = n;
            run.clear();
        }
        if n > 0 {
            run.push(c)
        }
    }
}

pub(super) fn tokens(values: &[String]) -> String {
    let mut out = HashSet::new();
    for val in values {
        grams(&fold(val), true, &mut out)
    }
    out.into_iter().collect::<Vec<_>>().join(" ")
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

fn lex(source: &str) -> Res<Vec<Token>> {
    let mut input = source.chars().peekable();
    let mut out = vec![];
    while let Some(ch) = input.next() {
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
                let mut cur = ch;
                loop {
                    match cur {
                        '"' => {
                            quoted = !quoted;
                            literal = true
                        }
                        '\\' if quoted && input.peek() == Some(&'"') => {
                            input.next();
                            text.push('"');
                        }
                        ':' | '：' if !quoted && separator.is_none() => {
                            separator = Some(text.len());
                            text.push(':')
                        }
                        _ => text.push(cur),
                    }
                    match input.peek() {
                        Some(&c) if quoted || !(c.is_whitespace() || "()|（）｜".contains(c)) => {
                            cur = input.next().unwrap()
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
                        let exact = !field.is_empty() && value.starts_with('=');
                        let value = if exact { value[1..].trim() } else { value };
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

fn select(header: &str, field: &str) -> bool {
    header.contains(field)
        || match field {
            "客户" => header.contains("公司名称"),
            "合同号" => header.contains("合同编号"),
            "订单号" => header.contains("订单编号"),
            _ => false,
        }
}

impl Query {
    pub(super) fn parse(s: &str) -> Res<Self> {
        if s.len() > 16384 {
            return Err("单条查询过长".into());
        }
        let mut it = lex(s)?.into_iter().peekable();
        if it.peek().is_none() {
            return Ok(Self::All);
        }
        let q = expression(&mut it, 0)?;
        if it.next().is_some() {
            return Err("多余的右括号".into());
        }
        Ok(q)
    }

    /// A missing gram in any OR branch requires a full scan for that disjunction.
    pub(super) fn fts(&self) -> Option<String> {
        match self {
            Self::Term { field, value, .. } if !matches!(field.as_str(), "file" | "sheet") => {
                let mut words = HashSet::new();
                grams(value, false, &mut words);
                // A subset of positive terms is safe since we verify the full query below.
                let mut words: Vec<_> = words.into_iter().collect();
                words.sort_unstable();
                (!words.is_empty()).then(|| {
                    words
                        .into_iter()
                        .take(24)
                        .map(|s| format!("\"{s}\""))
                        .collect::<Vec<_>>()
                        .join(" AND ")
                })
            }
            Self::And(terms) => {
                let parts: Vec<_> = terms.iter().filter_map(Self::fts).collect();
                (!parts.is_empty()).then(|| format!("({})", parts.join(" AND ")))
            }
            Self::Or(terms) => {
                let parts: Vec<_> = terms.iter().map(Self::fts).collect::<Option<_>>()?;
                Some(format!("({})", parts.join(" OR ")))
            }
            _ => None,
        }
    }
    pub(super) fn accepts(&self, hit: &Hit) -> bool {
        match self {
            Self::All => true,
            Self::And(list) => list.iter().all(|q| q.accepts(hit)),
            Self::Or(list) => list.iter().any(|q| q.accepts(hit)),
            Self::Not(q) => !q.accepts(hit),
            Self::Term {
                field,
                value,
                exact,
            } => {
                let test = |s: &str| {
                    if *exact {
                        fold(s.trim()) == *value
                    } else {
                        fold(s).contains(value)
                    }
                };
                match field.as_str() {
                    "file" => test(&hit.file),
                    "sheet" => test(&hit.sheet),
                    name => hit
                        .headers
                        .iter()
                        .zip(&hit.values)
                        .any(|(h, v)| (name.is_empty() || select(&fold(h), name)) && test(v)),
                }
            }
        }
    }
}
