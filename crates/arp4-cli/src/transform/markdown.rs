//! Markdown of a document: its pages as sections, their elements in the
//! order of the content, each table a GitHub Flavored Markdown table of its
//! records. Markdown merges no cells: the value of a category is written in
//! every row it heads, and the upper headings of a column before its own.
use super::{Block, Diagram, Document, Held, Line, Picture, Table, plain};
use std::fmt::Write as _;

/// A value the content changes, as the view lists it: where it is, the
/// content's value and what the original says.
pub struct Change {
    pub place: String,
    pub value: String,
    pub note: String,
}

/// What the Markdown of a document is written with.
#[derive(Default)]
pub struct Options<'a> {
    /// The path from the Markdown file to the folder of the document's
    /// records, which its images are named under; without it images are
    /// named and not linked.
    pub records: Option<&'a str>,
    /// The values the content changes, listed after the pages.
    pub changes: &'a [Change],
}

/// The Markdown of `document`.
pub fn markdown(document: &Document, options: Option<&Options<'_>>) -> String {
    let default = Options::default();
    let options = options.unwrap_or(&default);
    let mut out = String::new();
    let name = document
        .source
        .rsplit('/')
        .next()
        .unwrap_or(&document.source);
    let _ = writeln!(out, "# {}", inline(name));
    for page in &document.pages {
        // A document of one page has no page to tell from another.
        if document.pages.len() > 1 || page.hidden {
            let hidden = if page.hidden { "（非表示）" } else { "" };
            let _ = write!(out, "\n## {}{hidden}\n", inline(&page.label));
        }
        let mut listed = false;
        for block in &page.blocks {
            let item = matches!(block, Block::Checkbox(_));
            let mut text = String::new();
            block_markdown(block, options, &mut text);
            if text.is_empty() {
                continue;
            }
            // The items of a list follow each other without an empty line.
            if !(item && listed) {
                out.push('\n');
            }
            out.push_str(&text);
            listed = item;
        }
    }
    if !options.changes.is_empty() {
        out.push_str("\n## 内容の変更\n\n| 場所 | 内容の値 | 原本との違い |\n|---|---|---|\n");
        for change in options.changes {
            let _ = writeln!(
                out,
                "| {} | {} | {} |",
                cell(&change.place),
                cell(&change.value),
                cell(&change.note)
            );
        }
    }
    out
}

fn block_markdown(block: &Block, options: &Options<'_>, out: &mut String) {
    match block {
        Block::Text(held) => {
            let text = held.text();
            if !text.trim().is_empty() {
                let _ = writeln!(out, "{}", paragraph(&text));
            }
        }
        Block::Formula(formula) => {
            let _ = writeln!(out, "{}", code(&formula.text()));
        }
        Block::Table(table) => table_markdown(table, out),
        Block::Picture(picture) => picture_markdown(picture, options, out),
        Block::Diagram(diagram) => diagram_markdown(diagram, out),
        Block::Checkbox(checkbox) => {
            let mark = if checkbox.checked == Some(true) {
                "x"
            } else {
                " "
            };
            let mut notes = vec![];
            if checkbox.checked.is_none() {
                notes.push("状態は未確定".to_owned());
            }
            if let Some(linked) = &checkbox.linked_cell {
                notes.push(format!("リンク先 {linked}"));
            }
            let notes = if notes.is_empty() {
                String::new()
            } else {
                format!("（{}）", notes.join("、"))
            };
            let _ = writeln!(out, "- [{mark}] {}{notes}", item(&checkbox.text));
        }
        Block::Object("chart") => out.push_str("*（グラフ）*\n"),
        Block::Object("image") => out.push_str("*（画像）*\n"),
        // A drawing holding no text says nothing to a reader.
        Block::Object(_) | Block::Blank => {}
    }
}

