//! What is read of the visuals of a document, as its content pages write
//! it: the text and the arrangement the import read off each picture (its
//! OCR, tables, shapes and lines, marks, emphasis, chart and controls) with
//! what the structure interpretation changed of them, the interpretation
//! written in place of the machine's reading. A page writes these beside
//! its values for a reader of the page; they are no values of the page, and
//! are changed through the structure interpretation alone.
use super::*;
use crate::document_body::Ordered;
use std::sync::Arc;

/// What is read of one visual.
pub(crate) type Reading = Arc<Ordered<'static>>;

/// The readings of the visuals of a document: of the drawings the structure
/// interpretation reads, by drawing ID; of each picture as the import read
/// it, by the name of its asset, for the drawings showing it that the
/// interpretation does not read; and of the visuals no drawing shows, by the
/// name of the sheet that writes them.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Readings {
    drawings: HashMap<String, Reading>,
    assets: HashMap<String, Reading>,
    pages: HashMap<String, Vec<Reading>>,
}

/// The readings of a page: of the pictures its elements refer to, by their
/// references, and of its visuals no element is written for.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct PageReadings {
    pub(crate) of: HashMap<String, Reading>,
    pub(crate) visuals: Vec<Reading>,
}

impl PageReadings {
    pub(crate) fn is_empty(&self) -> bool {
        self.of.is_empty() && self.visuals.is_empty()
    }
}

fn text(value: impl Into<String>) -> Ordered<'static> {
    Ordered::Text(value.into())
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.trim().is_empty())
}

