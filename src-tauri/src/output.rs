//! Export the current projection, preserving display text, row order and column order.
mod book;
pub(crate) use book::command;
pub use book::{cancel_export, export_book, export_ticket, export_with_ticket};
use std::{borrow::Cow, fs::File, io::Write, path::Path};
use tempfile::NamedTempFile;

fn check(headers: &[String], rows: &[Vec<String>]) -> Result<(), String> {
    if headers.is_empty() || rows.is_empty() {
        return Err("请先选择列和数据行".into());
    }
    if rows.iter().any(|r| r.len() != headers.len()) {
        return Err("数据与列头数量不一致，请刷新重试".into());
    }
    Ok(())
}

// CSV/TSV lack a literal string cell type. Protect headers as well as data.
fn literal(s: &str) -> Cow<'_, str> {
    let first =
        s.trim_start_matches(|c: char| c.is_whitespace() || c.is_control() || c == '\u{feff}');
    let signed_number =
        first.starts_with(['+', '-']) && first.trim_end().parse::<f64>().is_ok_and(f64::is_finite);
    if s.starts_with(['\t', '\r', '\n'])
        || (!signed_number && first.starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']))
    {
        Cow::Owned(format!("'{s}"))
    } else {
        Cow::Borrowed(s)
    }
}

pub fn export(
    path: &Path,
    headers: &[String],
    rows: &[Vec<String>],
    format: &str,
) -> Result<(), String> {
    check(headers, rows)?;
    book::simple(path, headers, rows, format)
}
fn tsv(s: &str) -> String {
    if s.contains(['\t', '\r', '\n', '"']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}
fn markdown(row: &[String]) -> String {
    let cells = row
        .iter()
        .map(|s| {
            escape(s)
                .replace('\\', "\\\\")
                .replace('|', "\\|")
                .replace('\n', "<br>")
        })
        .collect::<Vec<_>>();
    format!("| {} |", cells.join(" | "))
}

pub fn clipboard(
    headers: &[String],
    rows: &[Vec<String>],
    mode: &str,
    include_header: bool,
) -> Result<(String, Option<String>), String> {
    if mode == "plain" && !include_header && rows.len() == 1 && rows[0].len() == 1 {
        return Ok((rows[0][0].clone(), None));
    }
    check(headers, rows)?;
    if let Some(template) = mode.strip_prefix("template:") {
        let mut parts = Vec::new();
        let mut tail = template;
        while let Some((prefix, body)) = tail.split_once("{{") {
            let (field, next) = body.split_once("}}").ok_or("模板中有未结束的字段")?;
            let index = headers
                .iter()
                .position(|h| h == field.trim())
                .ok_or_else(|| format!("模板缺少列「{}」，请调整列或模板", field.trim()))?;
            parts.push((prefix, index));
            tail = next;
        }
        if parts.is_empty() {
            return Err("模板至少需要一个 {{列名}}".into());
        }
        let rendered = rows
            .iter()
            .map(|row| {
                let mut line = String::new();
                for (prefix, i) in &parts {
                    line.push_str(prefix);
                    line.push_str(&row[*i]);
                }
                line.push_str(tail);
                line
            })
            .collect::<Vec<_>>()
            .join("\r\n");
        return Ok((rendered, None));
    }
    if let Some(sep) = mode.strip_prefix("delimiter:") {
        let lines = include_header
            .then_some(headers)
            .into_iter()
            .chain(rows.iter().map(Vec::as_slice))
            .map(|r| r.join(sep))
            .collect::<Vec<_>>();
        return Ok((lines.join("\r\n"), None));
    }
    let mut lines = Vec::new();
    match mode {
        "card" => {
            for row in rows {
                let card = row
                    .iter()
                    .zip(headers)
                    .filter(|(s, _)| !s.trim().is_empty())
                    .map(|(s, h)| format!("{h}：{s}"))
                    .collect::<Vec<_>>()
                    .join("\r\n");
                if !card.is_empty() {
                    lines.push(card);
                }
            }
            Ok((lines.join("\r\n----------------\r\n"), None))
        }
        "markdown" => {
            lines.push(markdown(headers));
            lines.push(markdown(&vec!["---".into(); headers.len()]));
            lines.extend(rows.iter().map(|r| markdown(r)));
            Ok((lines.join("\r\n"), None))
        }
        "excel" | "plain" => {
            let mut html = (mode == "excel").then(|| String::from("<table>"));
            for row in include_header
                .then_some(headers)
                .into_iter()
                .chain(rows.iter().map(Vec::as_slice))
            {
                let mut fields = Vec::new();
                if let Some(h) = &mut html {
                    h.push_str("<tr>");
                }
                for value in row {
                    let s = literal(value);
                    // A trailing blank record otherwise looks like a line terminator to
                    // a TSV reader. Plain single-cell copy keeps its literal semantics.
                    fields.push(if mode == "excel" && row.len() == 1 && s.is_empty() {
                        "\"\"".to_owned()
                    } else {
                        tsv(&s)
                    });
                    if let Some(h) = &mut html {
                        let digits = s.trim();
                        let protected = s != value.as_str()
                            || (digits.bytes().all(|d| d.is_ascii_digit())
                                && (digits.len() >= 11
                                    || (digits.starts_with('0') && digits.len() >= 2)));
                        h.push_str(if protected {
                            r#"<td style="mso-number-format:'\@'">"#
                        } else {
                            "<td>"
                        });
                        h.push_str(
                            &escape(&s)
                                .replace('\n', r#"<br style="mso-data-placement:same-cell">"#),
                        );
                        h.push_str("</td>");
                    }
                }
                if let Some(h) = &mut html {
                    h.push_str("</tr>");
                }
                lines.push(fields.join("\t"));
            }
            if let Some(h) = &mut html {
                h.push_str("</table>");
            }
            Ok((lines.join("\r\n"), html))
        }
        _ => Err("不支持的复制模式".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> (Vec<String>, Vec<Vec<String>>) {
        (
            vec!["编号".into(), "备注".into()],
            vec![
                vec!["001234".into(), "客户 <A> | \"B\"\n第二行".into()],
                vec!["123456789012345678".into(), "=2+3".into()],
                vec!["003".into(), String::new()],
            ],
        )
    }
    #[test]
    fn clipboard_modes() {
        let (h, r) = example();
        let (text, frag) = clipboard(&h, &r, "excel", true).unwrap();
        assert!(text.starts_with("编号\t备注\r\n001234\t\"客户 <A> | \"\"B\"\"\n第二行\""));
        assert!(text.contains("\t'=2+3"));
        let html = frag.unwrap();
        assert!(html.contains("&lt;A&gt;") && html.contains("mso-data-placement:same-cell"));
        assert!(html.contains(r#"mso-number-format:'\@'">001234"#));
        assert!(html.contains(r#"mso-number-format:'\@'">123456789012345678"#));
        assert!(clipboard(&h, &r, "card", false)
            .unwrap()
            .0
            .ends_with("编号：003"));
        let md = clipboard(&h, &r, "markdown", false).unwrap().0;
        assert!(md.contains(r#"\|"#) && md.contains("<br>") && md.contains("| --- | --- |"));
        assert_eq!(
            clipboard(&[], &[vec!["=2+3".into()]], "plain", false)
                .unwrap()
                .0,
            "=2+3"
        );
        assert_eq!(literal("  @query"), "'  @query");
        assert_eq!(literal("-12.50"), "-12.50");
    }

    #[test]
    fn single_column_excel_retains_blank_records_without_changing_plain_copy() {
        let headers = ["负责人".to_owned()];
        let rows = [
            vec![String::new()],
            vec!["小林".into()],
            vec![String::new()],
        ];
        let (tsv, html) = clipboard(&headers, &rows, "excel", false).unwrap();
        assert_eq!(tsv, "\"\"\r\n小林\r\n\"\"");
        assert_eq!(html.unwrap().matches("<tr>").count(), 3);
        assert_eq!(
            clipboard(&headers, &rows[..1], "excel", false).unwrap().0,
            "\"\""
        );
        assert_eq!(
            clipboard(&headers, &rows[..1], "plain", false).unwrap().0,
            ""
        );
        let pair = ["姓名".into(), "编号".into()];
        let rows = [
            vec!["小林".into(), "2".into()],
            vec![String::new(), String::new()],
        ];
        assert_eq!(
            clipboard(&pair, &rows, "excel", false).unwrap().0,
            "小林\t2\r\n\t"
        );
    }

    #[test]
    fn output_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let (h, r) = example();
        for ext in ["xlsx", "csv"] {
            let path = dir.path().join(format!("新表.{ext}"));
            export(&path, &h, &r, ext).unwrap();
            assert!(export(&path, &h, &[vec!["A".into(), "B".into()]], ext).is_err());
            let blocks = crate::parser::parse(&path).unwrap();
            assert_eq!(blocks[0].headers, h);
            assert_eq!(blocks[0].rows[0].1, r[0]);
            assert_eq!(blocks[0].rows[1].1[0], r[1][0]);
            if ext == "csv" {
                assert!(std::fs::read(&path).unwrap().starts_with(b"\xef\xbb\xbf"));
                assert_eq!(blocks[0].rows[1].1[1], "'=2+3");
            } else {
                use std::io::Read;
                assert_eq!(blocks[0].rows[1].1[1], "=2+3");
                let mut zip = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
                let mut data = String::new();
                zip.by_name("xl/worksheets/sheet1.xml")
                    .unwrap()
                    .read_to_string(&mut data)
                    .unwrap();
                assert!(
                    data.contains("<autoFilter")
                        && data.contains("state=\"frozen\"")
                        && !data.contains("<f>")
                );
            }
        }
        let path = dir.path().join("过长.xlsx");
        assert!(export(&path, &h, &[vec!["X".repeat(32768), String::new()]], "xlsx").is_err());
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