fn table_markdown(table: &Table, out: &mut String) {
    if let Some(title) = &table.title {
        let text = title.text().replace('\n', " ");
        let text = if title.formula {
            code(&text)
        } else {
            inline(&text)
        };
        let _ = writeln!(out, "**{text}**");
    }
    if !table.columns.is_empty() {
        if table.title.is_some() {
            out.push('\n');
        }
        // Markdown has no table without a heading row: that of a table of
        // no heading record is left empty.
        let headers: Vec<String> = match table.headed() {
            Some(headers) => headers
                .iter()
                .map(|header| match &header.own {
                    Some(own) => held(own),
                    None => cell(&header.text),
                })
                .collect(),
            None => vec![String::new(); table.columns.len()],
        };
        let _ = writeln!(out, "| {} |", headers.join(" | "));
        let _ = writeln!(out, "|{}", "---|".repeat(headers.len()));
        for row in &table.rows {
            // A record under another is told by a mark before its first value.
            let mut under = row.depth;
            let cells: Vec<String> = row
                .cells
                .iter()
                .map(|c| {
                    let text = held(&c.held);
                    if under > 0 && !text.is_empty() && !c.repeated {
                        let mark = format!("{}└ ", "　".repeat(under - 1));
                        under = 0;
                        return format!("{mark}{text}");
                    }
                    text
                })
                .collect();
            let _ = writeln!(out, "| {} |", cells.join(" | "));
        }
    }
    for note in &table.notes {
        let text = if note.formula {
            code(&note.text())
        } else {
            paragraph(&note.text())
        };
        let _ = write!(out, "\n> {}\n", text.replace('\n', "\n> "));
    }
}

fn picture_markdown(picture: &Picture, options: &Options<'_>, out: &mut String) {
    let kind = match picture.kind.as_deref() {
        Some("diagram") => "図",
        Some("chart") => "グラフ",
        Some("screen") => "画面",
        Some("table") => "表",
        Some("text") => "文字",
        Some("photo") => "写真",
        _ => "画像",
    };
    let mut parts: Vec<String> = vec![];
    match (&picture.asset, options.records) {
        (Some(asset), Some(records)) => parts.push(format!(
            "![{kind}]({})\n",
            link(&format!("{}/{asset}", records.trim_end_matches('/')))
        )),
        (Some(asset), None) => parts.push(format!("*（{kind}: {}）*\n", inline(asset))),
        (None, _) => {}
    }
    if let Some(description) = &picture.description {
        parts.push(format!("{}\n", paragraph(description)));
    }
    if !picture.text.trim().is_empty() {
        parts.push(fenced(&picture.text));
    }
    for table in &picture.tables {
        let width = table.iter().map(Vec::len).max().unwrap_or(0);
        if width == 0 {
            continue;
        }
        let mut text = String::new();
        for (n, row) in table.iter().enumerate() {
            let cells: Vec<String> = (0..width)
                .map(|i| cell(row.get(i).map_or("", String::as_str)))
                .collect();
            let _ = writeln!(text, "| {} |", cells.join(" | "));
            if n == 0 {
                let _ = writeln!(text, "|{}", "---|".repeat(width));
            }
        }
        parts.push(text);
    }
    if let Some(chart) = &picture.chart {
        let mut text = format!(
            "| 系列 | {} |\n|{}\n",
            chart
                .categories
                .iter()
                .map(|c| cell(c))
                .collect::<Vec<_>>()
                .join(" | "),
            "---|".repeat(chart.categories.len() + 1)
        );
        for (name, values) in &chart.series {
            let values: Vec<String> = (0..chart.categories.len())
                .map(|i| values.get(i).map(plain).unwrap_or_default())
                .collect();
            let _ = writeln!(text, "| {} | {} |", cell(name), values.join(" | "));
        }
        parts.push(text);
    }
    if !picture.lines.is_empty() || !picture.nodes.is_empty() {
        let mut text = lines_markdown(&picture.lines);
        for node in &picture.nodes {
            let _ = writeln!(text, "- {}", item(node));
        }
        parts.push(text);
    }
    if !picture.contains.is_empty() {
        let mut text = String::new();
        for (around, shapes) in &picture.contains {
            let _ = writeln!(text, "- {}", item(around));
            for shape in shapes {
                let _ = writeln!(text, "  - {}", item(shape));
            }
        }
        parts.push(text);
    }
    for (label, list) in [("印", &picture.marks), ("取り消し線", &picture.struck)] {
        if !list.is_empty() {
            let mut text = format!("{label}:\n\n");
            for entry in list {
                let _ = writeln!(text, "- {}", item(entry));
            }
            parts.push(text);
        }
    }
    if let Some(unread) = &picture.unread {
        parts.push(format!(
            "*（文字は読み取っていません: {}）*\n",
            inline(unread)
        ));
    }
    out.push_str(&parts.join("\n"));
}

