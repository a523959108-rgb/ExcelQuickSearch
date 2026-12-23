//! Export the current projection, preserving display text, row order and column order.
use rust_xlsxwriter::{Format, FormatBorder, Workbook};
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

fn write_csv(
    file: &mut File,
    headers: &[String],
    rows: &[Vec<String>],
) -> Result<(), Box<dyn std::error::Error>> {
    file.write_all(b"\xef\xbb\xbf")?;
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(file);
    for row in std::iter::once(headers).chain(rows.iter().map(Vec::as_slice)) {
        w.write_record(row.iter().map(|s| literal(s).into_owned()))?;
    }
    w.flush()?;
    Ok(())
}

fn write_book(
    file: &mut File,
    headers: &[String],
    rows: &[Vec<String>],
) -> Result<(), Box<dyn std::error::Error>> {
    if headers.len() > 16384 {
        return Err("工作表超过 16,384 列，请减少导出列".into());
    }
    let mut wb = Workbook::new();
    let head = Format::new()
        .set_bold()
        .set_background_color(0xF3F4F6)
        .set_border(FormatBorder::Thin)
        .set_text_wrap();
    let text = Format::new().set_num_format("@").set_text_wrap();
    for (part, chunk) in rows.chunks(1_048_575).enumerate() {
        let ws = wb.add_worksheet();
        ws.set_name(format!("查询结果{}", part + 1))?;
        ws.set_freeze_panes(1, 0)?;
        ws.autofilter(0, 0, chunk.len() as u32, (headers.len() - 1) as u16)?;
        let mut widths = vec![10; headers.len()];
        for (i, row) in std::iter::once(headers)
            .chain(chunk.iter().map(Vec::as_slice))
            .enumerate()
        {
            for (j, s) in row.iter().enumerate() {
                if s.encode_utf16().count() > 32767 {
                    return Err(format!(
                        "第 {} 张表的第 {} 行第 {} 列超过 32,767 字符，请缩短内容或导出 CSV",
                        part + 1,
                        i + 1,
                        j + 1
                    )
                    .into());
                }
                let w = s
                    .lines()
                    .map(|line| {
                        line.chars()
                            .map(|c| if c.is_ascii() { 1 } else { 2 })
                            .sum::<usize>()
                    })
                    .max()
                    .unwrap_or(0);
                widths[j] = widths[j].max((w + if i == 0 { 4 } else { 2 }).min(50));
                // Never send untrusted input to the generic formula-aware writer.
                ws.write_string_with_format(
                    i as u32,
                    j as u16,
                    s.as_str(),
                    if i == 0 { &head } else { &text },
                )?;
            }
        }
        for (column, width) in widths.iter().enumerate() {
            ws.set_column_width(column as u16, *width as f64)?;
        }
    }
    wb.save_to_writer(file)?;
    Ok(())
}

pub fn export(
    path: &Path,
    headers: &[String],
    rows: &[Vec<String>],
    format: &str,
) -> Result<(), String> {
    check(headers, rows)?;
    if !matches!(format, "xlsx" | "csv")
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case(format))
    {
        return Err("文件扩展名与导出格式不一致".into());
    }
    if path.exists() {
        return Err("目标文件已存在，请另选文件名".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = NamedTempFile::new_in(parent).map_err(|e| format!("无法创建临时文件，{e}"))?;
    let file = tmp.as_file_mut();
    if format == "csv" {
        write_csv(file, headers, rows)
    } else {
        write_book(file, headers, rows)
    }
    .map_err(|e| format!("导出失败，{e}"))?;
    file.sync_all().map_err(|e| format!("文件写入失败，{e}"))?;
    tmp.persist_noclobber(path)
        .map_err(|e| format!("保存失败，请检查文件名或选择其他目录。{}", e.error))?;
    Ok(())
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
                    fields.push(tsv(&s));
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
