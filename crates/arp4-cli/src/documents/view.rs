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
            return self.view_markdown(id, proposal, &dir);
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
        self.ensure_original(&inspected)?;
        let shapes = shapes.transpose()?;
        let unknown = self.unknown_results(&dir, &inspected, true)?;
        let content = shown(&inspected, &unknown)?;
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
        let mut saved = json!({"state":"saved","document_id":id,"view":out,
            "pages":inspected.extraction.sheets.len(),"differences":differences});
        if document.operations > 0 {
            // A proposal has no export of its own.
            let first = if proposal {
                "once the proposal is adopted, "
            } else {
                ""
            };
            saved["not_drawn"] = json!({"operations":document.operations,
            "message":format!(
                "the view draws the original where it lies, with the values and fonts of the content: the recorded operations (documents operations list) are not drawn, neither formats and rules nor pictures, shapes and moved or deleted rows; the values of inserted rows and columns are listed after each page. To see the document with them, {first}{} writes and renders it",
                suggest("documents export", &[id], "--reviewer <your-own-name> --out")
            )});
        }
        Ok(saved)
    }

    /// The Markdown view of the document in `dir`: its content in reading
    /// order, the images named by their files among its records, and the
    /// values and fonts the content changes listed after its pages.
    fn view_markdown(&self, id: &str, proposal: bool, dir: &Path) -> Result<Value> {
        let (inspected, layout) = self.inspect_laid_out(dir)?;
        let inspected = &inspected;
        let operations = excel_operations(inspected)?;
        let telling = self.telling(dir, inspected, &operations)?;
        let document = self.read_through(id, dir, inspected, &layout, &telling)?;
        let content = shown(inspected, &HashMap::default())?;
        let note = |shown: &Shown, original: Option<String>| {
            let mut note = vec![];
            if let Some(original) = original {
                note.push(format!("原本: {original}"));
            }
            if shown.font_changed {
                note.push("フォントを変更".to_owned());
            }
            note.join(" / ")
        };
        // The cells changed, by sheet and row, each where it is now, then the
        // shapes. One an operation deletes since is not in the document.
        let mut changes = vec![];
        for (sheet, held) in &content.cells {
            let mut cells = vec![];
            for (column, row, shown) in held.iter() {
                if !shown.changed() {
                    continue;
                }
                let original = format!("{}{row}", excel::column_name(column)?);
                let Some(at) = telling.map.map_point(sheet, &original)? else {
                    continue;
                };
                cells.push((at, original, shown));
            }
            cells.sort_by_key(|((column, row), ..)| (*row, *column));
            for ((column, row), original, shown) in cells {
                let place = format!("{}{row}", excel::column_name(column)?);
                let value = telling.told(sheet, (column, row), &shown.value, shown.formula)?;
                let before = shown.original.as_ref().map(|before| {
                    telling
                        .formats
                        .cells
                        .get(sheet, &original)
                        .and_then(|cell| {
                            excel::number_format::told(
                                before,
                                cell.number_format(),
                                telling.date1904,
                            )
                        })
                        .unwrap_or_else(|| crate::transform::plain(before))
                });
                changes.push(crate::transform::Change {
                    place: format!("{sheet} {place}"),
                    value,
                    note: note(shown, before),
                });
            }
        }
        for ((sheet, place), shown) in &content.shapes {
            if shown.changed() {
                let before = shown.original.as_ref();
                changes.push(crate::transform::Change {
                    place: format!("{sheet} {place}"),
                    value: crate::transform::plain(&shown.value),
                    note: note(shown, before.map(|before| crate::transform::plain(before))),
                });
            }
        }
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

    /// The inspection of the document in `dir` with its layout, which its
    /// content pages are read through by.
    fn inspect_laid_out(&self, dir: &Path) -> Result<(Inspection, Layout)> {
        let keep = inspection::Keep {
            layout: true,
            ..inspection::Keep::default()
        };
        let (inspected, kept) = self.inspect_layout(dir, false, &Planned::new(), &keep)?;
        Ok((inspected, kept.layout.context("layout kept")?))
    }

    /// The number formats of the blank cells of the original of `inspected`,
    /// not read yet; none when that original has changed or is missing.
    pub(super) fn blank_formats(&self, inspected: &Inspection) -> BlankCells {
        let path = inspected.meta["source"]["path"]
            .as_str()
            .filter(|_| inspected.source_current)
            .and_then(|path| under(&self.root, path).ok());
        BlankCells::Unread(path)
    }

    /// What a reader is told of the content of `inspected`, in `dir`, after
    /// the `operations`, all it has.
    fn telling<'a>(
        &self,
        dir: &Path,
        inspected: &'a Inspection,
        operations: &'a (Vec<excel::StructuralOperation>, Vec<excel::FormatOperation>),
    ) -> Result<Telling<'a>> {
        let unknown = self.unknown_results(dir, inspected, false)?;
        let mut telling = Telling::new(dir, inspected, operations, self.blank_formats(inspected))?;
        telling.unknown = held_places(inspected, &unknown)?;
        Ok(telling)
    }

    /// The document in `dir` as its content pages give it, in the order a
    /// reader goes through them, each formula and value as `telling` tells it.
    fn read_through(
        &self,
        id: &str,
        dir: &Path,
        inspected: &Inspection,
        layout: &Layout,
        telling: &Telling<'_>,
    ) -> Result<crate::transform::Document> {
        let source = string(&inspected.meta["source"]["path"])?;
        let format = source
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_lowercase())
            .unwrap_or_default();
        // The sheets of the extraction by name: their order and state.
        let mut sheets: HashMap<&str, (usize, bool)> = HashMap::default();
        for (n, sheet) in inspected.extraction.sheets.iter().enumerate() {
            let hidden = sheet["state"]
                .as_str()
                .is_some_and(|state| state != "visible");
            sheets.insert(string(&sheet["name"])?, (n, hidden));
        }
        let mut pages = vec![];
        for (page, file) in &inspected.page_files {
            let text = fs::read_to_string(dir.join(file))
                .with_context(|| format!("read the content page {file}"))?;
            let mut content = crate::document_body::Content::read(&text)
                .with_context(|| format!("content page {file}"))?;
            content.elements = telling
                .page(page, layout.sheet(page)?, content.elements)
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
            date1904: telling.date1904,
        })
    }

    /// Writes the content of the adopted document `id`, or of its proposal,
    /// as a new file `out` of `format` (one of [`crate::transform::FORMATS`]),
    /// and returns what the format left out. Nothing else is written.
    pub fn transform(&self, id: &str, proposal: bool, format: &str, out: &Path) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let (inspected, layout) = self.inspect_laid_out(&dir)?;
        let operations = excel_operations(&inspected)?;
        let telling = self.telling(&dir, &inspected, &operations)?;
        let document = self.read_through(id, &dir, &inspected, &layout, &telling)?;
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
        let known: BTreeSet<String> = adopted.union(&proposed).cloned().collect();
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
                    .filter(|id| !proposal || proposed.contains(*id))
                    .map(|id| (id, proposal || !adopted.contains(id))),
            );
        }
        for name in named {
            let Some(scope) = self.scope_among(name, &known) else {
                failed.push(json!({"document_id":name,"reason":self.no_scope(name)?.0}));
                continue;
            };
            let before = targets.len();
            for id in known.iter().filter(|id| super::within(id, &scope)) {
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
                    failed.push(import::failure(id, &error));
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

/// The operations recorded on a workbook that move its cells, and those that
/// format them; none for a document of another format.
pub(super) fn excel_operations(
    inspected: &Inspection,
) -> Result<(Vec<excel::StructuralOperation>, Vec<excel::FormatOperation>)> {
    if !identity::is_excel(&inspected.extraction) {
        return Ok(Default::default());
    }
    let recorded = inspected.mappings["operations"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let sheets = &inspected.extraction.sheets;
    Ok((
        excel::parse_operations(recorded, sheets)?,
        excel::parse_format_operations(recorded, sheets)?,
    ))
}

/// The block, row and column a content page holds a value at.
type HeldAt = (String, String, String);

/// The number formats of the cells of an original that hold nothing. Few
/// documents have a value put into one, so the original is opened for the
/// first that is asked for.
pub(super) enum BlankCells {
    Unread(Option<PathBuf>),
    Read(Option<Box<excel::ShownFormats<'static>>>),
}

impl BlankCells {
    /// The number format of the blank cell `at` of `sheet`, `General` when
    /// the original is not there to be read.
    fn format(&mut self, sheet: &str, at: (u32, u32)) -> Result<String> {
        if let Self::Unread(path) = self {
            let read = path
                .take()
                .map(|path| -> Result<_> {
                    let raw = crate::data::read_original(&path)?;
                    Ok(Box::new(excel::ShownFormats::of_file(&raw)?))
                })
                .transpose()?;
            *self = Self::Read(read);
        }
        match self {
            Self::Read(Some(formats)) => Ok(formats.of(sheet, at)?.unwrap_or("General").to_owned()),
            _ => Ok("General".to_owned()),
        }
    }
}

/// The number formats the cells of a workbook have after its operations,
/// read of the extraction, and of the original for cells holding nothing.
pub(super) struct NumberFormatsNow<'a> {
    traced: excel::NumberFormats<'a>,
    cells: CellsByPlace<'a>,
    blank: std::cell::RefCell<BlankCells>,
    /// The sheet of the original each copied one was made of.
    copied: HashMap<&'a str, &'a str>,
}

impl<'a> NumberFormatsNow<'a> {
    /// Those of the workbook `inspected` after the `structural` and format
    /// operations, all it has. Reads every cell: made once for a document.
    pub(super) fn new(
        inspected: &'a Inspection,
        (structural, formats): &'a (Vec<excel::StructuralOperation>, Vec<excel::FormatOperation>),
        blank: BlankCells,
    ) -> Result<Self> {
        Ok(Self {
            traced: excel::NumberFormats::new(structural, formats)?,
            cells: CellsByPlace::new(&inspected.extraction)?,
            blank: std::cell::RefCell::new(blank),
            copied: inspected.mappings["operations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|operation| operation["kind"] == "copy_sheet")
                .filter_map(|copy| Some((copy["name"].as_str()?, copy["from"].as_str()?)))
                .collect(),
        })
    }

    /// The number format of the cell the operations leave at `at`.
    pub(super) fn of(&self, sheet: &str, at: (u32, u32)) -> Result<Cow<'a, str>> {
        Ok(match self.traced.of(sheet, at)? {
            excel::FormatSource::Given(code) => Cow::Borrowed(code),
            excel::FormatSource::Cell(column, row) => {
                let cell = if column == 0 || row == 0 {
                    None
                } else {
                    let address = format!("{}{row}", excel::column_name(column)?);
                    self.cells.get(sheet, &address)
                };
                match cell {
                    Some(cell) => Cow::Borrowed(cell.number_format()),
                    None => {
                        let sheet = self.copied.get(sheet).copied().unwrap_or(sheet);
                        Cow::Owned(self.blank.borrow_mut().format(sheet, (column, row))?)
                    }
                }
            }
        })
    }
}

/// What a reader is told of the values of a document beside what its content
/// pages write: the formulas with their references where the cells they name
/// are now, and the numbers, dates and texts as their number formats show
/// them.
struct Telling<'a> {
    map: excel::CoordinateMap<'a>,
    formats: NumberFormatsNow<'a>,
    formulas: HashMap<(String, String), ShownFormula>,
    date1904: bool,
    /// The formulas told otherwise than written, by page and place.
    moved: HashMap<&'a str, HashMap<HeldAt, String>>,
    /// The number format of each value one shows otherwise, with what a
    /// reader is told where that differs from the value, by page and place.
    shown: HashMap<&'a str, HashMap<HeldAt, (String, Option<String>)>>,
    /// The results that are not known now, which are told as nothing: a
    /// formula is told as it is written.
    unknown: HeldPlaces,
}

impl<'a> Telling<'a> {
    /// What the content of `inspected`, in `dir`, holds after `operations`.
    /// Reads every entry: made once for a document.
    fn new(
        dir: &Path,
        inspected: &'a Inspection,
        operations: &'a (Vec<excel::StructuralOperation>, Vec<excel::FormatOperation>),
        blank: BlankCells,
    ) -> Result<Self> {
        let (structural, _) = operations;
        let mut telling = Self {
            map: excel::CoordinateMap::new(structural),
            formats: NumberFormatsNow::new(inspected, operations, blank)?,
            formulas: if structural.is_empty() {
                HashMap::default()
            } else {
                shown_formulas(dir, inspected, structural)?
            },
            date1904: inspected.extraction["date1904"] == true,
            moved: HashMap::default(),
            shown: HashMap::default(),
            unknown: HashMap::default(),
        };
        if !identity::is_excel(&inspected.extraction) {
            return Ok(telling);
        }
        for (index, entry) in inspected.entries().enumerate() {
            let Some(field) = inspected.content.get(index) else {
                continue;
            };
            // The formula of an array is not written back, and moves as others.
            let own = matches!(entry.writeback()?, "formula" | "new_formula");
            let formula = own || entry.block()? == "formulas";
            // Nothing is told otherwise of a formula while no cell moves,
            // nor of a value that is neither a number nor a text.
            if formula && structural.is_empty()
                || !matches!(field.value, Value::Number(_) | Value::String(_))
            {
                continue;
            }
            let (Some(target), Some(position)) = (entry.target()?, entry.position()?) else {
                continue;
            };
            let (sheet, at) = match &target {
                MappingTarget::Cell { sheet, cell } => {
                    (*sheet, telling.map.map_point(sheet, cell)?)
                }
                MappingTarget::InsertionRow { sheet, .. }
                | MappingTarget::InsertionColumn { sheet, .. } => {
                    let sheet = *sheet;
                    let address = target.shown_at(structural)?;
                    let at = address.map(|a| excel::cell_coordinate(&a)).transpose()?;
                    (sheet, at)
                }
                MappingTarget::Shape { .. } => continue,
            };
            let Some(at) = at else {
                continue;
            };
            let page = entry.page()?;
            let place = (
                entry.block()?.to_owned(),
                position.row.to_owned(),
                position.column.to_owned(),
            );
            if formula {
                let told = match field.value.as_str() {
                    Some(text) if !own => {
                        let text = text.strip_prefix('=').unwrap_or(text);
                        format!("={}", excel::rewrite_formula(text, sheet, structural)?)
                    }
                    _ => telling.told(sheet, at, &field.value, true)?,
                };
                if field.value != *told {
                    telling.moved.entry(page).or_default().insert(place, told);
                }
                continue;
            }
            let format = telling.formats.of(sheet, at)?;
            if format.is_empty() || format.eq_ignore_ascii_case("general") {
                continue;
            }
            let told = excel::number_format::told(&field.value, &format, telling.date1904);
            if field.value.is_number() || told.is_some() {
                let shown = (format.into_owned(), told);
                telling.shown.entry(page).or_default().insert(place, shown);
            }
        }
        Ok(telling)
    }

    /// What a reader is told of `value`, which the cell the operations leave
    /// at `at` of `sheet` holds, as a formula or not.
    fn told(&self, sheet: &str, at: (u32, u32), value: &Value, formula: bool) -> Result<String> {
        if formula {
            let address = format!("{}{}", excel::column_name(at.0)?, at.1);
            if let Some(shown) = self.formulas.get(&(sheet.to_owned(), address)) {
                return Ok(format!("={}", shown.now));
            }
            return Ok(crate::transform::plain(value));
        }
        Ok(
            excel::number_format::told(value, &self.formats.of(sheet, at)?, self.date1904)
                .unwrap_or_else(|| crate::transform::plain(value)),
        )
    }

    /// The elements `written` of the content page `page`, laid out by
    /// `sheet`, with what is told of their values beside them.
    fn page(
        &self,
        page: &str,
        sheet: &LayoutSheet,
        written: Vec<crate::document_body::BodyElement>,
    ) -> Result<Vec<crate::document_body::BodyElement>> {
        use crate::document_body::Item;
        use crate::transform::Held;
        let lookup = identity::SheetLookup::new(sheet, page);
        let (moved, shown) = (self.moved.get(page), self.shown.get(page));
        let unknown = self.unknown.get(page);
        let diagrams = diagrams::of(sheet)?;
        let mut told =
            crate::document_body::retold(written, &sheet.metadata, &diagrams, |item, value| {
                let formula = match item {
                    Item::Element(element) => element["type"] == "formula",
                    Item::Cell(cell) => cell.get("formula").is_some(),
                };
                let any = if formula {
                    moved.is_some()
                } else {
                    shown.is_some() || unknown.is_some()
                };
                let place = if any {
                    match lookup.binding(item.id()?)? {
                        Ok((block, row, column)) => lookup
                            .place(&block, &row, &column)?
                            .map(|(row, column)| (block, row, column)),
                        Err(_) => None,
                    }
                } else {
                    None
                };
                let Some(place) = place else {
                    return Ok(Held::mark(value, formula, None));
                };
                if formula {
                    let told = moved.and_then(|moved| moved.get(&place));
                    let value = told.map_or(value, |told| json!(told));
                    return Ok(Held::mark(value, true, None));
                }
                if unknown.is_some_and(|unknown| unknown.contains(&place)) {
                    return Ok(Value::Null);
                }
                Ok(Held::mark(
                    value,
                    false,
                    shown.and_then(|shown| shown.get(&place)),
                ))
            })?;
        // A table names its columns by their identities: the letters they had
        // when imported, and for an inserted one its operation, also once
        // that is written to the original.
        let mut letters = HashMap::default();
        for (id, column) in sheet.axis("columns").iter() {
            if let Some(position) = column.position {
                let letter = excel::column_name(u32::try_from(position)?)?;
                if letter != id.as_str() {
                    letters.insert(id.as_str(), letter);
                }
            }
        }
        if !letters.is_empty() {
            for element in told.iter_mut().filter(|element| element.kind == "table") {
                crate::transform::name_columns(&mut element.value, &letters);
            }
        }
        Ok(told)
    }
}

/// The values and fonts the content of `inspected` gives the cells and
/// shapes of its original, each with the original's where it differs.
/// The results of `unknown` ([`Store::unknown_results`]) are told as such,
/// those of rows and columns deleted too, which the content has no more.
fn shown(inspected: &Inspection, unknown: &HashMap<String, HashSet<String>>) -> Result<Content> {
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
    let mut gone: HashMap<&str, HashSet<&str>> = (unknown.iter())
        .map(|(sheet, cells)| (&**sheet, cells.iter().map(|cell| &**cell).collect()))
        .collect();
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
        // The formula of an array is not written back, and is one no less.
        let writeback = match entry["writeback"].as_str() {
            Some("excluded") if entry["block"] == "formulas" => Some("formula"),
            writeback => writeback,
        };
        let is_unknown =
            |sheet: &str, cell: &str| unknown.get(sheet).is_some_and(|cells| cells.contains(cell));
        let target = mapping_target(&entry["target"])?;
        if let Some(MappingTarget::Cell { sheet, cell }) = &target
            && let Some(gone) = gone.get_mut(&**sheet)
        {
            gone.remove(&**cell);
        }
        match (writeback, target) {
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
                        unknown: is_unknown(sheet, cell),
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
                        unknown: is_unknown(sheet, cell),
                        value: if is_unknown(sheet, cell) {
                            Value::Null
                        } else {
                            value
                        },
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
                        unknown: false,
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
    let gone = (gone.into_iter())
        .flat_map(|(sheet, cells)| cells.into_iter().map(move |cell| (sheet, cell)));
    for (sheet, cell) in gone {
        let formula = cells.get(sheet, cell).and_then(|cell| cell.formula());
        hold(
            sheet,
            cell,
            Shown {
                original: None,
                formula: formula.is_some(),
                unknown: true,
                value: formula.map_or(Value::Null, |text| json!(format!("={text}"))),
                font: None,
                font_changed: false,
            },
        )?;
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
    use super::super::sheet_edit::Position;
    use super::super::test_project::*;
    use super::*;

    /// A result the original holds is told as the value now by no reading once
    /// a cell it is calculated from is given another: a formula is told as it
    /// is written, and a cell an array formula fills as holding nothing. One
    /// nothing changed is told on.
    #[test]
    fn a_result_a_pending_edit_makes_another_is_told_as_none() {
        let project = Project::workbook(&arrays());
        let store = &project.store;
        let view = |format| {
            let view = store.view(BOOK, false, format).unwrap();
            let text = fs::read_to_string(view["view"].as_str().unwrap()).unwrap();
            (view["differences"].as_u64().unwrap(), text)
        };
        // An array formula is no difference of itself.
        let (differences, html) = view(ViewFormat::Html);
        assert_eq!(differences, 0);
        assert!(html.contains("<span>14</span>") && html.contains("<span>要</span>"));
        project
            .values(json!([{"sheet":"S","cell":"A3","before":7,"after":1}]))
            .unwrap();
        // Read first, when no other reading has kept what is not known.
        let (elements, _) = store.elements_on(BOOK, false, &[]).unwrap();
        let elements = elements.to_string();
        assert!(
            !elements.contains(r#""value":14"#) && elements.contains(r#""value":72"#),
            "{elements}"
        );
        let (differences, html) = view(ViewFormat::Html);
        assert_eq!(differences, 1);
        for (held, told) in [
            ("10", false),
            ("14", false),
            ("要", true),
            ("72", true),
            ("=IF(A3&gt;3,&quot;要&quot;,&quot;不要&quot;)", true),
            ("=IF(A2&gt;3,&quot;要&quot;,&quot;不要&quot;)", false),
        ] {
            assert_eq!(
                html.contains(&format!("<span>{held}</span>")),
                told,
                "{held}"
            );
        }
        let (_, markdown) = view(ViewFormat::Markdown);
        let written = project.temp.path().join("written.md");
        store.transform(BOOK, false, "md", &written).unwrap();
        for text in [&markdown, &fs::read_to_string(&written).unwrap()] {
            assert!(!text.contains("14") && text.contains("72"), "{text}");
        }
        let read = project.read("S");
        assert!(
            !read.iter().any(|cell| cell.starts_with("B3=")) && read.contains(&"E3=72".to_owned()),
            "{read:?}"
        );

        // The rows beside an insertion tell their formulas, where they are.
        let planned = |id: &str, row: &str| {
            let after = Position::After(row.to_owned());
            project.insert_rows(id, after, 1).unwrap()["neighbors"].take()
        };
        assert_eq!(planned("first", "4")["above"]["values"]["E"], Value::Null);
        assert_eq!(
            planned("second", "1")["below"]["values"],
            json!({"A":5,"B":"=A3:A4*2","C":"=IF(A3>3,\"要\",\"不要\")","E":"={1;2;3}"}),
        );
        let (_, markdown) = view(ViewFormat::Markdown);
        assert!(markdown.contains("`=A3:A4*2`"), "{markdown}");

        // Which results are left the changed original does not tell.
        let project = Project::workbook(&arrays());
        project
            .values(json!([{"sheet":"S","cell":"A3","before":7,"after":1}]))
            .unwrap();
        fs::write(project.original(BOOK), book("<sheetData/>").bytes()).unwrap();
        let read = project.read("S");
        assert!(!read.iter().any(|cell| cell.contains("72")), "{read:?}");
    }

    /// The page shows the rows the edits delete, whose results nothing tells
    /// any more: their formulas are shown as they are written.
    #[test]
    fn a_formula_of_a_row_deleted_is_shown_itself() {
        let project = Project::workbook(&book(
            r#"<sheetData><row r="1"><c r="A1"><v>3</v></c><c r="B1"><f>A1+1</f><v>4</v></c></row><row r="2"><c r="A2"><v>5</v></c></row><row r="3"><c r="B3"><f>A1*2</f><v>76</v></c></row></sheetData>"#,
        ));
        project
            .values(json!([{"sheet":"S","cell":"A1","before":3,"after":1}]))
            .unwrap();
        project.delete_rows("op", "3", 1).unwrap();
        let view = project.store.view(BOOK, false, ViewFormat::Html).unwrap();
        let html = fs::read_to_string(view["view"].as_str().unwrap()).unwrap();
        assert!(!html.contains("<span>76</span>"), "{html}");
        assert!(html.contains("<span>=A1*2</span>"), "{html}");
    }

    /// A formula the original holds no result for, as one export wrote, is
    /// shown as it is written.
    #[test]
    fn a_formula_without_a_result_is_shown_itself() {
        let project = Project::workbook(&book(
            r#"<sheetData><row r="1"><c r="A1"><v>3</v></c><c r="B1"><f>A1*2</f></c></row></sheetData>"#,
        ));
        let view = project.store.view(BOOK, false, ViewFormat::Html).unwrap();
        let html = fs::read_to_string(view["view"].as_str().unwrap()).unwrap();
        assert_eq!(view["differences"], 0);
        assert!(html.contains("<span>=A1*2</span>"), "{html}");
    }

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
