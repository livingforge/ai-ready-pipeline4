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

/// The name a diagram gives a shape of the geometry `geometry`.
fn shape_name(geometry: &str) -> String {
    super::diagrams::shape_name(geometry)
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
    /// refer to the visuals `visuals` of its layout.
    pub(crate) fn page(&self, sheet: &str, visuals: &Value) -> PageReadings {
        let mut page = PageReadings::default();
        if self.drawings.is_empty() && self.assets.is_empty() && self.pages.is_empty() {
            return page;
        }
        for (reference, visual) in visuals.as_object().into_iter().flatten() {
            if visual["kind"] != "image" {
                continue;
            }
            let reading = visual["drawing_id"]
                .as_str()
                .and_then(|id| self.drawings.get(id))
                .or_else(|| {
                    visual["asset"]
                        .as_str()
                        .and_then(|asset| asset.strip_prefix("assets/"))
                        .and_then(|path| self.assets.get(path))
                });
            if let Some(reading) = reading {
                page.of.insert(reference.clone(), reading.clone());
            }
        }
        if let Some(visuals) = self.pages.get(sheet) {
            page.visuals = visuals.clone();
        }
        page
    }
}

/// What is read of the picture `asset` of an extraction, under the visual
/// `visual` of the structure interpretation reading it, if any.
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
            members.push(("text", text(ocr["text"].as_str().unwrap_or(""))));
            if corrected {
                members.push(("text_corrected", Ordered::Flag(Some(true))));
            }
        }
        Some("unavailable") => {
            members.push(("unread", text(ocr["reason"].as_str().unwrap_or(""))));
        }
        _ => {}
    }
    // The tables hold the words as the import read them: a corrected text
    // stands alone.
    if !corrected && let Some(tables) = tables(&read["layout"]) {
        members.push(("tables", tables));
    }
    let graph = visual
        .map(|visual| &visual["graph"])
        .filter(|g| g.is_object());
    // The relations a reader recorded stand in place of the shapes and
    // lines read off the picture.
    if graph.is_none() {
        let (shapes, lines) = shapes_and_lines(picture);
        if let Some(shapes) = shapes {
            members.push(("shapes", shapes));
        }
        if let Some(lines) = lines {
            members.push(("lines", lines));
        }
    }
    if let Some(marks) = list(&picture["marks"], |mark| {
        let mut members = vec![
            ("kind", text(mark["kind"].as_str().unwrap_or(""))),
            ("checked", Ordered::Flag(mark["checked"].as_bool())),
        ];
        if let Some(label) = mark["text"].as_str() {
            members.push(("text", text(label)));
        }
        Ordered::Map(members)
    }) {
        members.push(("marks", marks));
    }
    if let Some(emphasis) = list(&picture["emphasis"], |part| {
        let mut members = vec![("text", text(part["text"].as_str().unwrap_or("")))];
        for key in ["color", "highlight"] {
            if let Some(color) = part[key].as_str() {
                members.push((key, text(color)));
            }
        }
        for key in ["strike", "underline"] {
            if part[key] == true {
                members.push((key, Ordered::Flag(Some(true))));
            }
        }
        Ordered::Map(members)
    }) {
        members.push(("emphasis", emphasis));
    }
    if picture["chart"].is_object() {
        members.push(("chart", chart(&picture["chart"])));
    }
    if let Some(controls) = list(&picture["controls"], |control| {
        let mut members = vec![("kind", text(control["kind"].as_str().unwrap_or("")))];
        for key in ["label", "text"] {
            if let Some(value) = control[key].as_str() {
                members.push((key, text(value)));
            }
        }
        if let Some(inside) = control["inside"].as_str() {
            members.push(("in", text(inside)));
        }
        Ordered::Map(members)
    }) {
        members.push(("controls", controls));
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

/// What a reader recorded of `visual`: its description and its relations.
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
    let mut inner = vec![(
        "nodes",
        Ordered::List(
            nodes
                .iter()
                .map(|node| {
                    Ordered::Map(vec![
                        ("id", text(node["id"].as_str().unwrap_or(""))),
                        ("label", text(node["label"].as_str().unwrap_or(""))),
                    ])
                })
                .collect(),
        ),
    )];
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
    if let Some(method) = graph["reading"]["method"].as_str() {
        inner.push(("read_by", text(method)));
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

/// The shapes and the lines of `picture`, written as a diagram's are.
fn shapes_and_lines(picture: &Value) -> (Option<Ordered<'static>>, Option<Ordered<'static>>) {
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
    let written = list(&picture["shapes"], |shape| {
        let mut members = vec![
            ("id", text(shape["id"].as_str().unwrap_or(""))),
            (
                "shape",
                text(shape_name(shape["geometry"].as_str().unwrap_or("other"))),
            ),
        ];
        if let Some(inside) = shape["inside"].as_str() {
            members.push(("in", text(inside)));
        }
        if let Some(label) = shape["text"].as_str() {
            members.push(("text", text(label)));
        }
        Ordered::Map(members)
    });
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
    (written, lines)
}

/// The values of the chart `chart` of a picture.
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
                    members.push(("type", text(series["type"].as_str().unwrap_or(""))));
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
    // How finely the values are read off the picture.
    if chart["value_axis"]["per_pixel"].is_number() {
        members.push((
            "value_step",
            Ordered::Held(chart["value_axis"]["per_pixel"].clone()),
        ));
    }
    Ordered::Map(members)
}

/// The tables of the OCR layout `layout`: each by its rows, a row the texts
/// of its cells from the left, an empty cell empty and a cell a merge
/// covers null.
fn tables(layout: &Value) -> Option<Ordered<'static>> {
    let area = |range: &str| -> Option<(u32, u32, u32, u32)> {
        let (from, to) = range.split_once(':').unwrap_or((range, range));
        let (left, top) = excel::coordinate(from).ok()?;
        let (right, bottom) = excel::coordinate(to).ok()?;
        Some((left, top, right, bottom))
    };
    let mut texts: HashMap<(u32, u32), &str> = HashMap::default();
    for cell in layout["cells"].as_array().into_iter().flatten() {
        if let (Some(address), Some(text)) = (cell["address"].as_str(), cell["text"].as_str())
            && let Ok(at) = excel::coordinate(address)
        {
            texts.insert(at, text);
        }
    }
    let merges: Vec<(u32, u32, u32, u32)> = layout["merges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|merge| area(merge.as_str()?))
        .collect();
    list(&layout["tables"], |table| {
        let mut members = vec![];
        if let Some(rows) = table["header_rows"].as_u64().filter(|rows| *rows > 0) {
            members.push(("header_rows", Ordered::Held(json!(rows))));
        }
        let mut rows = vec![];
        if let Some((left, top, right, bottom)) = table["range"].as_str().and_then(area) {
            for row in top..=bottom {
                rows.push(Ordered::Row(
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
                ));
            }
        }
        members.push(("rows", Ordered::List(rows)));
        Ordered::Map(members)
    })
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
                        "tables":[{"name":"table-1","range":"A2:B3","header_rows":1,"totals_rows":0}]}},
                "picture":{"basis":"pixels","kind":"diagram","size":[10,10],
                    "shapes":[{"id":"s1","geometry":"rect","box":[0,0,1,1],"text":"開始"},
                        {"id":"s2","geometry":"diamond","box":[0,0,1,1],"text":"確認"}],
                    "connectors":[{"id":"c1","from":"s1","to":"s2","arrow":"to","points":[[0,0],[1,1]],"text":"Yes"},
                        {"id":"c2","from":"s2","arrow":"none","points":[[0,0],[1,1]]}]}}],
            "sheets":[{"name":"S","merges":[],"cells":[],"drawings":[
                {"id":"d#1","kind":"picture","image":{"asset":"image-001.png","sha256":"a"}}]}]}));
        let readings = Readings::of(&extraction, &Value::Null).unwrap();
        let visuals = json!({"visual_d#1":{"kind":"image","drawing_id":"d#1","asset":"assets/image-001.png"}});
        let page = readings.page("S", &visuals);
        assert_eq!(
            page.of["visual_d#1"].to_json(),
            json!({"asset":"assets/image-001.png","state":"not_examined","kind":"diagram",
                "text":"表\nNo\t名前\n1\t画面",
                "tables":[{"header_rows":1,"rows":[["No","名前"],["合計",null]]}],
                "shapes":[{"id":"s1","shape":"四角形","text":"開始"},{"id":"s2","shape":"ひし形","text":"確認"}],
                "lines":[{"line":"開始 → 確認","text":"Yes"},"確認 — 未接続"]})
        );
        assert!(page.visuals.is_empty());
    }
}
