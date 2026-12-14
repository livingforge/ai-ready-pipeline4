//! A page that shows the content of a document laid out as its original lays
//! it out (`documents view`), for a person to read at a glance: each value
//! the content holds is drawn where the original shows it, and a value or
//! font the content changes is marked with the original's. The page is
//! written to `.arp/view/`, which is not tracked; nothing else changes.
//! In Markdown the view is the content as a reader goes through it instead:
//! its pages in order, their texts, tables and pictures as the content
//! holds them, and the values it changes listed after them.
use super::*;
use crate::data::{YamlNode, YamlReader};
use crate::document_structure::Role;
use crate::view::{
    Addition, CellStructure, CheckboxStructure, Content, DiagramStructure, SheetCells, Shown,
    Structure, TableStructure,
};

/// What a view is written as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewFormat {
    /// A page drawing the content as the original lays it out.
    Html,
    /// The content in reading order.
    Markdown,
}

impl ViewFormat {
    const ALL: [Self; 2] = [Self::Html, Self::Markdown];

    fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Markdown => "md",
        }
    }
}

impl Store {
    /// Writes the view of the adopted document `id`, or of its proposal, as
    /// `format`, and returns where it is, with the number of its pages and
    /// of the values and fonts the content changes.
    pub fn view(&self, id: &str, proposal: bool, format: ViewFormat) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        if format == ViewFormat::Markdown {
            let inspected = self.inspect(&dir, false)?;
            return self.view_markdown(id, proposal, &dir, &inspected);
        }
        // An HTML page is laid out first, as nothing else is held yet, and
        // only how browsers set off its blocks is kept: laid out last, it
        // took as much as the rest of the view. What laying it out finds
        // wrong is told once the inspection finds the page as imported.
        let source = self.source_path(id)?;
        let web = Path::new(&source)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                crate::document_source::HTML_FORMATS.contains(&&*extension.to_lowercase())
            });
        let shapes = match self.original(&source)? {
            Some(path) if web => Some(crate::document_source::html_shapes(&path)),
            _ => None,
        };
        // The layout is kept for the readings: read by an inspection of
        // their own, it and the extraction were held twice.
        let keep = inspection::Keep {
            layout: true,
            ..inspection::Keep::default()
        };
        let (mut inspected, kept) = self.inspect_layout(&dir, false, &Planned::new(), &keep)?;
        let source_path = string(&inspected.meta["source"]["path"])?.to_owned();
        ensure!(
            inspected.source_current,
            "the original {source_path} changed or is missing since it was imported; run documents import {source_path}, then view again"
        );
        let shapes = shapes.transpose()?;
        let content = shown(&inspected)?;
        // The content holds the values and fonts now; the readings and the
        // page read none of the entries.
        inspected.release_content();
        let layout = kept.layout.context("layout kept")?;
        let structure = self.readings(&dir, &inspected, layout, &content)?;
        // Another original is opened once the readings, which take the most
        // room, are made.
        let read;
        let original = match &shapes {
            Some(shapes) => crate::view::Original::Web(shapes),
            None => {
                read = Source::open(&under(&self.root, &source_path)?)?;
                crate::view::Original::Read(&read)
            }
        };
        let document = crate::view::Document {
            id,
            source: &source_path,
            proposal,
            original,
            extraction: &inspected.extraction,
            content: &content,
            assets: &dir.join("assets"),
            operations: array(&inspected.mappings["operations"])
                .map(Vec::len)
                .unwrap_or(0),
            structure: &structure,
        };
        let page = crate::view::page(&document)?;
        let differences = page.differences();
        let out = self.view_path(id, proposal, format)?;
        // A project made before views had their own folder ignores it from here on.
        crate::project::ensure_lines(&under(&self.arp, ".gitignore")?, &["/view/"])?;
        // The page is written as it is made: held whole, it took the room of
        // its parts once more.
        crate::data::replace_cache_streamed(&out, |file| page.write(&document, file))?;
        Ok(json!({"state":"saved","document_id":id,"view":out,
            "pages":inspected.extraction.sheets.len(),"differences":differences}))
    }

    /// The Markdown view of the document in `dir`: its content in reading
    /// order, the images named by their files among its records, and the
    /// values and fonts the content changes listed after its pages.
    fn view_markdown(
        &self,
        id: &str,
        proposal: bool,
        dir: &Path,
        inspected: &Inspection,
    ) -> Result<Value> {
        let document = self.read_through(id, dir, inspected)?;
        let content = shown(inspected)?;
        let note = |shown: &Shown| {
            let mut note = vec![];
            if let Some(original) = &shown.original {
                note.push(format!("原本: {}", crate::transform::plain(original)));
            }
            if shown.font_changed {
                note.push("フォントを変更".to_owned());
            }
            note.join(" / ")
        };
        // The cells changed, by sheet and address as text, then the shapes.
        let mut cells = vec![];
        for (sheet, held) in &content.cells {
            for (column, row, shown) in held.iter() {
                if shown.changed() {
                    cells.push((
                        (sheet, format!("{}{row}", excel::column_name(column)?)),
                        shown,
                    ));
                }
            }
        }
        cells.sort_by(|(a, _), (b, _)| a.cmp(b));
        let shapes = content
            .shapes
            .iter()
            .filter(|(_, shown)| shown.changed())
            .map(|((sheet, place), shown)| ((sheet, place.clone()), shown));
        let changes: Vec<crate::transform::Change> = cells
            .into_iter()
            .chain(shapes)
            .map(|((sheet, place), shown)| crate::transform::Change {
                place: format!("{sheet} {place}"),
                value: crate::transform::plain(&shown.value),
                note: note(shown),
            })
            .collect();
        let out = self.view_path(id, proposal, ViewFormat::Markdown)?;
        // From the folder of the view up to `.arp`, then down to the records.
        let depth = out
            .strip_prefix(&self.arp)
            .map_or(1, |path| path.components().count().saturating_sub(1));
        let records = format!(
            "{}{}",
            "../".repeat(depth),
            dir.strip_prefix(&self.arp)
                .unwrap_or(dir)
                .to_string_lossy()
                .replace('\\', "/")
        );
        let text = crate::transform::markdown(
            &document,
            Some(&crate::transform::Options {
                records: Some(&records),
                changes: &changes,
            }),
        );
        crate::project::ensure_lines(&under(&self.arp, ".gitignore")?, &["/view/"])?;
        replace_cache(&out, text.as_bytes())?;
        Ok(json!({"state":"saved","document_id":id,"view":out,
            "pages":document.pages.len(),"differences":changes.len()}))
    }

    /// The document in `dir` as its content pages give it, in the order a
    /// reader goes through them.
    pub(super) fn read_through(
        &self,
        id: &str,
        dir: &Path,
        inspected: &Inspection,
    ) -> Result<crate::transform::Document> {
        let source = string(&inspected.meta["source"]["path"])?;
        let format = source
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_lowercase())
            .unwrap_or_default();
        // The sheets of the extraction by name: their order and state.
        let mut sheets: HashMap<&str, (usize, bool)> = HashMap::default();
        for (n, sheet) in inspected.extraction.sheets.iter().enumerate() {
            sheets.insert(string(&sheet["name"])?, (n, sheet["state"] == "hidden"));
        }
        let mut pages = vec![];
        for file in inspected.page_files.values() {
            let text = fs::read_to_string(dir.join(file))
                .with_context(|| format!("read the content page {file}"))?;
            let content = crate::document_body::Content::read(&text)
                .with_context(|| format!("content page {file}"))?;
            let name = content
                .fields
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let (place, hidden) = sheets
                .get(name.as_str())
                .copied()
                .unwrap_or((usize::MAX, false));
            pages.push((place, hidden, name, content));
        }
        pages.sort_by_key(|(place, ..)| *place);
        let names: Vec<&str> = pages.iter().map(|(_, _, name, _)| name.as_str()).collect();
        let order = crate::transform::page_order(&format, &names);
        let mut read: Vec<Option<_>> = pages.into_iter().map(Some).collect();
        let mut ordered = Vec::with_capacity(read.len());
        for place in order {
            let (_, hidden, name, content) = read[place].take().context("page placed twice")?;
            ordered.push(crate::transform::page(
                crate::transform::page_label(&format, &name),
                hidden,
                content,
            )?);
        }
        Ok(crate::transform::Document {
            id: id.to_owned(),
            source: source.to_owned(),
            pages: ordered,
        })
    }

    /// Writes the content of the adopted document `id`, or of its proposal,
    /// as a new file `out` of `format` (one of [`crate::transform::FORMATS`]),
    /// and returns what the format left out. Nothing else is written.
    pub fn transform(&self, id: &str, proposal: bool, format: &str, out: &Path) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.inspect(&dir, false)?;
        let document = self.read_through(id, &dir, &inspected)?;
        let written = crate::transform::write(&document, format, &dir)?;
        if let Some(parent) = out.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .with_context(|| format!("make the folder {}", parent.display()))?;
        }
        replace_cache(out, &written.bytes)?;
        Ok(
            json!({"state":"saved","document_id":id,"format":format,"out":out,
            "pages":document.pages.len(),"left_out":written.losses.to_value()}),
        )
    }

    /// Writes the view of every document `named` names, or of every document
    /// when it names none, and returns those written (`views`) and those not
    /// (`failed`, each with the reason); one that fails does not keep the
    /// others from being written. A name is a document ID, a folder ID for
    /// every document below it, or the path of an original or of a folder of
    /// originals as import takes it. A document is shown as adopted
    /// (`pending_proposal` when a proposal awaits beside it), and one not
    /// adopted yet by its proposal (`proposal`); with `proposal`, the
    /// proposals alone are shown.
    pub fn views(&self, named: &[String], proposal: bool, format: ViewFormat) -> Result<Value> {
        let adopted: BTreeSet<String> = self.ids("documents", None)?.into_iter().collect();
        let proposed: BTreeSet<String> = self.ids("changes", None)?.into_iter().collect();
        let known: BTreeSet<&String> = adopted.union(&proposed).collect();
        let below = |scope: &str| -> Vec<&String> {
            known
                .iter()
                .filter(|id| {
                    scope.is_empty()
                        || id
                            .strip_prefix(scope)
                            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
                })
                .copied()
                .collect()
        };
        let mut failed = vec![];
        let mut targets: Vec<(&String, bool)> = vec![];
        if named.is_empty() {
            ensure!(
                !known.is_empty(),
                "no document is imported; run documents import <original or folder> --adopt"
            );
            ensure!(
                !proposal || !proposed.is_empty(),
                "no proposal; without --proposal the adopted documents are shown"
            );
            targets.extend(
                known
                    .iter()
                    .filter(|id| !proposal || proposed.contains(**id))
                    .map(|id| (*id, proposal || !adopted.contains(*id))),
            );
        }
        for name in named {
            let typed = name.replace('\\', "/");
            let typed = typed.trim_start_matches("./").trim_end_matches('/');
            let mut found = if typed.is_empty() {
                vec![]
            } else {
                below(typed)
            };
            // The original as import is given it: its path from the project
            // root or from the sources folder, or its absolute path.
            let original = if found.is_empty() {
                self.resolve(Path::new(name)).ok()
            } else {
                None
            };
            if let Some((_, id)) = &original {
                found = below(id);
            }
            if found.is_empty() {
                let reason = if known.is_empty() {
                    "no document is imported; run documents import <original or folder> --adopt"
                        .to_owned()
                } else if let Some(reason) = original
                    .as_ref()
                    .and_then(|(_, id)| self.superseded_reason(id))
                {
                    reason
                } else if let Some((path, _)) = original.filter(|(path, _)| path.is_file()) {
                    format!(
                        "the original is not imported; run documents import {} --adopt, then view",
                        path.strip_prefix(&self.root)
                            .unwrap_or(&path)
                            .to_string_lossy()
                            .replace('\\', "/")
                    )
                } else {
                    // The documents of that file name, in whatever folder.
                    let file = typed.rsplit('/').next().unwrap_or(typed).to_lowercase();
                    let near: Vec<&str> = known
                        .iter()
                        .filter(|id| id.rsplit('/').next().unwrap_or(id).to_lowercase() == file)
                        .map(|id| id.as_str())
                        .take(5)
                        .collect();
                    if near.is_empty() {
                        super::no_such_id(typed)
                    } else {
                        format!(
                            "no document or folder of that ID; the documents of that name are {}",
                            near.join(", ")
                        )
                    }
                };
                failed.push(json!({"document_id":name,"reason":reason}));
                continue;
            }
            let before = targets.len();
            for id in found {
                let shown = proposal || !adopted.contains(id);
                if proposed.contains(id) || !proposal {
                    targets.push((id, shown));
                }
            }
            if targets.len() == before {
                failed.push(json!({"document_id":name,
                    "reason":"no proposal; without --proposal the adopted document is shown"}));
            }
        }
        let mut seen = BTreeSet::new();
        let mut views = vec![];
        for (id, proposal) in targets {
            if !seen.insert(id) {
                continue;
            }
            match self.view(id, proposal, format) {
                Ok(mut view) => {
                    view.as_object_mut().unwrap().remove("state");
                    if proposal {
                        view["proposal"] = json!(true);
                    } else if proposed.contains(id) {
                        view["pending_proposal"] = json!(true);
                    }
                    views.push(view);
                }
                Err(error) => {
                    failed.push(json!({"document_id":id,"reason":format!("{error:#}")}));
                }
            }
        }
        Ok(json!({"views":views,"failed":failed}))
    }

    /// Removes the views a removed proposal of `id` leaves behind, and with
    /// `adopted` the view of its adopted document too, with the folders they
    /// leave empty.
    pub(super) fn remove_views(&self, id: &str, adopted: bool) -> Result<()> {
        for proposal in [true, false].into_iter().filter(|p| *p || adopted) {
            for format in ViewFormat::ALL {
                let path = self.view_path(id, proposal, format)?;
                match fs::remove_file(&path) {
                    Ok(()) => remove_empty_directories(path.parent().unwrap(), &self.arp),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(e)
                            .with_context(|| format!("remove the view {}", path.display()));
                    }
                }
            }
        }
        Ok(())
    }

    fn view_path(&self, id: &str, proposal: bool, format: ViewFormat) -> Result<PathBuf> {
        under(
            &self.arp,
            &format!(
                "view/{}{id}.{}",
                if proposal { "proposal/" } else { "" },
                format.extension()
            ),
        )
    }
}