/// A text on one line, as a label of a line's end shows it.
fn shown(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Readings {
    /// The readings of the visuals of `extraction` under the correction
    /// `journal` of its structure interpretation (null for none).
    pub(crate) fn of(extraction: &Extraction, journal: &Value) -> Result<Self> {
        let assets = extraction["assets"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let corrected = journal["visuals"]
            .as_array()
            .is_some_and(|visuals| !visuals.is_empty());
        if assets.is_empty() && !corrected {
            return Ok(Self::default());
        }
        let mut readings = Self::default();
        // The first asset of each name, as a drawing naming it shows.
        let mut by_path: HashMap<&str, &Value> = HashMap::default();
        for asset in assets {
            if let Some(path) = asset["path"].as_str() {
                by_path.entry(path).or_insert(asset);
            }
        }
        for (path, asset) in &by_path {
            readings
                .assets
                .insert((*path).to_owned(), Arc::new(image(asset, None)));
        }
        let first_sheet = extraction
            .sheets
            .first()
            .and_then(|sheet| sheet["name"].as_str())
            .unwrap_or("");
        // The sheet writing an asset no drawing shows: the first page of a
        // PDF drawing it, the page of an HTML document showing it, else the
        // first sheet.
        let sheet_of = |asset: &Value| -> String {
            if let Some(page) = asset["pages"]
                .as_array()
                .and_then(|pages| pages[0].as_u64())
            {
                let name = format!("page-{page}");
                if extraction.sheets.iter().any(|sheet| sheet["name"] == name) {
                    return name;
                }
            }
            extraction
                .sheets
                .iter()
                .find(|sheet| {
                    sheet["images"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|image| image["asset"].is_string() && image["asset"] == asset["path"])
                })
                .and_then(|sheet| sheet["name"].as_str())
                .unwrap_or(first_sheet)
                .to_owned()
        };
        let visuals = crate::document_structure::replay_visuals(journal, extraction)?;
        let mut read: BTreeSet<usize> = BTreeSet::new();
        for visual in &visuals {
            let Some(pointer) = visual["sources"][0].as_str() else {
                continue;
            };
            if visual["kind"] == "diagram" {
                if let (Some(reading), Some(sheet)) = (diagram(visual), visual["sheet"].as_str()) {
                    readings
                        .pages
                        .entry(sheet.to_owned())
                        .or_default()
                        .push(Arc::new(reading));
                }
                continue;
            }
            if let Some(index) = pointer
                .strip_prefix("/assets/")
                .and_then(|index| index.parse::<usize>().ok())
            {
                let Some(asset) = assets.get(index) else {
                    continue;
                };
                read.insert(index);
                readings
                    .pages
                    .entry(sheet_of(asset))
                    .or_default()
                    .push(Arc::new(Ordered::Map(vec![(
                        "image",
                        image(asset, Some(visual)),
                    )])));
                continue;
            }
            // A sheet an operation adds is not of the original the
            // interpretation reads: its pictures are read as their images
            // are, whether or not the extraction given holds the sheet.
            let added = pointer
                .strip_prefix("/sheets/")
                .and_then(|rest| rest.split('/').next())
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| extraction.sheets.get(index))
                .is_some_and(|sheet| sheet["page"].is_string());
            if added {
                continue;
            }
            let Some(drawing) = extraction.pointer(pointer) else {
                continue;
            };
            let (Some(id), Some(asset)) = (
                drawing["id"].as_str(),
                drawing["image"]["asset"]
                    .as_str()
                    .and_then(|path| by_path.get(path)),
            ) else {
                continue;
            };
            readings
                .drawings
                .insert(id.to_owned(), Arc::new(image(asset, Some(visual))));
        }
        // The pictures of a format whose interpretation reads no visuals
        // that no drawing shows, such as the background of a slide: written
        // where they show text.
        let shown: BTreeSet<&str> = extraction
            .sheets
            .iter()
            .flat_map(|sheet| sheet["drawings"].as_array().into_iter().flatten())
            .filter_map(|drawing| drawing["image"]["asset"].as_str())
            .collect();
        if visuals.is_empty() {
            for asset in assets {
                let Some(path) = asset["path"].as_str() else {
                    continue;
                };
                if !shown.contains(path) && nonempty(&asset["ocr"]["text"]).is_some() {
                    readings
                        .pages
                        .entry(sheet_of(asset))
                        .or_default()
                        .push(Arc::new(Ordered::Map(vec![("image", image(asset, None))])));
                }
            }
        }
        Ok(readings)
    }

    /// The readings of the page of the sheet named `sheet` whose elements
    /// refer to the visuals `visuals` of its layout. A picture among
    /// `replaced`, the IDs of the drawings showing another image than the
    /// original's, is read as its new image is, not as the interpretation
    /// read the one it replaces.
    pub(crate) fn page(
        &self,
        sheet: &str,
        visuals: &Value,
        replaced: &BTreeSet<&str>,
    ) -> PageReadings {
        let mut page = PageReadings::default();
        if self.drawings.is_empty()
            && self.assets.is_empty()
            && self.pages.is_empty()
            && replaced.is_empty()
        {
            return page;
        }
        for (reference, visual) in visuals.as_object().into_iter().flatten() {
            if visual["kind"] != "image" {
                continue;
            }
            let reading = visual["drawing_id"]
                .as_str()
                .filter(|id| !replaced.contains(id))
                .and_then(|id| self.drawings.get(id))
                .or_else(|| {
                    visual["asset"]
                        .as_str()
                        .and_then(|asset| asset.strip_prefix("assets/"))
                        .and_then(|path| self.assets.get(path))
                });
            if let Some(reading) = reading {
                page.of.insert(reference.clone(), reading.clone());
            } else if let Some(asset) = visual["asset"].as_str()
                && visual["drawing_id"]
                    .as_str()
                    .is_some_and(|id| replaced.contains(id))
            {
                // An image given to the picture that the import did not
                // read: the page names it.
                page.of.insert(
                    reference.clone(),
                    Arc::new(Ordered::Map(vec![("asset", text(asset))])),
                );
            }
        }
        if let Some(visuals) = self.pages.get(sheet) {
            page.visuals = visuals.clone();
        }
        page
    }
}

/// What is read of the picture `asset` of an extraction, under the visual
/// `visual` of the structure interpretation reading it, if any: what a
/// reader of the page needs to tell what the picture shows, its text and
/// how its parts are joined. The places, colours and kinds of its parts
/// stay with the extraction.
fn image(asset: &Value, visual: Option<&Value>) -> Ordered<'static> {
    let mut members = vec![];
    if let Some(path) = asset["path"].as_str() {
        members.push(("asset", text(format!("assets/{path}"))));
    }
    if let Some(state) = visual.and_then(|visual| visual["state"].as_str()) {
        members.push(("state", text(state)));
    }
    let picture = &asset["picture"];
    if let Some(kind) = picture["kind"].as_str() {
        members.push(("kind", text(kind)));
    }
    // The text the interpretation holds, which a reader may have corrected,
    // else the import's.
    let read = &asset["ocr"];
    let ocr = visual
        .map(|visual| &visual["ocr"])
        .filter(|ocr| ocr["status"] == "available" || ocr["status"] == "unavailable")
        .unwrap_or(read);
    let corrected = ocr["llm_correction"].is_object()
        || (ocr["status"] == "available" && ocr["text"] != read["text"]);
    match ocr["status"].as_str() {
        Some("available") => {
            // The words of a table are written in the table alone: as the
            // import laid them out, or, of a text a reader corrected, as
            // its tabs and lines part them.
            let tables = if corrected {
                tabbed(ocr["text"].as_str().unwrap_or(""))
            } else {
                tables(&read["layout"])
            };
            match tables {
                Some((tables, outside)) => {
                    if !outside.is_empty() {
                        members.push(("text", text(outside)));
                    }
                    members.push(("tables", tables));
                }
                None => members.push(("text", text(ocr["text"].as_str().unwrap_or("")))),
            }
        }
        Some("unavailable") => {
            members.push(("unread", text(ocr["reason"].as_str().unwrap_or(""))));
        }
        _ => {}
    }
    // The relations a reader recorded stand in place of the lines read off
    // the picture.
    if !visual.is_some_and(|visual| visual["graph"].is_object()) {
        let (lines, contains) = lines_and_frames(picture);
        if let Some(lines) = lines {
            members.push(("lines", lines));
        }
        if let Some(contains) = contains {
            members.push(("contains", contains));
        }
    }
    if let Some(marks) = list(&picture["marks"], |mark| {
        let sign = match (mark["kind"].as_str(), mark["checked"] == true) {
            (Some("radio"), true) => "◉",
            (Some("radio"), false) => "○",
            (_, true) => "☑",
            (_, false) => "☐",
        };
        text(format!("{sign} {}", shown(mark["text"].as_str().unwrap_or(""))).trim_end())
    }) {
        members.push(("marks", marks));
    }
    // Text struck through is taken back, which its words do not tell.
    let struck: Vec<_> = picture["emphasis"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["strike"] == true)
        .map(|part| text(part["text"].as_str().unwrap_or("")))
        .collect();
    if !struck.is_empty() {
        members.push(("struck", Ordered::List(struck)));
    }
    if picture["chart"].is_object() {
        members.push(("chart", chart(&picture["chart"])));
    }
    if let Some(visual) = visual {
        interpretation(visual, &mut members);
    }
    Ordered::Map(members)
}

