//! Additional OOXML metadata that is lost when converting cells to calamine::Data.
//! Read the ZIP in-place; no package path is ever extracted to disk.
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::BufReader,
    path::Path,
};
use zip::ZipArchive;

pub type Pos = (u32, u32); // absolute, one-based row and column
#[derive(Default)]
pub struct Layout {
    pub merges: Vec<(Pos, Pos)>,
    pub styles: HashMap<Pos, Mask>,
    pub hidden_rows: HashSet<u32>,
    pub hidden_cols: HashSet<u32>,
    pub has_formulas: bool,
}
#[derive(Clone, Copy, Debug)]
pub enum Mask {
    Zero(usize),
    Percent(usize),
    Text,
}

pub struct Package {
    zip: ZipArchive<File>,
    parts: HashMap<String, String>,
    masks: HashMap<usize, Mask>,
}

fn attr(tag: &BytesStart<'_>, key: &[u8]) -> Option<String> {
    tag.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == key)
        .and_then(|a| {
            quick_xml::escape::unescape(std::str::from_utf8(&a.value).ok()?)
                .ok()
                .map(|s| s.into_owned())
        })
}
fn read_tags(
    zip: &mut ZipArchive<File>,
    part: &str,
    mut on_tag: impl FnMut(&BytesStart<'_>, bool),
) -> Result<(), String> {
    let file = zip
        .by_name(part)
        .map_err(|e| format!("读取工作簿部件 {part} 失败，{e}"))?;
    let mut xml = Reader::from_reader(BufReader::new(file));
    let mut buf = Vec::new();
    let mut cell_formats = false;
    loop {
        match xml
            .read_event_into(&mut buf)
            .map_err(|e| format!("解析 {part} 失败，{e}"))?
        {
            Event::Start(tag) if tag.local_name().as_ref() == b"cellXfs" => cell_formats = true,
            Event::End(tag) if tag.local_name().as_ref() == b"cellXfs" => cell_formats = false,
            Event::Start(tag) | Event::Empty(tag) => on_tag(&tag, cell_formats),
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

fn position(address: &str) -> Option<Pos> {
    let n = address
        .bytes()
        .take_while(|c| c.is_ascii_alphabetic())
        .count();
    if !(1..=3).contains(&n) {
        return None;
    }
    let col = address[..n].bytes().fold(0u32, |x, b| {
        x * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1)
    });
    let row = address[n..].parse::<u32>().ok()?;
    (col <= 16384 && (1..=1048576).contains(&row)).then_some((row, col))
}

impl Package {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(super::io_error)?;
        let mut zip = ZipArchive::new(file).map_err(|e| format!("无法读取工作簿，{e}"))?;
        let mut rels = HashMap::new();
        read_tags(&mut zip, "xl/_rels/workbook.xml.rels", |tag, _| {
            if tag.local_name().as_ref() == b"Relationship" {
                if let (Some(id), Some(target)) = (attr(tag, b"Id"), attr(tag, b"Target")) {
                    let part = if let Some(abs) = target.strip_prefix('/') {
                        abs.to_owned()
                    } else {
                        format!("xl/{}", target.trim_start_matches("./"))
                    };
                    rels.insert(id, part);
                }
            }
        })?;
        let mut parts = HashMap::new();
        read_tags(&mut zip, "xl/workbook.xml", |tag, _| {
            if tag.local_name().as_ref() == b"sheet" {
                if let (Some(name), Some(id)) = (attr(tag, b"name"), attr(tag, b"id")) {
                    if let Some(part) = rels.get(&id) {
                        parts.insert(name, part.clone());
                    }
                }
            }
        })?;
        let mut masks = HashMap::new();
        if zip.index_for_name("xl/styles.xml").is_some() {
            let mut widths = HashMap::from([
                ("9".to_owned(), Mask::Percent(0)),
                ("10".to_owned(), Mask::Percent(2)),
                ("49".to_owned(), Mask::Text),
            ]);
            let mut idx = 0usize;
            read_tags(&mut zip, "xl/styles.xml", |tag, cell_formats| {
                match tag.local_name().as_ref() {
                    b"numFmt" => {
                        if let (Some(id), Some(code)) =
                            (attr(tag, b"numFmtId"), attr(tag, b"formatCode"))
                        {
                            let first = code.split(';').next().unwrap_or_default().trim();
                            if (2..=128).contains(&first.len()) && first.bytes().all(|n| n == b'0')
                            {
                                widths.insert(id, Mask::Zero(first.len()));
                            } else if let Some(n) = first.strip_suffix('%') {
                                if n.starts_with('0') && n.bytes().all(|x| matches!(x, b'0' | b'.'))
                                {
                                    widths.insert(
                                        id,
                                        Mask::Percent(
                                            n.split_once('.').map_or(0, |(_, t)| t.len().min(12)),
                                        ),
                                    );
                                }
                            } else if first == "@" {
                                widths.insert(id, Mask::Text);
                            }
                        }
                    }
                    b"xf" if cell_formats => {
                        if let Some(width) =
                            attr(tag, b"numFmtId").and_then(|id| widths.get(&id).copied())
                        {
                            masks.insert(idx, width);
                        }
                        idx += 1;
                    }
                    _ => {}
                }
            })?;
        }
        Ok(Self { zip, parts, masks })
    }
    pub fn layout(&mut self, name: &str) -> Result<Layout, String> {
        let mut layout = Layout::default();
        let part = self
            .parts
            .get(name)
            .ok_or_else(|| format!("找不到工作表 {name} 对应的内容"))?;
        read_tags(&mut self.zip, part, |tag, _| {
            match tag.local_name().as_ref() {
                b"mergeCell" => {
                    if let Some(rect) = attr(tag, b"ref").and_then(|r| {
                        let (a, b) = r.split_once(':')?;
                        Some((position(a)?, position(b)?))
                    }) {
                        layout.merges.push(rect);
                    }
                }
                b"f" => layout.has_formulas = true,
                b"row" | b"col"
                    if matches!(attr(tag, b"hidden").as_deref(), Some("1" | "true")) =>
                {
                    let number = |k| attr(tag, k).and_then(|v| v.parse::<u32>().ok());
                    if let Some(row) = number(b"r") {
                        layout.hidden_rows.insert(row);
                    } else if let (Some(a), Some(b)) = (number(b"min"), number(b"max")) {
                        layout.hidden_cols.extend(a.max(1)..=b.min(16384));
                    }
                }
                b"c" if !self.masks.is_empty() => {
                    if let Some(&width) = attr(tag, b"s")
                        .and_then(|s| s.parse::<usize>().ok())
                        .and_then(|i| self.masks.get(&i))
                    {
                        if let Some(pos) = attr(tag, b"r").and_then(|s| position(&s)) {
                            layout.styles.insert(pos, width);
                        }
                    }
                }
                _ => {}
            }
        })?;
        Ok(layout)
    }
}
