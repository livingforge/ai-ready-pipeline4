//! A Word document on its paper: the width and margins of its last section,
//! its header and footer, and its paragraphs and tables in order, each
//! paragraph with its list number, indent and alignment and the pictures it
//! holds, each table with its merged cells, the borders it draws, its column
//! widths and shading. A picture the text does not place follows it.
//! Comments and notes follow as tables of their own.
use super::word_extras::{self, Extras};
use super::*;
use crate::excel::coordinate;
use crate::extraction::Sheet;
use foldhash::HashMap;
use roxmltree::Document as Xml;
use std::collections::BTreeMap as Map;

const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

/// The paper of a section: its width and margins, in pixels.
struct Paper {
    width: f64,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

/// The paper of the document's last section (the body's `sectPr`); A4 with
/// Word's margins when it gives none.
fn paper(document: &Document<'_>) -> Paper {
    // Twips: twentieths of a point, 15 to a pixel.
    let mut paper = Paper {
        width: 11_906.0,
        left: 1_440.0,
        right: 1_440.0,
        top: 1_440.0,
        bottom: 1_440.0,
    };
    if let Some(text) = document
        .source()
        .and_then(|original| original.office_part("word/document.xml"))
        && let Ok(xml) = Xml::parse(&text)
        && let Some(section) = xml
            .descendants()
            .rfind(|n| n.has_tag_name((WORD, "sectPr")))
    {
        let twips = |name: &str, attribute: &str| {
            section
                .children()
                .find(|n| n.has_tag_name((WORD, name)))?
                .attribute((WORD, attribute))?
                .parse::<f64>()
                .ok()
        };
        paper.width = twips("pgSz", "w").unwrap_or(paper.width);
        paper.left = twips("pgMar", "left").unwrap_or(paper.left);
        paper.right = twips("pgMar", "right").unwrap_or(paper.right);
        paper.top = twips("pgMar", "top").unwrap_or(paper.top);
        paper.bottom = twips("pgMar", "bottom").unwrap_or(paper.bottom);
    }
    Paper {
        width: paper.width / 15.0,
        left: paper.left / 15.0,
        right: paper.right / 15.0,
        top: paper.top / 15.0,
        bottom: paper.bottom / 15.0,
    }
}

pub(super) fn document(document: &Document<'_>, out: &mut Out) -> Result<Vec<Section>> {
    let sheets = &document.extraction.sheets;
    let named = |prefix: &'static str| {
        sheets
            .iter()
            .filter(move |s| s["name"].as_str().is_some_and(|n| n.starts_with(prefix)))
    };
    let paper = paper(document);
    out.page = 0;
    // What each part says of its paragraphs and tables beyond the
    // extraction, and the pictures placed with them.
    let extras = |sheet: &Sheet| {
        sheet["part"]
            .as_str()
            .and_then(|part| word_extras::read(document, part))
    };
    let mut placed: Vec<String> = vec![];
    // The header, footer and notes are pages of their own in the body.
    let mut parts = vec![];
    let mut part = |sheet: &Sheet, label: &'static str| {
        let part = Part::of(sheet["name"].as_str().unwrap_or_default(), label);
        let prefix = part.prefix.clone();
        parts.push(part);
        prefix
    };
    let mut html = format!(
        r#"<div class="paper" style="width:{:.0}px;padding:{:.0}px {:.0}px {:.0}px {:.0}px">"#,
        paper.width, paper.top, paper.right, paper.bottom, paper.left
    );
    for band in named("header-") {
        let prefix = part(band, "ヘッダー");
        let extras = extras(band);
        html.push_str(r#"<div class="band top">"#);
        flow(
            &mut html,
            document,
            band,
            &prefix,
            out,
            &Paragraphs,
            extras.as_ref(),
        )?;
        html.push_str("</div>");
        placed.extend(extras.into_iter().flat_map(|e| e.placed));
    }
    if let Some(body) = named("document").next() {
        let extras = extras(body);
        flow(
            &mut html,
            document,
            body,
            "",
            out,
            &Paragraphs,
            extras.as_ref(),
        )?;
        placed.extend(extras.into_iter().flat_map(|e| e.placed));
    }
    // Footnotes and endnotes under a short rule, as Word sets them.
    for notes in named("footnotes-").chain(named("endnotes-")) {
        let prefix = part(notes, "脚注");
        html.push_str(r#"<div class="notes">"#);
        flow(&mut html, document, notes, &prefix, out, &Paragraphs, None)?;
        html.push_str("</div>");
    }
    // The pictures no paragraph places: those of tables, text boxes and
    // parts not drawn above.
    let images: Vec<String> = document.extraction["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|asset| asset["path"].as_str())
        .filter(|path| !placed.iter().any(|p| p == path))
        .filter_map(|path| image_url(document.assets, path))
        .collect();
    if !images.is_empty() {
        html.push_str(r#"<div class="band bottom">図（本文中の位置を特定できないため、ここにまとめています）</div>"#);
        for url in images {
            let _ = write!(html, r#"<figure><img src="{url}" alt=""></figure>"#);
        }
    }
    for band in named("footer-") {
        let prefix = part(band, "フッター");
        let extras = extras(band);
        html.push_str(r#"<div class="band bottom">"#);
        flow(
            &mut html,
            document,
            band,
            &prefix,
            out,
            &Paragraphs,
            extras.as_ref(),
        )?;
        html.push_str("</div>");
    }
    html.push_str("</div>");
    let mut section = Section::new("document", html);
    section.parts = parts;
    // Comments beside the paper, each in a box of its own.
    let mut comments = String::new();
    for sheet in named("comments-") {
        let name = sheet["name"].as_str().unwrap_or_default();
        for cell in &sheet.cells {
            let shown = document.content.cell(name, cell.address());
            let mark = out.mark(shown, name, cell.address());
            let _ = write!(
                comments,
                r#"<div class="comment"{mark}>{}</div>"#,
                escape(&text_of(shown, Some(cell)))
            );
        }
    }
    if !comments.is_empty() {
        section.aside = format!(r#"<aside class="comments"><h3>コメント</h3>{comments}</aside>"#);
    }
    Ok(vec![section])
}

/// How a part draws the blocks of its flow: a paragraph outside tables, and
/// what a table cell shows before its text.
pub(super) trait Blocks {
    /// The paragraph at `address`, placed as `place`, with the CSS of its
    /// font, its difference `mark` and its `text` escaped.
    fn paragraph(&self, place: &str, address: &str, css: &str, mark: &str, text: &str) -> String;

    /// What table cell `address` shows before its text.
    fn before(&self, _address: &str) -> String {
        String::new()
    }
}

/// Word's paragraphs, as they are.
struct Paragraphs;

impl Blocks for Paragraphs {
    fn paragraph(&self, place: &str, _address: &str, css: &str, mark: &str, text: &str) -> String {
        format!(r#"<p data-a="{place}" style="{css}"{mark}>{text}</p>"#)
    }
}

/// Writes to `html` the paragraphs and tables of a part, in the order of its
/// rows: a row a table takes is a row of the table, any other the paragraph
/// in column A, drawn by `blocks`. Each is placed by its address after
/// `prefix`. With `extras`, what the original says of them beyond the
/// extraction is drawn.
pub(super) fn flow(
    html: &mut String,
    document: &Document<'_>,
    sheet: &Sheet,
    prefix: &str,
    out: &mut Out,
    blocks: &dyn Blocks,
    extras: Option<&Extras>,
) -> Result<()> {
    let name = sheet["name"].as_str().unwrap_or_default();
    let cells: HashMap<(u32, u32), crate::extraction::Cell<'_>> = sheet
        .cells
        .iter()
        .filter_map(|cell| Some((coordinate(cell.address()).ok()?, cell)))
        .collect();
    let last = cells.keys().map(|(_, r)| *r).max().unwrap_or(0);
    // Each table by its first row: its range.
    let tables: Map<u32, (u32, u32, u32, u32)> = sheet
        .items("tables")
        .filter_map(|table| {
            let (first, end) = table["range"].as_str()?.split_once(':')?;
            let (c0, r0) = coordinate(first).ok()?;
            let (c1, r1) = coordinate(end).ok()?;
            Some((r0, (c0, r0, c1, r1)))
        })
        .collect();
    let merges: Vec<(u32, u32, u32, u32)> = sheet["merges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let (first, end) = m.as_str()?.split_once(':')?;
            let (c0, r0) = coordinate(first).ok()?;
            let (c1, r1) = coordinate(end).ok()?;
            Some((c0, r0, c1, r1))
        })
        .collect();
    let mut row = 1;
    while row <= last {
        if let Some(&(c0, r0, c1, r1)) = tables.get(&row) {
            // The table in the widths its grid gives its columns, or, with
            // no grid, fitted to what they hold as Word fits it.
            let extra = extras.and_then(|e| e.tables.get(&r0));
            match extra {
                Some(extra) if extra.widths.len() == (c1 - c0 + 1) as usize => {
                    let _ = write!(
                        html,
                        r#"<table style="width:{:.0}px;max-width:100%"><colgroup>"#,
                        extra.widths.iter().sum::<f64>()
                    );
                    for width in &extra.widths {
                        let _ = write!(html, r#"<col style="width:{width:.0}px">"#);
                    }
                    html.push_str("</colgroup>");
                }
                Some(_) => html.push_str(r#"<table style="table-layout:auto">"#),
                None => html.push_str(r#"<table style="width:100%">"#),
            }
            // Without the original to say whether the table draws borders,
            // a cell marked as bordered is, and a cell holding nothing, which
            // has no style of its own, takes the borders its table draws.
            let ruled = (r0..=r1).any(|r| {
                (c0..=c1).any(|c| {
                    cell_style(sheet, cells.get(&(c, r)).copied())["border"]
                        .as_u64()
                        .is_some_and(|b| b > 0)
                })
            });
            for r in r0..=r1 {
                html.push_str("<tr>");
                for c in c0..=c1 {
                    let merge = merges.iter().find(|(m0, n0, m1, n1)| {
                        (*m0..=*m1).contains(&c) && (*n0..=*n1).contains(&r)
                    });
                    let span = match merge {
                        Some(&(m0, n0, m1, n1)) if (m0, n0) == (c, r) => {
                            format!(r#" colspan="{}" rowspan="{}""#, m1 - m0 + 1, n1 - n0 + 1)
                        }
                        Some(_) => continue,
                        None => String::new(),
                    };
                    let address = format!("{}{r}", crate::excel::column_name(c)?);
                    let cell = cells.get(&(c, r)).copied();
                    let shown = document.content.cell(name, &address);
                    let style = cell_style(sheet, cell);
                    let mut css = font_css(cell_font(sheet, cell, shown), style);
                    let bordered = match extra {
                        Some(extra) => extra.bordered,
                        None => {
                            style["border"].as_u64().is_some_and(|b| b > 0)
                                || (cell.is_none() && ruled)
                        }
                    };
                    if bordered {
                        css.push_str("border-color:#000;");
                    }
                    if style["fill"].as_u64().is_some_and(|f| f > 0) {
                        css.push_str("background:#e7e6e6;");
                    }
                    let mark = out.mark(shown, name, &address);
                    let _ = write!(
                        html,
                        r#"<td{span} data-a="{prefix}{address}" style="{css}"{mark}>{}{}</td>"#,
                        blocks.before(&address),
                        escape(&text_of(shown, cell))
                    );
                }
                html.push_str("</tr>");
            }
            html.push_str("</table>");
            row = r1 + 1;
            continue;
        }
        let address = format!("A{row}");
        let cell = cells.get(&(1, row)).copied();
        let shown = document.content.cell(name, &address);
        let mark = out.mark(shown, name, &address);
        let mut css = font_css(cell_font(sheet, cell, shown), cell_style(sheet, cell));
        let mut text = escape(&text_of(shown, cell));
        let extra = extras.and_then(|e| e.rows.get(&row));
        if let Some(extra) = extra {
            // The indent, with the first line hanging out of it by the room
            // of its number or bullet.
            if extra.left != 0.0 || extra.hanging != 0.0 {
                let _ = write!(
                    css,
                    "padding-left:{:.0}px;text-indent:{:.0}px;",
                    extra.left.max(0.0),
                    -extra.hanging
                );
            }
            if let Some(align) = extra.align {
                let _ = write!(css, "text-align:{align};");
            }
            if let Some(label) = &extra.label {
                text = format!(
                    r#"<span class="num" style="min-width:{:.0}px">{}</span>{text}"#,
                    extra.hanging.max(0.0),
                    escape(label)
                );
            }
        }
        html.push_str(&blocks.paragraph(
            &format!("{prefix}{address}"),
            &address,
            &css,
            &mark,
            &text,
        ));
        // The pictures of the paragraph and of those without text after it.
        for (url, width, height) in extra.iter().flat_map(|e| &e.pictures) {
            let size = if *width > 0.0 && *height > 0.0 {
                format!(r#" style="width:{width:.0}px;aspect-ratio:{width:.0}/{height:.0}""#)
            } else {
                String::new()
            };
            let _ = write!(html, r#"<figure><img src="{url}" alt=""{size}></figure>"#);
        }
        row += 1;
    }
    Ok(())
}