/// The members of `value`, a list, each made by `item`; none for no member.
fn list(value: &Value, item: impl Fn(&Value) -> Ordered<'static>) -> Option<Ordered<'static>> {
    let items = value.as_array().filter(|items| !items.is_empty())?;
    Some(Ordered::List(items.iter().map(item).collect()))
}

/// What a reader recorded of `visual`: its description and its relations,
/// each as a line from one node to another, and the nodes no relation joins.
fn interpretation(visual: &Value, members: &mut Vec<(&'static str, Ordered<'static>)>) {
    if let Some(description) = nonempty(&visual["description"]) {
        members.push(("description", text(description)));
    }
    let graph = &visual["graph"];
    if !graph.is_object() {
        return;
    }
    let nodes = graph["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let labels = Labels::new(nodes.iter().map(|node| {
        (
            node["id"].as_str().unwrap_or(""),
            node["label"].as_str().unwrap_or(""),
        )
    }));
    let mut inner = vec![];
    if let Some(edges) = list(&graph["edges"], |edge| {
        let line = format!(
            "{} → {}",
            labels.of(edge["from"].as_str()),
            labels.of(edge["to"].as_str())
        );
        match edge["label"].as_str() {
            Some(label) => Ordered::Map(vec![("line", text(line)), ("text", text(label))]),
            None => text(line),
        }
    }) {
        inner.push(("edges", edges));
    }
    let joined: BTreeSet<&str> = graph["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|edge| [edge["from"].as_str(), edge["to"].as_str()])
        .flatten()
        .collect();
    let alone: Vec<_> = nodes
        .iter()
        .filter_map(|node| node["id"].as_str())
        .filter(|id| !joined.contains(id))
        .map(|id| text(labels.of(Some(id))))
        .collect();
    if !alone.is_empty() {
        inner.push(("nodes", Ordered::List(alone)));
    }
    members.push(("graph", Ordered::Map(inner)));
}