impl Store {
    /// How each sheet of the document in `dir` is read, by sheet name: the
    /// tables, texts, diagrams and check boxes its structure interpretation
    /// finds, and where the body puts each cell of a table. `layout` is the
    /// one `inspected` read, let go once they are made.
    fn readings(
        &self,
        dir: &Path,
        inspected: &Inspection,
        layout: Layout,
        content: &Content,
    ) -> Result<BTreeMap<String, Structure>> {
        let interpretation = self.interpret(inspected, &layout)?;
        // The cells of the extraction, their values read when asked for.
        let cells = CellsByPlace::new(&inspected.extraction)?;
        let mut structures = BTreeMap::new();
        // The headers of a cell, gathered here to be copied into a list of
        // their number: collected, a list has room for four.
        let mut gathered = Vec::new();
        // The elements are read as the layout holds them, with the roles and
        // headers of the interpretation: all of them as JSON, as
        // elements-read writes them, took more room than the rest of a view.
        for (page_id, typed) in &layout.sheets {
            let name = string(&typed["name"])?;
            let found = &interpretation[page_id];
            // A cell by the row and column the extraction gives it; none for
            // one an operation inserts.
            let address = |cell: &str| -> Option<String> {
                let (row, column) = elements::cell_axes(cell)?;
                let row: u32 = typed.rows.key(&row)?.strip_prefix('r')?.parse().ok()?;
                Some(format!("{}{row}", typed.columns.key(&column)?))
            };
            let value_of = |cell: &str| -> Value {
                let Some(at) = address(cell) else {
                    return Value::Null;
                };
                content
                    .cell(name, &at)
                    .map(|shown| shown.value.clone())
                    .or_else(|| cells.get(name, &at).map(|c| c.value().to_json()))
                    .unwrap_or(Value::Null)
            };
            // Where the body holds its tables, diagrams and check boxes.
            let BodyPlaces {
                tables: table_places,
                diagrams: diagram_places,
                checkboxes: checkbox_places,
            } = inspected
                .page_files
                .get(page_id)
                .and_then(|file| fs::read_to_string(dir.join(file)).ok())
                .and_then(|text| body_places(&text).ok())
                .unwrap_or_default();
            let titles = &typed.fields["block_titles"];
            let mut structure = Structure::default();
            for element in &typed.metadata {
                let table = element.records().zip(element.table_fields());
                let Some((rows, fields)) = table else {
                    let element = element.to_value();
                    if element["type"] == "text"
                        && element.get("visual").is_none()
                        && let Some(at) = element["id"].as_str().and_then(address)
                    {
                        structure.texts.push(at);
                    }
                    continue;
                };
                let number = structure.tables.len() + 1;
                let headings = fields["headings"].as_u64().unwrap_or(0) as usize;
                let heads = |cell: &str| {
                    matches!(found.role(cell), Some(Role::RowHeader | Role::ColumnHeader))
                };
                let read: HashMap<String, crate::document_body::CellReading> =
                    crate::document_body::table_reading(element, &value_of, &heads)?
                        .into_iter()
                        .map(|r| (r.id.clone(), r))
                        .collect();
                // The cells of the table, which a cell's headers are among.
                let present: foldhash::HashSet<&str> = rows
                    .iter()
                    .flat_map(|row| &row.cells)
                    .map(|cell| cell.id())
                    .collect::<Result<_>>()?;
                // Grown a cell at a time, the cells of the tables of a large
                // sheet, a few each, had room for a third as many again.
                let mut cells = Vec::with_capacity(rows.iter().map(|row| row.cells.len()).sum());
                for cell in rows.iter().flat_map(|row| &row.cells) {
                    let id = cell.id()?;
                    let Some(at) = address(id) else {
                        continue;
                    };
                    let (role, headers) = found.cell(id);
                    let reading = read.get(id);
                    gathered.extend(
                        headers
                            .filter(|header| present.contains(header))
                            .filter_map(address)
                            .map(String::into_boxed_str),
                    );
                    let mut cell_headers = Vec::with_capacity(gathered.len());
                    cell_headers.append(&mut gathered);
                    cells.push(CellStructure {
                        address: at.into_boxed_str(),
                        role,
                        headers: cell_headers.into_boxed_slice(),
                        shown: reading.is_some(),
                        heading: reading.is_some_and(|r| r.heading),
                        key: reading.and_then(|r| r.key.as_deref()).map(Box::from),
                        mark: reading.is_some_and(|r| r.mark),
                        category: reading.is_some_and(|r| r.category),
                        description: reading.and_then(|r| r.description),
                        nodes: reading
                            .map(|r| {
                                r.nodes
                                    .iter()
                                    .map(|node| Box::from(node.as_str()))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    });
                }
                structure.tables.push(TableStructure {
                    number,
                    element: table_places.get(number - 1).copied(),
                    title: titles[format!("table-{number}")]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    headings,
                    cells,
                });
            }
            for (number, (place, diagram)) in diagram_places.iter().enumerate() {
                let place = *place;
                structure.diagrams.push(DiagramStructure {
                    number: number + 1,
                    element: place,
                    lines: diagram["lines"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|line| match line.as_str() {
                            Some(text) => text.to_owned(),
                            None => format!(
                                "{}（{}）",
                                line["line"].as_str().unwrap_or_default(),
                                plain_text(&line["text"])
                            ),
                        })
                        .collect(),
                    shapes: diagram["shapes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|shape| {
                            let key = shape["id"].as_str()?;
                            Some((
                                key.to_owned(),
                                format!("#{}", key.trim_start_matches('s')),
                                plain_text(&shape["text"]),
                            ))
                        })
                        .collect(),
                });
            }
            for (place, checkbox) in &checkbox_places {
                let place = *place;
                structure.checkboxes.push(CheckboxStructure {
                    element: place,
                    text: plain_text(&checkbox["text"]),
                    checked: checkbox["checked"].clone(),
                    linked_cell: checkbox["linked_cell"].as_str().map(str::to_owned),
                    at: checkbox["at"].as_str().map(str::to_owned),
                });
            }
            structures.insert(name.to_owned(), structure);
        }
        Ok(structures)
    }
}

/// The places of the elements of a body that a view numbers: its tables, and
/// its diagrams and check boxes with what they hold.
#[derive(Default)]
struct BodyPlaces {
    tables: Vec<usize>,
    diagrams: Vec<(usize, Value)>,
    checkboxes: Vec<(usize, Value)>,
}

/// The [`BodyPlaces`] of the content page `text`, read past its tables and
/// texts rather than made into values: the table of a large sheet took
/// several times the room of its page.
fn body_places(text: &str) -> Result<BodyPlaces> {
    let mut places = BodyPlaces::default();
    let mut reader = YamlReader::new(text)?;
    let YamlNode::Mapping = reader.node(0)? else {
        return Ok(places);
    };
    while let Some(key) = reader.key()? {
        let node = reader.node(1)?;
        if key != "elements" || !matches!(node, YamlNode::Sequence) {
            reader.skip(node, 1)?;
            continue;
        }
        let mut place = 0;
        while let Some(element) = reader.item(2)? {
            if let YamlNode::Mapping = element {
                while let Some(kind) = reader.key()? {
                    let node = reader.node(3)?;
                    match kind.as_ref() {
                        "table" => {
                            places.tables.push(place);
                            reader.skip(node, 3)?;
                        }
                        "diagram" => places.diagrams.push((place, reader.value(node, 3)?)),
                        "checkbox" => places.checkboxes.push((place, reader.value(node, 3)?)),
                        _ => reader.skip(node, 3)?,
                    }
                }
            } else {
                reader.skip(element, 2)?;
            }
            place += 1;
        }
    }
    reader.end()?;
    Ok(places)
}

/// The text of a shape or label as the body writes it: a value, or the list
/// of its paragraphs.
fn plain_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(paragraphs) => paragraphs
            .iter()
            .map(plain_text)
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

/// The values and fonts the content of `inspected` gives the cells and
/// shapes of its original, each with the original's where it differs.
fn shown(inspected: &Inspection) -> Result<Content> {
    let cells = CellsByPlace::new(&inspected.extraction)?;
    let mut shapes = BTreeMap::new();
    for sheet in &inspected.extraction.sheets {
        for drawing in sheet["drawings"].as_array().into_iter().flatten() {
            shapes.insert(
                (string(&sheet["name"])?, string(&drawing["id"])?),
                &drawing["text"],
            );
        }
    }
    // A font the original does not record is not compared.
    let fonts: BTreeSet<(String, String)> = super::value_edit::font_changes(inspected)
        .unwrap_or_default()
        .iter()
        .filter_map(|change| {
            let place = change["cell"].as_str().or(change["shape"].as_str())?;
            Some((change["sheet"].as_str()?.to_owned(), place.to_owned()))
        })
        .collect();
    let mut content = Content::default();
    // The values of the cells of each sheet, by the column and row of each.
    let mut held: BTreeMap<String, Placed<Shown>> = BTreeMap::new();
    let mut hold = |sheet: &str, cell: &str, shown: Shown| -> Result<()> {
        let place = excel::cell_coordinate(cell)?;
        match held.get_mut(sheet) {
            Some(cells) => cells.push((place, shown)),
            None => {
                held.insert(sheet.to_owned(), vec![(place, shown)]);
            }
        }
        Ok(())
    };
    for (index, entry) in inspected.entries().enumerate() {
        let entry = entry.json();
        let Some(field) = inspected.content.get(index) else {
            continue;
        };
        let value = field.value.clone();
        let font = field.font.clone();
        match (
            entry["writeback"].as_str(),
            mapping_target(&entry["target"])?,
        ) {
            (Some("formula"), Some(MappingTarget::Cell { sheet, cell })) => {
                let before = cells
                    .get(sheet, cell)
                    .and_then(|c| c.formula())
                    .map(|f| json!(format!("={f}")));
                let font_changed = fonts.contains(&(sheet.to_owned(), cell.to_owned()));
                hold(
                    sheet,
                    cell,
                    Shown {
                        original: before.filter(|before| *before != value).map(Box::new),
                        formula: true,
                        value,
                        font,
                        font_changed,
                    },
                )?;
            }
            (_, Some(MappingTarget::Cell { sheet, cell })) => {
                let before = cells
                    .get(sheet, cell)
                    .map_or(CellValue::Null, |c| c.value());
                let font_changed = fonts.contains(&(sheet.to_owned(), cell.to_owned()));
                hold(
                    sheet,
                    cell,
                    Shown {
                        original: (before != value).then(|| Box::new(before.to_json())),
                        formula: entry["writeback"] == "new_formula",
                        value,
                        font,
                        font_changed,
                    },
                )?;
            }
            (_, Some(MappingTarget::Shape { sheet, shape })) => {
                let before = shapes.get(&(sheet, shape)).copied().unwrap_or(&Value::Null);
                let font_changed = fonts.contains(&(sheet.to_owned(), shape.to_owned()));
                content.shapes.insert(
                    (sheet.to_owned(), shape.to_owned()),
                    Shown {
                        original: (*before != value).then(|| Box::new(before.clone())),
                        formula: false,
                        value,
                        font,
                        font_changed,
                    },
                );
            }
            (
                _,
                Some(MappingTarget::InsertionRow {
                    sheet, insertion, ..
                }),
            )
            | (
                _,
                Some(MappingTarget::InsertionColumn {
                    sheet, insertion, ..
                }),
            ) if !value.is_null() => content.additions.push(Addition {
                sheet: sheet.to_owned(),
                operation: insertion.to_owned(),
                field: entry["field"].as_str().unwrap_or_default().to_owned(),
                value,
            }),
            _ => {}
        }
    }
    content.cells = held
        .into_iter()
        .map(|(sheet, cells)| (sheet, SheetCells::new(cells)))
        .collect();
    Ok(content)
}

/// Each of a sheet's cells with its column and row.
type Placed<T> = Vec<((u32, u32), T)>;

/// The cells of an extraction by sheet name and place, to find each by its
/// address. Held as the place and index of each: by sheet name and address,
/// those of a large sheet took as much as the values of its content.
struct CellsByPlace<'a> {
    sheets: BTreeMap<&'a str, (&'a crate::extraction::Cells, Placed<u32>)>,
}