fn diagram_markdown(diagram: &Diagram, out: &mut String) {
    let at = diagram
        .at
        .as_deref()
        .map(|at| format!("（{}）", inline(at)))
        .unwrap_or_default();
    let _ = writeln!(out, "**図形のまとまり**{at}");
    // Each shape under the shape around it.
    fn under(diagram: &Diagram, around: Option<&str>, depth: usize, out: &mut String) {
        // A shape naming a shape the diagram lacks stands at the top.
        let known = |key: &str| diagram.shapes.iter().any(|shape| shape.key == key);
        for shape in &diagram.shapes {
            let inside = shape.inside.as_deref().filter(|key| known(key));
            if inside != around || depth > diagram.shapes.len() {
                continue;
            }
            let text = shape.text.trim();
            let label = if text.is_empty() {
                format!("（{} {}）", inline(&shape.kind), inline(&shape.key))
            } else {
                format!("{}（{}）", item(text), inline(&shape.kind))
            };
            let _ = writeln!(out, "{}- {label}", "  ".repeat(depth));
            under(diagram, Some(&shape.key), depth + 1, out);
        }
    }
    if !diagram.shapes.is_empty() {
        out.push('\n');
        under(diagram, None, 0, out);
    }
    if !diagram.lines.is_empty() {
        out.push_str("\nつながり:\n\n");
        out.push_str(&lines_markdown(&diagram.lines));
    }
}

fn lines_markdown(lines: &[Line]) -> String {
    let mut text = String::new();
    for line in lines {
        match &line.text {
            Some(on) => {
                let _ = writeln!(text, "- {}: {}", item(&line.line), item(on));
            }
            None => {
                let _ = writeln!(text, "- {}", item(&line.line));
            }
        }
    }
    text
}

/// `text` as a paragraph: a line break in it is a hard break.
fn paragraph(text: &str) -> String {
    text.trim_end()
        .lines()
        .map(|line| inline(line.trim_end()))
        .collect::<Vec<_>>()
        .join("\\\n")
}

/// `text` as the text of a list item, on one line.
fn item(text: &str) -> String {
    text.lines()
        .map(|line| inline(line.trim()))
        .collect::<Vec<_>>()
        .join("<br>")
}

/// `text` as the text of a table cell, on one line.
fn cell(text: &str) -> String {
    item(text).replace('|', "\\|")
}

/// A value as the text of a table cell: a formula as code.
fn held(held: &Held) -> String {
    let text = held.text();
    if held.formula {
        code(&text).replace('|', "\\|")
    } else {
        cell(&text)
    }
}