/// What a reader recorded of the shapes of a sheet read together, `visual`:
/// none while no reader has read them.
fn diagram(visual: &Value) -> Option<Ordered<'static>> {
    if visual["state"] == "not_examined"
        && nonempty(&visual["description"]).is_none()
        && !visual["graph"].is_object()
    {
        return None;
    }
    let mut members = vec![];
    if let Some(state) = visual["state"].as_str() {
        members.push(("state", text(state)));
    }
    interpretation(visual, &mut members);
    Some(Ordered::Map(vec![("diagram", Ordered::Map(members))]))
}

/// The shapes of a picture or the nodes of a graph by what a line's end
/// shows of them: their text, or their key when they have none or another
/// shows the same.
struct Labels<'a> {
    labels: HashMap<&'a str, String>,
    counts: HashMap<String, usize>,
}

impl<'a> Labels<'a> {
    fn new(items: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let mut labels = HashMap::default();
        let mut counts: HashMap<String, usize> = HashMap::default();
        for (key, label) in items {
            let label = shown(label);
            *counts.entry(label.clone()).or_default() += 1;
            labels.insert(key, label);
        }
        Self { labels, counts }
    }

    fn of(&self, key: Option<&str>) -> String {
        let Some(key) = key else {
            return "未接続".into();
        };
        match self.labels.get(key) {
            Some(label) if label.is_empty() => key.to_owned(),
            Some(label) if self.counts[label] > 1 => format!("{label}({key})"),
            Some(label) => label.clone(),
            None => key.to_owned(),
        }
    }
}

/// The lines of `picture`, written as a diagram's are, each end a shape by
/// its text; and the shapes holding others, each with those it holds.
fn lines_and_frames(picture: &Value) -> (Option<Ordered<'static>>, Option<Ordered<'static>>) {
    let shapes = picture["shapes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let labels = Labels::new(shapes.iter().map(|shape| {
        (
            shape["id"].as_str().unwrap_or(""),
            shape["text"].as_str().unwrap_or(""),
        )
    }));
    let lines = list(&picture["connectors"], |line| {
        let mark = match line["arrow"].as_str() {
            Some("to") => "→",
            Some("both") => "↔",
            _ => "—",
        };
        let written = format!(
            "{} {mark} {}",
            labels.of(line["from"].as_str()),
            labels.of(line["to"].as_str())
        );
        match line["text"].as_str() {
            Some(label) => Ordered::Map(vec![("line", text(written)), ("text", text(label))]),
            None => text(written),
        }
    });
    // The frames in the order of the picture's shapes, each with the
    // shapes directly in it.
    let mut frames: Vec<(&str, Vec<Ordered<'static>>)> = vec![];
    for shape in shapes {
        let Some(frame) = shape["inside"].as_str() else {
            continue;
        };
        let held = text(labels.of(shape["id"].as_str()));
        match frames.iter_mut().find(|(key, _)| *key == frame) {
            Some((_, list)) => list.push(held),
            None => frames.push((frame, vec![held])),
        }
    }
    let contains = (!frames.is_empty()).then(|| {
        Ordered::List(
            frames
                .into_iter()
                .map(|(frame, held)| {
                    Ordered::Map(vec![
                        ("in", text(labels.of(Some(frame)))),
                        ("shapes", Ordered::Row(held)),
                    ])
                })
                .collect(),
        )
    });
    (lines, contains)
}

