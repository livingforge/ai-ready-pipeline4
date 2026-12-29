//! Where the hits of a search lie, one line a hit, for an agent that looks
//! over many of them before it reads any.
//!
//! The hits are listed under the document and the sheet they lie in, so that
//! each name is written once. Files made from one form hold the same line at
//! the same address: a line several files of a folder share is listed once,
//! under all their names, where that is the shorter.
//!
//! A document is named by its whole ID, to be given to the next command as it
//! is: with the folders apart, agents gave the file's name alone.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::analyzer::{Asked, Spelled, telling_words};

/// Characters of a cell's text a line shows, around what the query found.
const EXCERPT_CHARS: usize = 50;
/// Characters of the text that names a row, before the cell found in it.
const ROW_NAME_CHARS: usize = 16;
/// Between names listed together: Windows allows no such character in one.
const BETWEEN_NAMES: &str = " | ";

/// Where a hit lies that is on no sheet: a picture of a Word document.
const NO_SHEET: &str = "(document)";

/// A page of places.
pub struct Places {
    /// The lines, by document ID and sheet. The files that share the lines
    /// follow the ID of the first of them, by their names in its folder.
    pub places: Value,
    /// The hits the page holds, from the first given.
    pub returned: usize,
    /// The most bytes the places take, with what their documents add beside
    /// them.
    pub bytes: usize,
}

/// A term of the query: the words that hold it, itself and its synonyms, and
/// of each the words it is made of.
struct Term {
    whole: Vec<Spelled>,
    apart: Vec<Vec<Spelled>>,
}

impl Term {
    fn new(alternatives: &[String]) -> Self {
        let spelled = |words: Vec<String>| words.iter().map(|word| Spelled::new(word)).collect();
        Self {
            whole: spelled(alternatives.to_vec()),
            apart: alternatives
                .iter()
                .map(|term| spelled(telling_words(term)))
                .collect(),
        }
    }

    /// The first of `cells` that holds the term, one of those `shown` before
    /// any other, or, where `apart`, the cells that hold the words of it.
    fn cells(&self, cells: &[Asked], shown: &[usize], apart: bool) -> Vec<usize> {
        let holds = |at: &usize| self.whole.iter().any(|word| cells[*at].holds(word));
        let whole = shown.iter().copied().chain(0..cells.len()).find(holds);
        if let Some(at) = whole {
            return vec![at];
        }
        let found = |words: &Vec<Spelled>| -> Option<Vec<usize>> {
            words
                .iter()
                .map(|word| cells.iter().position(|cell| cell.holds(word)))
                .collect()
        };
        self.apart
            .iter()
            .filter(|words| apart && !words.is_empty())
            .find_map(found)
            .unwrap_or_default()
    }
}

/// One hit: the sheet it lies on, the address of the first cell shown, and
/// what follows it on the line.
struct Place {
    folder: String,
    file: String,
    sheet: String,
    address: String,
    /// The line of a text original the cell begins at.
    line: Option<u64>,
    said: String,
    /// Whether the line shows one cell: only such lines join their addresses.
    one_cell: bool,
}

/// The places of as many of `items`, hits as the search found them, as fit in
/// `budget` bytes, and of one at least. `terms` are the terms of the query,
/// normalized, each with its synonyms; without any, what the first cell says
/// is shown. `beside` gives the bytes the document of a hit adds to the reply
/// beside the places, asked once for each document.
pub fn places(
    items: &[Value],
    terms: &[Vec<String>],
    budget: usize,
    beside: impl Fn(&Value) -> usize,
) -> Places {
    let terms: Vec<Term> = terms.iter().map(|term| Term::new(term)).collect();
    let mut used = 0;
    let mut names = std::collections::HashSet::new();
    let mut found = Vec::new();
    for item in items {
        let place = place(item, &terms);
        // As if no other hit shared the line: sharing only shortens.
        let mut size = json!(place.said).to_string().len()
            + place.address.len()
            + place.line.map_or(0, |line| line_note(&[line]).len())
            + 4;
        let document = format!("{}{}", place.folder, place.file);
        if !names.contains(&document) {
            size += beside(item);
        }
        let sheet = format!("{document}\n{}", place.sheet);
        for (name, bytes) in [
            (document.clone(), document.len()),
            (sheet, place.sheet.len()),
        ] {
            if names.insert(name) {
                size += bytes + 6;
            }
        }
        if !found.is_empty() && used + size > budget {
            break;
        }
        used += size;
        found.push(place);
    }
    Places {
        returned: found.len(),
        places: listed(found),
        bytes: used,
    }
}