/// `text` as a code span, fenced by more backticks than it holds in a row.
fn code(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    let text = text.replace('\n', " ");
    if text.starts_with('`') || text.ends_with('`') {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

/// `text` as a fenced block, kept as it is.
fn fenced(text: &str) -> String {
    let mut longest = 2;
    for line in text.lines() {
        let run = line.trim_start().chars().take_while(|c| *c == '`').count();
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    format!("{fence}text\n{}\n{fence}\n", text.trim_end_matches('\n'))
}

/// A link destination: `path` with the characters a destination ends at
/// or that are not written in a URL escaped.
fn link(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push('/'),
            c => out.push(c),
        }
    }
    out
}

/// One line of `text` with what Markdown would read as markup escaped: the
/// characters of emphasis, code, links and HTML wherever they stand, and a
/// heading, quote, list or rule the line would start.
fn inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    let chars: Vec<char> = line.chars().collect();
    let content = chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0);
    for (i, &c) in chars.iter().enumerate() {
        let before = i.checked_sub(1).map(|j| chars[j]);
        let after = chars.get(i + 1).copied();
        let escape = match c {
            '\\' | '`' | '*' | '[' | ']' | '<' => true,
            // An underscore within a word starts no emphasis.
            '_' => {
                !(before.is_some_and(char::is_alphanumeric)
                    && after.is_some_and(char::is_alphanumeric))
            }
            '&' => after.is_some_and(|a| a == '#' || a.is_ascii_alphabetic()),
            '#' | '>' => i == content,
            '-' | '+' | '=' => {
                i == content && after.is_none_or(|a| a == ' ' || a == c || a == '\t')
            }
            '.' | ')' => {
                // A number before it starts an ordered list.
                i > content
                    && chars[content..i].iter().all(char::is_ascii_digit)
                    && after.is_none_or(|a| a == ' ' || a == '\t')
            }
            '~' => after == Some('~') || before == Some('~'),
            _ => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{Checkbox, Page, page};
    use super::*;
    use crate::document_body::Content;
    use serde_json::{Value, json};

    fn document(elements: Value) -> Document {
        let content = Content::from_value(json!({"elements":elements})).unwrap();
        Document {
            id: "d.xlsx".into(),
            source: "docs/d.xlsx".into(),
            pages: vec![page("受注".into(), false, content).unwrap()],
            date1904: false,
        }
    }

    #[test]
    fn markup_in_text_is_escaped_where_markdown_would_read_it() {
        assert_eq!(
            inline("# 1. a*b_c snake_case <b> [x]"),
            "\\# 1. a\\*b_c snake_case \\<b> \\[x\\]"
        );
        assert_eq!(inline("1. 概要"), "1\\. 概要");
        assert_eq!(inline("- 項目"), "\\- 項目");
        assert_eq!(inline("-5 & 3 &amp;"), "-5 & 3 \\&amp;");
        assert_eq!(cell("a|b\nc"), "a\\|b<br>c");
        assert_eq!(code("=A1&\"`\""), "``=A1&\"`\"``");
        assert_eq!(link("../a b/(1).png"), "../a%20b/%281%29.png");
    }

    #[test]
    fn a_page_is_written_in_the_order_of_its_elements() {
        let text = markdown(
            &document(json!([
                {"text":"見出し\n2行目"},
                {"table":{"title":"明細","notes":["単位: 円"],"columns":{"A":"区分","B":"商品","C":"金額"},"rows":[
                    {"A":"A","children":[{"B":"x|y","C":{"value":"=B2*C2","formula":true}},{"B":"z=","C":3},{"B":"=z","C":{"value":0.5,"format":"0%","shown":"50%"}}]}]}},
                {"blank":null},
                {"formula":"=SUM(A1:A2)"},
                {"drawing":null},
                {"checkbox":{"text":"済","checked":true,"linked_cell":"B1"}},
                {"checkbox":{"text":"未","checked":false}},
                {"table":{"rows":[{"A":"名前","B":"値"}]}}
            ])),
            None,
        );
        assert_eq!(
            text,
            "# d.xlsx\n\n見出し\\\n2行目\n\n**明細**\n\n| 区分 | 商品 | 金額 |\n|---|---|---|\n| A | x\\|y | `=B2*C2` |\n| A | z= | 3 |\n| A | =z | 50% |\n\n> 単位: 円\n\n`=SUM(A1:A2)`\n\n- [x] 済（リンク先 B1）\n- [ ] 未\n\n|  |  |\n|---|---|\n| 名前 | 値 |\n"
        );
    }

    #[test]
    fn pictures_diagrams_and_changes_are_written_as_read() {
        let mut document = document(json!([
            {"image":{"asset":"assets/image 1.png","kind":"screen","text":"保存\tキャンセル",
                "lines":["A → B",{"line":"B → C","text":"承認"}]}},
            {"diagram":{"shapes":[{"id":"s1","shape":"四角形","text":"外"},
                {"id":"s2","shape":"楕円","in":"s1","text":["内","側"]},{"id":"s3","shape":"線"}],
                "lines":["外 → 内"]}}
        ]));
        document.pages.push(Page {
            label: "保持".into(),
            hidden: true,
            blocks: vec![Block::Checkbox(Checkbox {
                text: "c".into(),
                checked: None,
                linked_cell: None,
            })],
        });
        let changes = [Change {
            place: "受注 A2".into(),
            value: "新".into(),
            note: "原本: 旧".into(),
        }];
        let text = markdown(
            &document,
            Some(&Options {
                records: Some("../documents/d.xlsx"),
                changes: &changes,
            }),
        );
        assert_eq!(
            text,
            "# d.xlsx\n\n## 受注\n\n![画面](../documents/d.xlsx/assets/image%201.png)\n\n```text\n保存\tキャンセル\n```\n\n- A → B\n- B → C: 承認\n\n**図形のまとまり**\n\n- 外（四角形）\n  - 内<br>側（楕円）\n- （線 s3）\n\nつながり:\n\n- 外 → 内\n\n## 保持（非表示）\n\n- [ ] c（状態は未確定）\n\n## 内容の変更\n\n| 場所 | 内容の値 | 原本との違い |\n|---|---|---|\n| 受注 A2 | 新 | 原本: 旧 |\n"
        );
    }
}