/// The values of the chart `chart` of a picture: its categories and the
/// values of each series.
fn chart(chart: &Value) -> Ordered<'static> {
    let mut members = vec![("type", text(chart["type"].as_str().unwrap_or("")))];
    for key in ["horizontal", "stacked"] {
        if chart[key] == true {
            members.push((key, Ordered::Flag(Some(true))));
        }
    }
    members.push((
        "categories",
        Ordered::Row(
            chart["categories"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|name| text(name.as_str().unwrap_or("")))
                .collect(),
        ),
    ));
    members.push((
        "series",
        Ordered::List(
            chart["series"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|series| {
                    let mut members = vec![];
                    if let Some(name) = series["name"].as_str() {
                        members.push(("name", text(name)));
                    }
                    members.push((
                        "values",
                        Ordered::Row(
                            series["values"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .map(|value| Ordered::Held(value.clone()))
                                .collect(),
                        ),
                    ));
                    Ordered::Map(members)
                })
                .collect(),
        ),
    ));
    Ordered::Map(members)
}

/// The tables of the text `text` a reader corrected, whose lines are rows
/// and whose tabs part the cells of a row
/// ([`crate::document_structure::picture_text`]): lines with tabs that
/// follow one another, two or more, are a table, its rows filled to the
/// widest with empty cells; with the other lines, the text outside the
/// tables. None for a text without tables.
fn tabbed(text: &str) -> Option<(Ordered<'static>, String)> {
    let lines = crate::document_structure::picture_text::Lines::of_text(text);
    if lines.tables.is_empty() {
        return None;
    }
    let tables = lines
        .tables
        .iter()
        .map(|table| {
            Ordered::List(
                lines.lines[table.clone()]
                    .iter()
                    .map(|row| {
                        Ordered::Row(row.iter().map(|cell| self::text(cell.as_str())).collect())
                    })
                    .collect(),
            )
        })
        .collect();
    let outside: Vec<String> = lines
        .lines
        .iter()
        .enumerate()
        .filter(|(index, _)| !lines.tables.iter().any(|table| table.contains(index)))
        .map(|(_, line)| line.join("\t"))
        .collect();
    Some((Ordered::List(tables), outside.join("\n")))
}

