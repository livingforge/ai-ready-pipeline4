//! The text read of a picture by its lines and the cells of each line, and
//! the tables among them, as a content page writes them and as an edit
//! names their cells: of a text the import read, as its layout arranges it;
//! of a text a reader corrected, as its tabs and lines part it.
use super::*;

/// The text of a picture: its lines, each the texts of its cells from the
/// left, and its tables, each the lines it holds.
#[derive(Debug, PartialEq)]
pub(crate) struct Lines {
    pub(crate) lines: Vec<Vec<String>>,
    pub(crate) tables: Vec<std::ops::Range<usize>>,
}

/// The tables of the lines `lines` of a text whose tabs part the cells of
/// a line: lines with tabs that follow one another, two or more. A line
/// with tabs alone, such as two labels beside each other, is no table.
pub(crate) fn tab_tables<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<std::ops::Range<usize>> {
    let mut tables = vec![];
    let mut start = None;
    let mut count = 0;
    for (index, line) in lines.enumerate() {
        count = index + 1;
        match (line.contains('\t'), start) {
            (true, None) => start = Some(index),
            (false, Some(from)) => {
                if index - from >= 2 {
                    tables.push(from..index);
                }
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start
        && count - from >= 2
    {
        tables.push(from..count);
    }
    tables
}

impl Lines {
    /// The lines of `text`, a text a reader corrected, each row of a table
    /// filled to the widest with empty cells.
    pub(crate) fn of_text(text: &str) -> Self {
        let mut lines: Vec<Vec<String>> = text
            .lines()
            .map(|line| line.split('\t').map(str::to_owned).collect())
            .collect();
        let tables = tab_tables(text.lines());
        for table in &tables {
            let width = lines[table.clone()].iter().map(Vec::len).max().unwrap_or(0);
            for line in &mut lines[table.clone()] {
                line.resize(width, String::new());
            }
        }
        Self { lines, tables }
    }

    /// The lines of the OCR layout `layout` of an asset, with its tables:
    /// a row of a table has a cell for each of its columns, a cell a merge
    /// covers empty, and a cell of several lines is written on one. None
    /// for a layout without tables, or whose tables share a row.
    pub(crate) fn of_layout(layout: &Value) -> Option<Self> {
        let area = |range: &str| -> Option<(u32, u32, u32, u32)> {
            let (from, to) = range.split_once(':').unwrap_or((range, range));
            let (left, top) = crate::excel::coordinate(from).ok()?;
            let (right, bottom) = crate::excel::coordinate(to).ok()?;
            Some((left, top, right, bottom))
        };
        let mut areas: Vec<(u32, u32, u32, u32)> = layout["tables"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|table| area(table["range"].as_str()?))
            .collect();
        if areas.is_empty() {
            return None;
        }
        areas.sort_by_key(|&(_, top, _, _)| top);
        if areas.windows(2).any(|pair| pair[1].1 <= pair[0].3) {
            return None;
        }
        let mut cells: BTreeMap<(u32, u32), String> = BTreeMap::new();
        for cell in layout["cells"].as_array().into_iter().flatten() {
            if let (Some(address), Some(text)) = (cell["address"].as_str(), cell["text"].as_str())
                && let Ok((column, row)) = crate::excel::coordinate(address)
            {
                cells.insert(
                    (row, column),
                    text.split_whitespace().collect::<Vec<_>>().join(" "),
                );
            }
        }
        let last = cells
            .keys()
            .map(|(row, _)| *row)
            .chain(areas.iter().map(|area| area.3))
            .max()?;
        let mut lines = vec![];
        let mut tables = vec![];
        let mut row = 1;
        while row <= last {
            if let Some(&(left, top, right, bottom)) = areas.iter().find(|area| area.1 == row) {
                let start = lines.len();
                for row in top..=bottom {
                    lines.push(
                        (left..=right)
                            .map(|column| cells.get(&(row, column)).cloned().unwrap_or_default())
                            .collect(),
                    );
                }
                tables.push(start..lines.len());
                row = bottom + 1;
                continue;
            }
            let line: Vec<String> = cells
                .range((row, 0)..=(row, u32::MAX))
                .map(|(_, text)| text.clone())
                .collect();
            if !line.is_empty() {
                lines.push(line);
            }
            row += 1;
        }
        Some(Self { lines, tables })
    }

    /// The text of the lines: a line on a line, its cells parted by tabs.
    pub(crate) fn text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.join("\t"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The asset of `extraction` the visual `visual` reads: the picture its
/// first source is or shows.
pub(crate) fn asset<'a>(extraction: &'a Extraction, visual: &Value) -> Option<&'a Value> {
    let pointer = visual["sources"][0].as_str()?;
    let source = extraction.pointer(pointer)?;
    if pointer.starts_with("/assets/") {
        return Some(source);
    }
    let path = source["image"]["asset"].as_str()?;
    extraction["assets"]
        .as_array()?
        .iter()
        .find(|asset| asset["path"] == path)
}

/// The lines of the text the visual `visual` of `extraction` holds, as an
/// edit names the cells of their tables: as the import's layout arranges
/// them while the text is the import's, else as its tabs and lines part it.
pub(crate) fn lines(extraction: &Extraction, visual: &Value) -> Lines {
    let held = visual["ocr"]["text"].as_str().unwrap_or("");
    asset(extraction, visual)
        .filter(|asset| asset["ocr"]["text"] == held)
        .and_then(|asset| Lines::of_layout(&asset["ocr"]["layout"]))
        .unwrap_or_else(|| Lines::of_text(held))
}

/// Gives the visual `visual` of `extraction` the text of its picture with
/// the cells `patch` names changed: each cell by its table (from 1) and its
/// address within the table (A1 its first cell), with the record of who
/// looked at the picture, the evidence and the reason `patch` gives.
pub(super) fn patch(extraction: &Extraction, visual: &mut Value, patch: &Value) -> Result<()> {
    let id = string(&visual["id"])?.to_owned();
    ensure!(
        visual["kind"] == "image",
        "visual {id} is no picture; only the text of a picture has cells"
    );
    ensure!(
        visual["ocr"]["status"] == "available",
        "visual {id} has no text read; give its text by upserting the visual"
    );
    let mut lines = lines(extraction, visual);
    for cell in array(&patch["cells"])? {
        let table = cell["table"].as_u64().unwrap_or(1) as usize;
        let address = string(&cell["address"])?;
        let text = string(&cell["text"])?;
        ensure!(
            !text.contains(['\t', '\n', '\r']),
            "the text of a cell of visual {id} must be on one line without tabs"
        );
        let rows = lines.tables.get(table.wrapping_sub(1)).cloned().with_context(|| {
            format!(
                "visual {id} has no table {table}; it has {} (a table is the lines with tabs that follow one another, two or more)",
                lines.tables.len()
            )
        })?;
        let (column, row) = crate::excel::coordinate(address)?;
        let (height, width) = (rows.len(), lines.lines[rows.start].len());
        let place = rows
            .clone()
            .nth(row as usize - 1)
            .and_then(|line| lines.lines[line].get_mut(column as usize - 1))
            .with_context(|| {
                format!(
                    "table {table} of visual {id} has no cell at {address}; it has {} rows and {} columns. Change its rows and columns by upserting the visual with its whole text",
                    height,
                    width
                )
            })?;
        *place = text.to_owned();
    }
    visual["ocr"]["text"] = json!(lines.text());
    visual["ocr"]["reason"] = patch["reason"].clone();
    visual["ocr"]["llm_correction"] = patch["llm_correction"].clone();
    let mut evidence = visual["evidence"].as_array().cloned().unwrap_or_default();
    for given in array(&patch["evidence"])? {
        if !evidence.contains(given) {
            evidence.push(given.clone());
        }
    }
    visual["evidence"] = json!(evidence);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_corrected_text_has_the_tables_its_tabs_and_lines_part() {
        let lines = Lines::of_text("表題\nNo\t名前\t金額\n1\t画面\n注記\n受付\t審査");
        assert_eq!(lines.tables, vec![1..3]);
        assert_eq!(lines.lines[2], ["1", "画面", ""]);
        assert_eq!(lines.lines[4], ["受付", "審査"]);
        assert_eq!(
            lines.text(),
            "表題\nNo\t名前\t金額\n1\t画面\t\n注記\n受付\t審査"
        );
    }

    #[test]
    fn a_layout_gives_its_tables_whole_rows_and_a_patch_changes_one_cell() {
        let extraction =
            crate::extraction::sample(json!({"source":{"path":"docs/input.xlsx","sha256":"s"},
            "assets":[{"path":"image-001.png","sha256":"a",
                "ocr":{"status":"available","text":"表\nNo\t名前\n1\t画田\n合計\t","reason":"OCR",
                    "layout":{"size":[10,10],"merges":["A4:B4"],
                        "cells":[{"address":"A1","text":"表","box":[0,0,1,1]},
                            {"address":"A2","text":"No","box":[0,0,1,1]},
                            {"address":"B2","text":"名前","box":[0,0,1,1]},
                            {"address":"A3","text":"1","box":[0,0,1,1]},
                            {"address":"B3","text":"画田","box":[0,0,1,1]},
                            {"address":"A4","text":"合計","box":[0,0,1,1]}],
                        "tables":[{"name":"table-1","range":"A2:B4","totals_rows":0}],
                        "regions":[]}}}],
            "sheets":[{"name":"S","merges":[],"cells":[],"drawings":[
                {"id":"d#1","kind":"picture","image":{"asset":"image-001.png","sha256":"a"}}]}]}));
        let mut visual = json!({"id":"image-0-0","kind":"image","sources":["/sheets/0/drawings/0"],
            "evidence":[],"ocr":{"status":"available","text":"表\nNo\t名前\n1\t画田\n合計\t","reason":"OCR"}});
        let request = json!({"id":"image-0-0","cells":[{"address":"B2","text":"画面"}],
            "llm_correction":{"actor":"reader","user_instruction":"check the picture"},
            "evidence":["/sheets/0/drawings/0"],"reason":"画田 is 画面 in the picture"});
        patch(&extraction, &mut visual, &request).unwrap();
        assert_eq!(visual["ocr"]["text"], "表\nNo\t名前\n1\t画面\n合計\t");
        assert_eq!(visual["ocr"]["llm_correction"]["actor"], "reader");
        assert_eq!(visual["evidence"], json!(["/sheets/0/drawings/0"]));
        // Corrected, the text has the same table by its tabs.
        assert_eq!(lines(&extraction, &visual).tables, vec![1..4]);
        let outside = json!({"id":"image-0-0","cells":[{"address":"C1","text":"x"}],
            "llm_correction":{"actor":"reader","user_instruction":"check"},
            "evidence":["/sheets/0/drawings/0"],"reason":"r"});
        let error = patch(&extraction, &mut visual, &outside)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no cell at C1"), "{error}");
    }
}