/// The lines by document and sheet.
fn listed(found: Vec<Place>) -> Value {
    // The lines of a file: a text found in several cells of a sheet is one
    // line with their addresses, as --cell of extraction-read takes them,
    // before anything else.
    struct Line {
        folder: String,
        file: String,
        sheet: String,
        addresses: String,
        starts: Vec<u64>,
        said: String,
    }
    let mut lines: Vec<Line> = Vec::new();
    let mut same = HashMap::new();
    for place in found {
        let key = (
            place.folder.clone(),
            place.file.clone(),
            place.sheet.clone(),
            place.said.clone(),
        );
        if place.one_cell && !place.address.is_empty() {
            if let Some(&at) = same.get(&key) {
                let line: &mut Line = &mut lines[at];
                line.addresses.push(',');
                line.addresses.push_str(&place.address);
                line.starts.extend(place.line);
                continue;
            }
            same.insert(key, lines.len());
        }
        lines.push(Line {
            folder: place.folder,
            file: place.file,
            sheet: place.sheet,
            addresses: place.address,
            starts: place.line.into_iter().collect(),
            said: place.said,
        });
    }
    // The files of a folder that hold each line.
    let mut texts: Vec<(String, String, String, Vec<String>)> = Vec::new();
    let mut index = HashMap::new();
    for line in lines {
        let text = [
            format!("{}{}", line.addresses, line_note(&line.starts)),
            line.said,
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        let at = *index
            .entry((line.folder.clone(), line.sheet.clone(), text.clone()))
            .or_insert_with(|| {
                texts.push((line.folder, line.sheet, text, vec![]));
                texts.len() - 1
            });
        if !texts[at].3.contains(&line.file) {
            texts[at].3.push(line.file);
        }
    }
    // The lines the same files of a folder hold, each with its sheet.
    struct Group {
        folder: String,
        files: Vec<String>,
        texts: Vec<(String, String)>,
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut index = HashMap::new();
    for (folder, sheet, text, mut files) in texts {
        files.sort_unstable();
        let at = *index
            .entry((folder.clone(), files.clone()))
            .or_insert_with(|| {
                groups.push(Group {
                    folder,
                    files,
                    texts: vec![],
                });
                groups.len() - 1
            });
        groups[at].texts.push((sheet, text));
    }
    let mut documents = Map::new();
    let mut add = |document: String, sheet: &str, text: &str| {
        documents
            .entry(document)
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .expect("lines by sheet")
            .entry(sheet)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .expect("lines")
            .push(json!(text));
    };
    for Group {
        folder,
        files,
        texts,
    } in groups
    {
        let names: usize = files.iter().map(|f| f.len() + BETWEEN_NAMES.len()).sum();
        let shown: usize = texts.iter().map(|(_, text)| text.len() + 3).sum();
        let sheets: std::collections::HashSet<&String> = texts.iter().map(|(s, _)| s).collect();
        let sheets: usize = sheets.iter().map(|sheet| sheet.len() + 6).sum();
        if names + sheets + shown < files.len() * shown {
            let names = format!("{folder}{}", files.join(BETWEEN_NAMES));
            for (sheet, text) in &texts {
                add(names.clone(), sheet, text);
            }
        } else {
            for file in &files {
                for (sheet, text) in &texts {
                    add(format!("{folder}{file}"), sheet, text);
                }
            }
        }
    }
    Value::Object(documents)
}

/// The lines of a text original after the addresses that begin at them.
fn line_note(lines: &[u64]) -> String {
    let listed: Vec<String> = lines.iter().map(u64::to_string).collect();
    match lines.len() {
        0 => String::new(),
        1 => format!(" (line {})", listed[0]),
        _ => format!(" (lines {})", listed.join(", ")),
    }
}

fn place(item: &Value, terms: &[Term]) -> Place {
    let id = item["document_id"].as_str().unwrap_or_default();
    let (folder, file) = id.split_at(id.rfind('/').map_or(0, |at| at + 1));
    let none = vec![];
    let sources = item["sources"].as_array().unwrap_or(&none);
    let text = |source: &Value| source["text"].as_str().unwrap_or_default().to_owned();
    let bodies: Vec<Asked> = sources.iter().map(|s| Asked::new(&text(s))).collect();
    // Found by names alone, no cell need hold what was asked for.
    let by_name = ["heading_only", "folder_only"]
        .iter()
        .any(|key| item.get(key).is_some());
    // The first cell that holds each term, or the cells in a format asked for.
    let mut cells: Vec<usize> = Vec::new();
    for term in terms {
        let found = term.cells(&bodies, &cells, !by_name);
        cells.extend(found);
    }
    if cells.is_empty()
        && let Some(formatted) = item["formatted"].as_array()
    {
        cells.extend(
            formatted
                .iter()
                .take(3)
                .filter_map(|f| sources.iter().position(|s| s["pointer"] == f["pointer"])),
        );
    }
    let in_body = !cells.is_empty();
    let lettered = sources
        .iter()
        .position(|source| text(source).chars().any(char::is_alphabetic));
    // The row as a whole holds what was asked for, in no cell that is told.
    let untold = !in_body && !by_name && !terms.is_empty() && !sources.is_empty();
    if cells.is_empty() {
        cells.extend(lettered.or((!sources.is_empty()).then_some(0)));
    }
    cells.sort_unstable();
    cells.dedup();
    // A word found in the name of a rule says nothing of the rule: the longest
    // text after it in the row is shown too, where the line has room.
    let length = |at: usize| text(&sources[at]).chars().count();
    let shown: usize = cells.iter().map(|&at| length(at)).sum();
    if in_body
        && item.get("table").is_some()
        && shown <= ROW_NAME_CHARS
        && let Some(last) = cells.last()
        && let Some(longest) =
            (last + 1..sources.len()).max_by_key(|&at| (length(at), sources.len() - at))
        && length(longest) > ROW_NAME_CHARS
    {
        cells.push(longest);
    }
    let address = |at: usize| {
        // A text of no cell is told by what holds it.
        match sources[at]["address"].as_str().unwrap_or_default() {
            "" if item["kind"] == "ocr" => "(picture)".to_owned(),
            "" => "(drawing)".to_owned(),
            address => address.to_owned(),
        }
    };
    let line = |at: usize| sources[at]["position"]["line_start"].as_u64();
    let mut said = String::new();
    if let Some(first) = lettered
        && item.get("table").is_some()
        && in_body
        && !cells.contains(&first)
    {
        said.push_str(&excerpt(&text(&sources[first]), &[], ROW_NAME_CHARS));
        said.push_str(": ");
    }
    for (n, &at) in cells.iter().enumerate() {
        if n > 0 {
            said.push_str(" | ");
            said.push_str(&address(at));
            said.push_str(&line_note(&line(at).into_iter().collect::<Vec<_>>()));
            said.push(' ');
        }
        said.push_str(&excerpt(&text(&sources[at]), terms, EXCERPT_CHARS));
    }
    if untold {
        said.push_str(" (in the row, the cell not told)");
    }
    if let Some(hits) = item["heading_only"]["group_hits"].as_u64() {
        said.push_str(&format!(" (in the headings only, {hits} alike)"));
    }
    if let Some(passages) = item["folder_only"]["passages"].as_u64() {
        said.push_str(&format!(
            " (in the folder's name only, {passages} passages)"
        ));
    }
    Place {
        folder: folder.to_owned(),
        file: file.to_owned(),
        sheet: sources
            .first()
            .and_then(|s| s["sheet"].as_str())
            .filter(|sheet| !sheet.is_empty())
            .unwrap_or(NO_SHEET)
            .to_owned(),
        address: cells.first().map_or_else(String::new, |&at| address(at)),
        line: cells.first().and_then(|&at| line(at)),
        said,
        one_cell: cells.len() == 1,
    }
}

/// At most `width` characters of `text` on one line, around the first of
/// `terms` it holds, with an ellipsis where it was cut.
fn excerpt(text: &str, terms: &[Term], width: usize) -> String {
    let text: Vec<char> = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .collect();
    if text.len() <= width {
        return text.into_iter().collect();
    }
    // Where a word begins: its length before the end of the shortest start
    // of the text that holds it. Asked of whole starts, halving, as what a
    // character is folded to depends on those around it.
    let begins = |word: &Spelled| {
        let holds = |end: usize| Asked::new(&text[..end].iter().collect::<String>()).holds(word);
        if !holds(text.len()) {
            return None;
        }
        let (mut without, mut with) = (0, text.len());
        while with - without > 1 {
            let middle = (without + with) / 2;
            if holds(middle) {
                with = middle;
            } else {
                without = middle;
            }
        }
        Some(with.saturating_sub(word.chars()))
    };
    let found = |words: &mut dyn Iterator<Item = &Spelled>| words.filter_map(begins).min();
    let found = found(&mut terms.iter().flat_map(|term| &term.whole))
        .or_else(|| found(&mut terms.iter().flat_map(|term| term.apart.iter().flatten())))
        .unwrap_or(0);
    let start = found.saturating_sub(width / 3).min(text.len() - width);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&text[start..start + width]);
    if start + width < text.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::analyzer::normalize;
    use super::*;

    fn hit(document: &str, sheet: &str, cells: &[(&str, &str)]) -> Value {
        let sources: Vec<Value> = cells
            .iter()
            .map(|(address, text)| json!({"sheet":sheet,"address":address,"text":text,"pointer":address,"position":null}))
            .collect();
        json!({"document_id":document,"table":{},"sources":sources})
    }

    fn terms(words: &[&str]) -> Vec<Vec<String>> {
        words.iter().map(|word| vec![normalize(word)]).collect()
    }

    #[test]
    fn hits_are_listed_by_document_and_sheet() {
        let hits = [
            hit(
                "受注/設計.xlsx",
                "取消",
                &[("B4", "期限"), ("C4", "取消は翌営業日まで")],
            ),
            hit("受注/設計.xlsx", "取消", &[("B9", "取消")]),
            hit("一覧.xlsx", "表紙", &[("A1", "取消")]),
        ];
        let page = places(&hits, &terms(&["取消"]), 10_000, |_| 0);
        assert_eq!(page.returned, 3);
        assert_eq!(
            page.places,
            json!({
                "受注/設計.xlsx": {"取消": ["C4 期限: 取消は翌営業日まで", "B9 取消"]},
                "一覧.xlsx": {"表紙": ["A1 取消"]},
            })
        );
    }

    #[test]
    fn a_line_files_of_one_folder_share_is_listed_once() {
        let line = "取消は出荷指示を出すより前に限る。出した後は赤伝票で処理する";
        let mut hits: Vec<Value> = ["a.xlsx", "c.xlsx", "b.xlsx"]
            .map(|file| hit(&format!("仕様/{file}"), "条件", &[("B4", line)]))
            .into();
        hits.push(hit("仕様/b.xlsx", "条件", &[("B9", "取消の理由")]));
        // The same line in another folder is told apart.
        hits.push(hit("旧/a.xlsx", "条件", &[("B4", line)]));
        let page = places(&hits, &terms(&["取消"]), 10_000, |_| 0);
        assert_eq!(
            page.places,
            json!({
                "仕様/a.xlsx | b.xlsx | c.xlsx": {"条件": [format!("B4 {line}")]},
                "仕様/b.xlsx": {"条件": ["B9 取消の理由"]},
                "旧/a.xlsx": {"条件": [format!("B4 {line}")]},
            })
        );
        assert!(response_bytes(&page.places) <= page.bytes + 2);
    }

    #[test]
    fn a_word_found_in_a_name_is_shown_with_what_the_row_says_of_it() {
        let rule = "受注の取消は受注日の翌営業日までとする。";
        let row = [
            ("B4", "3"),
            ("C4", "取消の期限"),
            ("D4", "必須"),
            ("E4", rule),
        ];
        let line = |row: &[(&str, &str)], word: &str| {
            let page = places(
                &[hit("a.xlsx", "規則", row)],
                &terms(&[word]),
                10_000,
                |_| 0,
            );
            page.places["a.xlsx"]["規則"][0]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(line(&row, "期限"), format!("C4 取消の期限 | E4 {rule}"));
        // What was found says it itself, or nothing after it is a sentence.
        assert_eq!(line(&row, "翌営業日"), format!("E4 取消の期限: {rule}"));
        assert_eq!(line(&row[..3], "期限"), "C4 取消の期限");
    }

    #[test]
    fn short_lines_are_left_under_each_file() {
        // Listing two long names again would take more than the line does.
        let hits = ["受注管理_画面仕様書.xlsx", "在庫管理_画面仕様書.xlsx"]
            .map(|file| hit(file, "表紙", &[("B4", "取消")]));
        let page = places(&hits, &terms(&["取消"]), 10_000, |_| 0);
        assert_eq!(page.places.as_object().unwrap().len(), 2);
    }

    #[test]
    fn one_text_in_several_cells_of_a_sheet_joins_their_addresses() {
        let hits = ["D8", "D9"].map(|cell| hit("a.xlsx", "項目", &[(cell, "取消")]));
        let page = places(&hits, &terms(&["取消"]), 10_000, |_| 0);
        assert_eq!(page.places, json!({"a.xlsx": {"項目": ["D8,D9 取消"]}}));
        assert_eq!(page.returned, 2);
    }

    #[test]
    fn a_line_shows_the_text_around_what_was_found() {
        let long = format!("{}ＣＡＮＣＥＬの条件{}", "前".repeat(60), "後".repeat(60));
        let page = places(
            &[hit("a.xlsx", "条件", &[("A1", &long)])],
            &terms(&["cancel"]),
            10_000,
            |_| 0,
        );
        let line = page.places["a.xlsx"]["条件"][0].as_str().unwrap();
        assert!(
            line.starts_with("A1 …前") && line.ends_with("後…"),
            "{line}"
        );
        assert!(line.contains("ＣＡＮＣＥＬの条件"), "{line}");
        assert_eq!(
            line.chars().count(),
            "A1 ……".chars().count() + EXCERPT_CHARS
        );
    }

    #[test]
    fn half_width_kana_with_marks_is_shown_where_it_was_found() {
        let long = format!("ﾊﾞｯｸｱｯﾌﾟ{}ｶﾞｲﾄﾞﾗｲﾝの決まり{}", "前".repeat(60), "後".repeat(60));
        let line = only(&[("C3", &long)], &["ガイドライン"]);
        assert!(line.contains("ｶﾞｲﾄﾞﾗｲﾝの決まり"), "{line}");
    }

    /// The line of one row of `cells` found by `words`.
    fn only(cells: &[(&str, &str)], words: &[&str]) -> String {
        let page = places(&[hit("a.xlsx", "表", cells)], &terms(words), 10_000, |_| 0);
        page.places["a.xlsx"]["表"][0].as_str().unwrap().to_owned()
    }

    #[test]
    fn a_cell_is_found_in_another_spelling() {
        for (text, word) in [
            ("取り消しできる", "取消"),
            ("取消できる", "取り消し"),
            ("EQ-0401 を使う", "EQ0401"),
            ("EQ0401 を使う", "EQ-0401"),
            ("保存は3ヶ月とする", "3か月"),
            ("プリンターを使う", "プリンタ"),
        ] {
            let line = only(&[("A2", "1"), ("B2", "甲の規則"), ("D2", text)], &[word]);
            assert_eq!(line, format!("D2 甲の規則: {text}"), "{word}");
            let long = format!("{}{text}{}", "前".repeat(60), "後".repeat(60));
            let line = only(&[("D2", &long)], &[word]);
            assert!(line.contains(text), "{word}: {line}");
        }
        // A cell that holds both terms is the one shown.
        let both = [("B2", "期限"), ("C2", "取消の期限")];
        assert_eq!(only(&both, &["取消", "期限"]), "C2 期限: 取消の期限");
        // The words of a term lie apart, or in no cell that is told.
        let row = [("B2", "受注の登録"), ("C2", "取消は不可")];
        assert_eq!(only(&row, &["受注取消"]), "B2 受注の登録 | C2 取消は不可");
        assert_eq!(
            only(&row, &["出荷"]),
            "B2 受注の登録 (in the row, the cell not told)"
        );
        // Nothing was asked of the text: what is alike in meaning.
        assert_eq!(only(&row, &[]), "B2 受注の登録");
    }

    #[test]
    fn addresses_come_before_the_lines_and_pictures_have_a_name() {
        let text = |address: &str, line: Value| {
            json!({"document_id":"a.md","kind":"block","sources":[{"sheet":"text",
                "address":address,"text":"同文","position":{"line_start":line}}]})
        };
        let mut picture = text("", Value::Null);
        picture["kind"] = json!("ocr");
        picture["sources"][0]["sheet"] = json!("");
        let page = places(
            &[text("A2", json!(3)), text("A4", json!(7)), picture],
            &terms(&["同文"]),
            10_000,
            |_| 0,
        );
        assert_eq!(
            page.places,
            json!({"a.md": {"text": ["A2,A4 (lines 3, 7) 同文"],
                "(document)": ["(picture) 同文"]}})
        );
    }

    #[test]
    fn what_a_document_adds_beside_the_places_takes_room() {
        let hits: Vec<Value> = (0..40)
            .map(|n| hit(&format!("{}.xlsx", n / 2), "表", &[("B4", "取消")]))
            .collect();
        let page = places(&hits, &terms(&["取消"]), 1000, |_| 400);
        assert_eq!(page.returned, 4);
        assert!(page.bytes <= 1000);
    }

    #[test]
    fn each_term_shows_its_cell_and_a_page_ends_at_its_budget() {
        let row = [("B4", "取消"), ("C4", "x"), ("D4", "出荷の前")];
        let hits: Vec<Value> = (0..40)
            .map(|n| hit(&format!("{n}.xlsx"), "条件", &row))
            .collect();
        let page = places(&hits[..1], &terms(&["取消", "出荷"]), 0, |_| 0);
        assert_eq!(page.places["0.xlsx"]["条件"][0], "B4 取消 | D4 出荷の前");
        let page = places(&hits, &terms(&["取消", "出荷"]), 1000, |_| 0);
        assert!((2..40).contains(&page.returned));
        assert!(page.bytes <= 1000 && response_bytes(&page.places) <= 1002);
    }

    fn response_bytes(value: &Value) -> usize {
        serde_json::to_string(value).unwrap().len()
    }
}