/// The tables of the OCR layout `layout`, each the list of its rows, a row
/// the texts of its cells from the left, an empty cell empty and a cell a
/// merge covers null; with the text outside them, its rows on lines and the
/// cells of a row parted by tabs. None for a layout without tables.
fn tables(layout: &Value) -> Option<(Ordered<'static>, String)> {
    let area = |range: &str| -> Option<(u32, u32, u32, u32)> {
        let (from, to) = range.split_once(':').unwrap_or((range, range));
        let (left, top) = excel::coordinate(from).ok()?;
        let (right, bottom) = excel::coordinate(to).ok()?;
        Some((left, top, right, bottom))
    };
    let areas: Vec<(u32, u32, u32, u32)> = layout["tables"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|table| area(table["range"].as_str()?))
        .collect();
    if areas.is_empty() {
        return None;
    }
    let within = |areas: &[(u32, u32, u32, u32)], (column, row): (u32, u32)| {
        areas
            .iter()
            .any(|&(l, t, r, b)| (l..=r).contains(&column) && (t..=b).contains(&row))
    };
    let mut texts: HashMap<(u32, u32), &str> = HashMap::default();
    // The cells outside the tables by row, then column.
    let mut outside: BTreeMap<(u32, u32), &str> = BTreeMap::new();
    for cell in layout["cells"].as_array().into_iter().flatten() {
        if let (Some(address), Some(text)) = (cell["address"].as_str(), cell["text"].as_str())
            && let Ok((column, row)) = excel::coordinate(address)
        {
            if within(&areas, (column, row)) {
                texts.insert((column, row), text);
            } else {
                outside.insert((row, column), text);
            }
        }
    }
    let merges: Vec<(u32, u32, u32, u32)> = layout["merges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|merge| area(merge.as_str()?))
        .collect();
    let tables = areas
        .iter()
        .map(|&(left, top, right, bottom)| {
            Ordered::List(
                (top..=bottom)
                    .map(|row| {
                        Ordered::Row(
                            (left..=right)
                                .map(|column| {
                                    let covered = merges.iter().any(|&(l, t, r, b)| {
                                        (l..=r).contains(&column)
                                            && (t..=b).contains(&row)
                                            && (column, row) != (l, t)
                                    });
                                    if covered {
                                        Ordered::Flag(None)
                                    } else {
                                        text(texts.get(&(column, row)).copied().unwrap_or(""))
                                    }
                                })
                                .collect(),
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    let mut lines: Vec<String> = vec![];
    let mut last = None;
    for ((row, _), text) in outside {
        if last == Some(row) {
            let line = lines.last_mut().expect("a row has a line");
            line.push('\t');
            line.push_str(text);
        } else {
            lines.push(text.to_owned());
            last = Some(row);
        }
    }
    Some((Ordered::List(tables), lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extraction(value: Value) -> Extraction {
        crate::extraction::sample(value)
    }

    #[test]
    fn a_picture_is_read_with_its_text_tables_shapes_and_the_interpretation() {
        let extraction = extraction(json!({"source":{"path":"docs/input.xlsx","sha256":"s"},
            "assets":[{"path":"image-001.png","sha256":"a",
                "ocr":{"status":"available","text":"表\nNo\t名前\n1\t画面","reason":"Windows OCR",
                    "layout":{"size":[10,10],"merges":["A3:B3"],
                        "cells":[{"address":"A1","text":"表","box":[0,0,1,1]},
                            {"address":"A2","text":"No","box":[0,0,1,1]},
                            {"address":"B2","text":"名前","box":[0,0,1,1]},
                            {"address":"A3","text":"合計","box":[0,0,1,1]}],
                        "tables":[{"name":"table-1","range":"A2:B3","header_rows":1,"totals_rows":0}],
                        "regions":[]}},
                "picture":{"basis":"pixels","kind":"diagram","size":[10,10],
                    "shapes":[{"id":"s1","geometry":"rect","box":[0,0,1,1],"text":"開始"},
                        {"id":"s2","geometry":"diamond","box":[0,0,1,1],"text":"確認","inside":"s1"}],
                    "marks":[{"kind":"checkbox","checked":true,"box":[0,0,1,1],"text":"承認済み"}],
                    "emphasis":[{"text":"旧版","box":[0,0,1,1],"strike":true},
                        {"text":"重要","box":[0,0,1,1],"color":"FF0000"}],
                    "connectors":[{"id":"c1","from":"s1","to":"s2","arrow":"to","points":[[0,0],[1,1]],"text":"Yes"},
                        {"id":"c2","from":"s2","arrow":"none","points":[[0,0],[1,1]]}]}}],
            "sheets":[{"name":"S","merges":[],"cells":[],"drawings":[
                {"id":"d#1","kind":"picture","image":{"asset":"image-001.png","sha256":"a"}}]}]}));
        let readings = Readings::of(&extraction, &Value::Null).unwrap();
        let visuals = json!({"visual_d#1":{"kind":"image","drawing_id":"d#1","asset":"assets/image-001.png"}});
        let page = readings.page("S", &visuals, &BTreeSet::new());
        assert_eq!(
            page.of["visual_d#1"].to_json(),
            json!({"asset":"assets/image-001.png","state":"not_examined","kind":"diagram",
                "text":"表",
                "tables":[[["No","名前"],["合計",null]]],
                "lines":[{"line":"開始 → 確認","text":"Yes"},"確認 — 未接続"],
                "contains":[{"in":"開始","shapes":["確認"]}],
                "marks":["☑ 承認済み"],
                "struck":["旧版"]})
        );
        assert!(page.visuals.is_empty());
    }

    #[test]
    fn a_corrected_text_is_parted_into_tables_by_its_tabs_and_lines() {
        let (tables, outside) = tabbed(
            "画面一覧\nNo\t画面ID\t金額\n1\tSC-2318\n合計\t\t198,419\n※月末時点\n受付\t審査",
        )
        .unwrap();
        assert_eq!(
            tables.to_json(),
            json!([[
                ["No", "画面ID", "金額"],
                ["1", "SC-2318", ""],
                ["合計", "", "198,419"]
            ]])
        );
        assert_eq!(outside, "画面一覧\n※月末時点\n受付\t審査");
        assert!(tabbed("開始\n受付\t審査\n終了").is_none());
    }
}