impl<'a> CellsByPlace<'a> {
    fn new(extraction: &'a Extraction) -> Result<Self> {
        let mut sheets = BTreeMap::new();
        for sheet in &extraction.sheets {
            let mut places = Vec::with_capacity(sheet.cells.len());
            for cell in &sheet.cells {
                let place = excel::cell_coordinate(cell.address())?;
                places.push((place, u32::try_from(cell.index())?));
            }
            places.sort_unstable_by_key(|(place, _)| *place);
            // A sheet names each of its cells once; of two, the later is found.
            places.dedup_by(|later, earlier| {
                let same = later.0 == earlier.0;
                if same {
                    earlier.1 = earlier.1.max(later.1);
                }
                same
            });
            sheets.insert(string(&sheet["name"])?, (&sheet.cells, places));
        }
        Ok(Self { sheets })
    }

    /// The cell `address` of `sheet`.
    fn get(&self, sheet: &str, address: &str) -> Option<crate::extraction::Cell<'a>> {
        let (cells, places) = self.sheets.get(sheet)?;
        let place = excel::cell_coordinate(address).ok()?;
        let at = places
            .binary_search_by_key(&place, |(place, _)| *place)
            .ok()?;
        cells.get(places[at].1 as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The places of a body are those of its elements as the page lists
    /// them, with what its diagrams and check boxes hold, as the page reads.
    #[test]
    fn the_body_places_are_read_past_the_tables() {
        let text = "elements:
- text: 見出し
- table:
    columns:
    - 項目
    rows:
    - 項目: 1
- diagram:
    shapes:
    - id: s2
      text: 箱
- blank: null
- checkbox:
    text: 済
    checked: true
- table:
    columns: []
    rows: []
page_id: sheet-1
";
        let places = body_places(text).unwrap();
        let body = parse(text, false).unwrap();
        let elements = body["elements"].as_array().unwrap();
        assert_eq!(places.tables, vec![1, 5]);
        assert_eq!(places.diagrams, vec![(2, elements[2]["diagram"].clone())]);
        assert_eq!(
            places.checkboxes,
            vec![(4, elements[4]["checkbox"].clone())]
        );
        assert!(
            body_places(
                "elements:
- text: a # note
"
            )
            .is_err()
        );
    }
}
