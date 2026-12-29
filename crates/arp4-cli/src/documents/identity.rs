//! Private grid projection for writeback. Persisted bodies are document elements;
//! all grid identities and physical positions live in layout.yml.
use super::elements::Name;
use super::*;

/// The version of `layout.yml`: font tables, rows and columns as runs of
/// identities in the order of their keys, visuals as their kinds, and no stored bindings, orders, groups, positions,
/// merges, placements, blank row counts, extraction notes, document ID or original hash,
/// which follow from the element IDs, keys, pending operations, metadata,
/// extraction and `document.yml`. The element metadata leaves out what
/// [`elements::complete`] gives back: the IDs of tables, records and blanks,
/// a table's columns, a table cell's column and spans. A table keeps its
/// records as lines of row and column identities ([`stored_tables`]) and the
/// tree its body shows (its heading records, the headings its keys are from,
/// its categories, each record's parent and its marks), but no roles or headers, which
/// [`elements::interpret`] gives from the structure interpretation. An element keeps no font that is the font of the
/// extraction cell it was imported from ([`inherited_fonts`]), and empty lists
/// and maps are left out.
pub(super) const LAYOUT_VERSION: &str = "14";

/// The bytes stored for `layout`, whose rows and columns have keys in
/// `extraction`. The rows and columns are stored as runs of identities by their
/// keys ([`stored_axis`]): their positions follow from the keys and the pending
/// operations ([`update`]), so recording an operation does not rewrite the rows
/// or columns after it, and applying one rewrites a run or two. Merges and the
/// placement of visuals follow from the extraction and the operations
/// ([`elements::geometry`]) and the notes from the extraction ([`notes`]); a
/// visual keeps the kind and text key a body is checked against. The element
/// metadata is stored without what [`load`] gives back ([`LAYOUT_VERSION`]),
/// with the digest of what is stored. The layout is turned into its stored
/// form in place, as its element metadata has an entry per cell.
pub(super) fn stored(mut layout: Layout, extraction: &Extraction) -> Result<Vec<u8>> {
    // Formulas are stored where their cells are under the whole rows and
    // columns; cells shifted within a band are placed as they are read.
    let placed = layout.operations.clone();
    place_formulas(&mut layout, &placed, false)?;
    let Layout {
        fields: mut layout,
        sheets: typed,
        operations,
        ..
    } = layout;
    if layout["history"].as_array().is_some_and(Vec::is_empty) {
        layout
            .as_object_mut()
            .context("layout must be an object")?
            .remove("history");
    }
    let stored_sheet = |(page, mut typed): (String, LayoutSheet)| -> Result<(String, Value)> {
        // Compared below with what the stored form reads back as.
        let current = cfg!(debug_assertions).then(|| typed.clone());
        let inherited = inherited_fonts(&typed, extraction, &operations)?;
        table_cells(&mut typed, |cell| {
            for derived in ["column", "row_span", "column_span"] {
                cell.remove(derived);
            }
            Ok(())
        })?;
        // The font tables the element metadata refers to now.
        let current_fonts = typed["fonts"].take();
        let mut fonts = elements::Fonts::default();
        font_holders(&mut typed.metadata, |id, holder| {
            let font = elements::table_font(&current_fonts, &holder.font())?.clone();
            if *inherited.get(id).unwrap_or(&Value::Null) == font {
                holder.remove("font");
            } else if font.is_null() {
                holder.insert("font", Value::Null);
            } else {
                holder.insert("font", fonts.add(&font));
            }
            Ok(())
        })?;
        typed["fonts"] = Value::Array(fonts.list);
        for element in &mut typed.metadata {
            match element {
                // The records' IDs go with their rows ([`stored_tables`]).
                Meta::Table { fields, .. } => {
                    fields.remove("id");
                    fields.remove_columns();
                }
                Meta::Other(fields) if fields["type"] == "blank" => {
                    fields
                        .as_object_mut()
                        .context("element must be an object")?
                        .remove("id");
                }
                // A text or formula element stores all its members.
                Meta::Text(_) | Meta::Other(_) => {}
            }
        }
        let LayoutSheet {
            fields: mut sheet,
            metadata,
            rows,
            columns,
            ..
        } = typed;
        sheet["element_metadata"] = stored_tables(metadata)?;
        sheet["metadata_sha256"] = json!(crate::data::hash_encoded(&sheet["element_metadata"]));
        if let Some(current) = &current {
            let mut restored = sheet.clone();
            let metadata = expand_tables(restored["element_metadata"].take())?;
            restored
                .as_object_mut()
                .context("layout sheet must be an object")?
                .remove("element_metadata");
            let mut restored = LayoutSheet {
                fields: restored,
                metadata,
                rows: rows.clone(),
                columns: columns.clone(),
                diagrams: Default::default(),
                readings: Default::default(),
            };
            restore_metadata(&mut restored, &inherited)?;
            ensure!(
                resolved(&restored)? == resolved(current)?,
                "layout of {page} cannot be read back as stored"
            );
        }
        if let Some(sheet) = sheet.as_object_mut() {
            for derived in ["notes", "merges"] {
                sheet.remove(derived);
            }
        }
        for visual in sheet["visuals"]
            .as_object_mut()
            .context("layout visuals missing")?
            .values_mut()
        {
            let mut kept = json!({"kind": visual["kind"]});
            if let Some(key) = visual.get("text_key") {
                kept["text_key"] = key.clone();
            }
            *visual = kept;
        }
        // The rows and columns pending deletions remove keep their identities
        // until applied: the correction journal names cells of the extraction
        // by them.
        let withdrawn = sheet
            .as_object_mut()
            .and_then(|sheet| sheet.remove(WITHDRAWN))
            .unwrap_or_else(|| json!({}));
        for (name, axis, rows) in [("rows", &rows, true), ("columns", &columns, false)] {
            let mut keys: BTreeMap<&str, &str> = axis
                .iter()
                .map(|(id, entry)| (id.as_str(), entry.key.as_str()))
                .collect();
            for (id, entry) in withdrawn[name].as_object().into_iter().flatten() {
                keys.insert(id, string(&entry["key"])?);
            }
            sheet[name] = stored_axis(&keys, rows)?;
        }
        if let Some(sheet) = sheet.as_object_mut() {
            sheet.retain(|key, value| {
                !(DEFAULTS.contains(&key.as_str())
                    && (value.as_object().is_some_and(serde_json::Map::is_empty)
                        || value.as_array().is_some_and(Vec::is_empty)))
            });
        }
        Ok((page, sheet))
    };
    let sheets = crate::data::shared_out(
        typed.into_iter().collect(),
        |(_, sheet)| sheet.rows.iter().count(),
        stored_sheet,
    );
    layout["sheets"] = Value::Object(sheets.into_iter().collect::<Result<_>>()?);
    serialized(Path::new("layout.yml"), &layout)
}

/// The members of a layout sheet left out when empty.
const DEFAULTS: [&str; 4] = ["formulas", "visuals", "fonts", "block_titles"];

/// The member of a loaded layout sheet that holds, by axis, the identities
/// pending deletions removed, which [`stored`] keeps.
const WITHDRAWN: &str = "withdrawn";

/// The row key `r<n>` or column letters of `position`.
fn name_of(position: u32, rows: bool) -> Result<String> {
    if rows {
        Ok(format!("r{position}"))
    } else {
        excel::column_name(position)
    }
}

/// The stored form of the identities of an axis: in the order of the keys they
/// have in the extraction, as runs. `r1..r12` is the identities r1 to r12 at
/// the rows of the same numbers, `r13..r38 +1` those one row further on, and
/// `ins-1=r13` an identity naming no row number with its key. An identity that
/// an insertion not yet applied adds has no key in the extraction and is left
/// out: [`update`] adds it again from the operation.
fn stored_axis(keys: &BTreeMap<&str, &str>, rows: bool) -> Result<Value> {
    let mut keyed = BTreeMap::new();
    for (&id, &key) in keys {
        match excel::original_line(key, rows) {
            Some(position) => ensure!(keyed.insert(position, id).is_none(), "duplicate layout key"),
            None => ensure!(key == id, "layout key {key} names no position"),
        }
    }
    let mut runs = vec![];
    // The run being written: its first and last identity number and offset.
    let mut run: Option<(u32, u32, i64)> = None;
    let close = |run: Option<(u32, u32, i64)>, runs: &mut Vec<String>| -> Result<()> {
        if let Some((first, last, offset)) = run {
            let mut text = name_of(first, rows)?;
            if last > first {
                text = format!("{text}..{}", name_of(last, rows)?);
            }
            if offset != 0 {
                text = format!("{text} {offset:+}");
            }
            runs.push(text);
        }
        Ok(())
    };
    for (position, id) in keyed {
        match excel::original_line(id, rows) {
            Some(number) => {
                let offset = i64::from(position) - i64::from(number);
                match run {
                    Some((first, last, o)) if o == offset && last + 1 == number => {
                        run = Some((first, number, offset));
                    }
                    _ => {
                        close(run.take(), &mut runs)?;
                        run = Some((number, number, offset));
                    }
                }
            }
            None => {
                close(run.take(), &mut runs)?;
                runs.push(format!("{id}={}", name_of(position, rows)?));
            }
        }
    }
    close(run, &mut runs)?;
    Ok(json!(runs))
}

/// The identities of the rows and columns of each sheet of an expanded
/// `layout`, at the positions their keys name in the extraction it belongs to:
/// how its correction journal names cells. An identity an insertion not yet
/// applied adds has no such position.
pub(super) fn axes(layout: &Layout) -> Result<crate::document_structure::Axes> {
    sheet_axes(
        layout
            .sheets
            .values()
            .map(|sheet| (&sheet["name"], &sheet.rows, &sheet.columns)),
    )
}

/// The [`axes`] of the layout sheets `sheets`, each its name, rows and columns.
fn sheet_axes<'a>(
    sheets: impl Iterator<Item = (&'a Value, &'a Lines, &'a Lines)>,
) -> Result<crate::document_structure::Axes> {
    let mut axes = crate::document_structure::Axes::default();
    for (name, rows, columns) in sheets {
        let mut lines = [vec![], vec![]];
        for (line, (axis, rows)) in lines.iter_mut().zip([(rows, true), (columns, false)]) {
            for (id, entry) in axis.iter() {
                if let Some(position) = excel::original_line(&entry.key, rows) {
                    line.push((position, id.as_str()));
                }
            }
        }
        let [rows, columns] = lines;
        axes.insert(string(name)?, rows, columns)?;
    }
    Ok(axes)
}

/// The [`axes`] of the layout stored in `dir`, before its pending operations,
/// and the digest of the stored rows and columns of each sheet they are read
/// from: what besides the extraction and the correction journal decides the
/// structure interpretation.
pub(super) fn stored_axes(
    dir: &Path,
    planned: &Planned,
) -> Result<(crate::document_structure::Axes, String)> {
    read_stored(dir, planned)?.axes()
}

/// A stored layout read and checked against its contract, with what the
/// stored form leaves out of its rows, columns and sheets in place ([`Stored::parse`]),
/// and the digest of its rows and columns as they are stored ([`stored_axes`]).
pub(super) struct Stored {
    layout: Layout,
    axes_digest: String,
}

/// The JSON pointer of an element of the element metadata of a sheet in the
/// contract of a stored layout.
const STORED_ELEMENT: &str =
    "/properties/sheets/additionalProperties/properties/element_metadata/items";

impl Stored {
    /// The stored layout `text`, read and checked against its contract with
    /// the element metadata of each sheet taken apart an element at a time,
    /// as a page of a large document has an element for each of its texts,
    /// and a layout made whole as JSON first took several times the room of
    /// the elements it holds. Each element is checked against its part of
    /// the contract, and the rest of the layout, without them, against the
    /// whole; the element metadata of each sheet is checked against its
    /// digest. The tables are given back with their records ([`expand_element`]),
    /// each row and column with its key, for [`update`] to place, and the
    /// empty history, formulas, visuals, fonts and block titles in place.
    /// [`restore_metadata`] completes the element metadata once the rows and
    /// columns are placed.
    fn parse(text: &str) -> Result<Self> {
        let mut reader = YamlReader::new(text)?;
        let mut fields = serde_json::Map::new();
        let mut metadata: BTreeMap<String, (Vec<Meta>, String)> = BTreeMap::new();
        match reader.node(0)? {
            YamlNode::Mapping => {
                while let Some(key) = reader.key()? {
                    let node = reader.node(1)?;
                    let value = match (key.as_ref(), node) {
                        ("sheets", YamlNode::Mapping) => {
                            Value::Object(stored_sheets(&mut reader, &mut metadata)?)
                        }
                        (_, node) => reader.value(node, 1)?,
                    };
                    ensure!(
                        fields.insert(key.into_owned(), value).is_none(),
                        "YAML: duplicate key"
                    );
                }
            }
            node => {
                let value = reader.value(node, 0)?;
                validate("document-layout", &value)?;
                bail!("layout must be an object");
            }
        }
        reader.end()?;
        let mut layout = Value::Object(fields);
        // The elements are checked already, each as it was read.
        validate("document-layout", &layout)?;
        if layout.get("history").is_none() {
            layout["history"] = json!([]);
        }
        let Some(Value::Object(stored)) = layout
            .as_object_mut()
            .context("layout must be an object")?
            .remove("sheets")
        else {
            bail!("layout sheets missing");
        };
        let mut axes = BTreeMap::new();
        let mut sheets = BTreeMap::new();
        for (page, mut sheet) in stored {
            let members = sheet
                .as_object_mut()
                .context("layout sheet must be an object")?;
            members.remove("element_metadata");
            let digest = members.remove("metadata_sha256");
            let (metadata, read) = metadata.remove(&page).context("element metadata missing")?;
            ensure!(
                digest.as_ref().and_then(Value::as_str) == Some(read.as_str()),
                "element structure differs from bindings; use structure-save or row/column operations"
            );
            let stored_rows = members.remove("rows").context("layout rows missing")?;
            let stored_columns = members
                .remove("columns")
                .context("layout columns missing")?;
            let rows = expand_axis(&stored_rows, true)?;
            let columns = expand_axis(&stored_columns, false)?;
            axes.insert(
                string(&sheet["name"])?.to_owned(),
                json!([stored_rows, stored_columns]),
            );
            for (member, empty) in [
                ("formulas", json!({})),
                ("visuals", json!({})),
                ("fonts", json!([])),
                ("block_titles", json!({})),
            ] {
                if sheet.get(member).is_none() {
                    sheet[member] = empty;
                }
            }
            sheets.insert(
                page,
                LayoutSheet {
                    fields: sheet,
                    metadata,
                    rows,
                    columns,
                    diagrams: Default::default(),
                    readings: Default::default(),
                },
            );
        }
        Ok(Self {
            layout: Layout {
                fields: layout,
                sheets,
                operations: Default::default(),
                placements: Default::default(),
                pictures: Default::default(),
                readings: Default::default(),
            },
            axes_digest: crate::data::hash_encoded(&Value::Object(axes.into_iter().collect())),
        })
    }

    /// The rows and columns of each sheet by its name, with the digest of
    /// them as they are stored: what [`stored_axes`] gives.
    pub(super) fn axes(&self) -> Result<(crate::document_structure::Axes, String)> {
        let sheets = self
            .layout
            .sheets
            .values()
            .map(|sheet| (&sheet.fields["name"], &sheet.rows, &sheet.columns));
        Ok((sheet_axes(sheets)?, self.axes_digest.clone()))
    }
}

/// The sheets of a stored layout `reader` reads, each element of the element
/// metadata of a sheet checked against its part of the contract and expanded
/// as it is read into `metadata`, with its digest, by page, and the sheet
/// left with no elements.
fn stored_sheets(
    reader: &mut YamlReader<'_>,
    metadata: &mut BTreeMap<String, (Vec<Meta>, String)>,
) -> Result<serde_json::Map<String, Value>> {
    let mut sheets = serde_json::Map::new();
    while let Some(page) = reader.key()? {
        let page = page.into_owned();
        let node = reader.node(2)?;
        let sheet = match node {
            YamlNode::Mapping => {
                let mut sheet = serde_json::Map::new();
                while let Some(member) = reader.key()? {
                    let node = reader.node(3)?;
                    let value = match (member.as_ref(), node) {
                        ("element_metadata", YamlNode::Sequence) => {
                            let mut digest = crate::data::ArrayDigest::new();
                            let mut elements = vec![];
                            while let Some(item) = reader.item(4)? {
                                let value = reader.value(item, 4)?;
                                let at =
                                    format!("/sheets/{page}/element_metadata/{}", elements.len());
                                crate::data::validate_part(
                                    "document-layout",
                                    STORED_ELEMENT,
                                    &at,
                                    &value,
                                )?;
                                digest.push(&value);
                                elements.push(expand_element(value)?);
                            }
                            metadata.insert(page.clone(), (elements, digest.finish()));
                            json!([])
                        }
                        (_, node) => reader.value(node, 3)?,
                    };
                    ensure!(
                        sheet.insert(member.into_owned(), value).is_none(),
                        "YAML: duplicate key"
                    );
                }
                Value::Object(sheet)
            }
            node => reader.value(node, 2)?,
        };
        ensure!(sheets.insert(page, sheet).is_none(), "YAML: duplicate key");
    }
    Ok(sheets)
}

/// The text of the layout stored in `dir`, as planned.
fn stored_text(dir: &Path, planned: &Planned) -> Result<String> {
    Ok(match planned.get("layout.yml") {
        Some(Some(bytes)) => String::from_utf8(bytes.clone())?,
        _ => {
            let path = dir.join("layout.yml");
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?
        }
    })
}

/// The layout stored in `dir`, as planned, read and checked against its
/// contract ([`Stored::parse`]): once for an inspection, which takes the axes
/// and the layout of it.
pub(super) fn read_stored(dir: &Path, planned: &Planned) -> Result<Stored> {
    stored_text(dir, planned)
        .and_then(|text| Stored::parse(&text).context("layout.yml"))
        .context("Document element bindings missing; re-import the original")
}

/// The row, column and cell operations the layout of `dir` names: those
/// applied to the original and those recorded. Reads the whole layout.
pub(super) fn applied_operations(dir: &Path) -> Result<Vec<Value>> {
    let layout = read_stored(dir, &Planned::new())?.layout;
    Ok(array(&layout["history"])?.clone())
}

/// The identities of an axis with their keys, from its [`stored_axis`] form.
fn expand_axis(stored: &Value, rows: bool) -> Result<Lines> {
    let mut entries = vec![];
    let mut add = |id: String, key: String| -> Result<()> {
        entries.push((
            Short::new(&id),
            Line {
                key: Short::new(&key),
                position: None,
            },
        ));
        Ok(())
    };
    for item in array(stored)? {
        let item = string(item)?;
        if let Some((id, key)) = item.split_once('=') {
            member_identifier(id)?;
            ensure!(
                excel::original_line(key, rows).is_some(),
                "layout key {key} names no position"
            );
            add(id.to_owned(), key.to_owned())?;
            continue;
        }
        let (names, offset) = match item.split_once(' ') {
            Some((names, offset)) => (names, offset.parse::<i64>()?),
            None => (item, 0),
        };
        let (first, last) = names.split_once("..").unwrap_or((names, names));
        let (Some(first), Some(last)) = (
            excel::original_line(first, rows),
            excel::original_line(last, rows),
        ) else {
            bail!("invalid layout run {item}");
        };
        ensure!(first <= last, "reversed layout run {item}");
        for number in first..=last {
            let position = u32::try_from(i64::from(number) + offset)
                .ok()
                .filter(|position| *position > 0)
                .with_context(|| format!("layout run {item} leaves the sheet"))?;
            add(name_of(number, rows)?, name_of(position, rows)?)?;
        }
    }
    Lines::of(entries)
}

/// The notes on what the extraction leaves out, which every page of its
/// document shows.
fn notes(extraction: &Extraction) -> Value {
    let note = extraction["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["code"] == "R001")
        .map_or(json!(""), |f| f["message"].clone());
    json!({"title":"未抽出・注意事項","text":note})
}

/// The table elements of the element `metadata` of a page as they are stored:
/// each record as one line naming the identity of its row and those of the
/// columns of its cells, which make the cells' IDs (`r7 B..J`, `r8 B ins-1`),
/// the cells with a formula mark, a font, a tree mark or a category by their
/// IDs, and the row of each record's parent, or the category it is in, by the
/// record's row. [`expand_tables`] gives
/// them back.
fn stored_tables(metadata: Vec<Meta>) -> Result<Value> {
    let mut stored = Vec::with_capacity(metadata.len());
    for element in metadata {
        let (mut element, rows) = match element {
            Meta::Table { fields, rows } => (Value::Object(fields.into_map()), rows),
            other => {
                stored.push(other.into_value());
                continue;
            }
        };
        let mut lines = vec![];
        let mut marked = serde_json::Map::new();
        let mut parents = serde_json::Map::new();
        let mut notes = vec![];
        let mut record_rows = HashMap::default();
        for row in &rows {
            let first = row
                .cells
                .first()
                .context("table record without cells")?
                .id()?;
            if let (Some(id), Some((axis, _))) = (row.id(), elements::cell_axes(first)) {
                record_rows.insert(id.to_owned(), axis);
            }
        }
        for row in rows {
            // Its title and notes, by the IDs of their cells.
            if let Some(description) = elements::Description::of(&row) {
                for mut cell in row.cells {
                    let id = cell.remove("id").context("table cell ID missing")?;
                    let id = string(&id)?.to_owned();
                    match description {
                        elements::Description::Title => element["title"] = json!(id),
                        elements::Description::Note => notes.push(json!(id)),
                    }
                    if !cell.is_empty() {
                        marked.insert(id, Value::Object(cell.into_map()));
                    }
                }
                continue;
            }
            let mut record = None;
            let mut columns = vec![];
            let parent = row.parent().map(str::to_owned);
            for mut cell in row.cells {
                let id = cell.remove("id").context("table cell ID missing")?;
                let id = string(&id)?.to_owned();
                let (row, column) = elements::cell_axes(&id)
                    .filter(|(row, column)| {
                        member_identifier(row).is_ok()
                            && member_identifier(column).is_ok()
                            && elements::cell_id(row, column) == id
                    })
                    .with_context(|| format!("table cell {id} names no row and column"))?;
                ensure!(
                    record.get_or_insert_with(|| row.clone()) == &row,
                    "table record of {id} holds cells of two rows"
                );
                columns.push(column);
                if !cell.is_empty() {
                    marked.insert(id, Value::Object(cell.into_map()));
                }
            }
            let record = record.context("table record without cells")?;
            lines.push(json!(format!("{record} {}", column_runs(&columns)?)));
            if let Some(parent) = parent.as_deref() {
                if element["categories"].get(parent).is_some() {
                    parents.insert(record, json!(parent));
                } else {
                    let parent = record_rows
                        .get(parent)
                        .with_context(|| format!("parent {parent} is no record of the table"))?;
                    parents.insert(record, json!(parent));
                }
            }
        }
        if let Some(categories) = element.get_mut("categories").and_then(Value::as_object_mut) {
            let keys: BTreeSet<String> = categories.keys().cloned().collect();
            for entry in categories.values_mut() {
                if let Some(parent) = entry["parent"].as_str()
                    && !keys.contains(parent)
                {
                    let row = record_rows
                        .get(parent)
                        .with_context(|| format!("parent {parent} is no record of the table"))?;
                    entry["parent"] = json!(row);
                }
            }
        }
        element["rows"] = json!(lines);
        if !notes.is_empty() {
            element["notes"] = Value::Array(notes);
        }
        if !marked.is_empty() {
            element["cells"] = Value::Object(marked);
        }
        if !parents.is_empty() {
            element["parents"] = Value::Object(parents);
        }
        stored.push(element);
    }
    Ok(Value::Array(stored))
}

/// The column identities of a stored record, separated by spaces, three or
/// more columns named by consecutive letters as their first and last (`B..J`).
fn column_runs(columns: &[String]) -> Result<String> {
    let mut items = vec![];
    let mut i = 0;
    while i < columns.len() {
        let mut j = i;
        if let Some(first) = excel::original_line(&columns[i], false) {
            while j + 1 < columns.len()
                && excel::original_line(&columns[j + 1], false)
                    == Some(first + u32::try_from(j + 1 - i)?)
            {
                j += 1;
            }
        }
        if j >= i + 2 {
            items.push(format!("{}..{}", columns[i], columns[j]));
        } else {
            items.extend(columns[i..=j].iter().cloned());
        }
        i = j + 1;
    }
    Ok(items.join(" "))
}

/// The table elements of stored element `metadata` with each record's cells
/// in place, the cells their [`stored_tables`] line names with their formula
/// marks and fonts.
fn expand_tables(metadata: Value) -> Result<Vec<Meta>> {
    let Value::Array(stored) = metadata else {
        bail!("element metadata missing");
    };
    stored.into_iter().map(expand_element).collect()
}

/// An element of stored element metadata, a table with its records' cells in
/// place ([`expand_tables`]).
fn expand_element(mut value: Value) -> Result<Meta> {
    if value["type"] != "table" {
        return Meta::from_value(value);
    }
    let element = value.as_object_mut().context("table must be an object")?;
    let mut marked = match element.remove("cells") {
        Some(Value::Object(marked)) => marked,
        Some(_) => bail!("table cells must be a map"),
        None => serde_json::Map::new(),
    };
    let mut parents = match element.remove("parents") {
        Some(Value::Object(parents)) => parents,
        Some(_) => bail!("table parents must be a map"),
        None => serde_json::Map::new(),
    };
    let categories = match element.get_mut("categories") {
        Some(Value::Object(categories)) => {
            let keys: BTreeSet<String> = categories.keys().cloned().collect();
            for entry in categories.values_mut() {
                if let Some(parent) = entry["parent"].as_str()
                    && !keys.contains(parent)
                {
                    entry["parent"] = json!(elements::token("record", &[parent]));
                }
            }
            keys
        }
        Some(_) => bail!("table categories must be a map"),
        None => BTreeSet::new(),
    };
    // The title and notes follow the records, the title first.
    let mut written = vec![];
    if let Some(title) = element.remove("title") {
        written.push((elements::Description::Title, title));
    }
    if let Some(notes) = element.remove("notes") {
        for note in array(&notes)? {
            written.push((elements::Description::Note, note.clone()));
        }
    }
    let lines = element.remove("rows").context("table rows missing")?;
    let mut rows = vec![];
    for line in array(&lines)? {
        let mut items = string(line)?.split(' ');
        let record = items.next().context("table record missing")?;
        let mut cells = vec![];
        for item in items {
            let columns = match item.split_once("..") {
                Some((first, last)) => {
                    let (Some(first), Some(last)) = (
                        excel::original_line(first, false),
                        excel::original_line(last, false),
                    ) else {
                        bail!("invalid table columns {item}");
                    };
                    ensure!(first < last, "reversed table columns {item}");
                    (first..=last)
                        .map(|column| name_of(column, false))
                        .collect::<Result<Vec<_>>>()?
                }
                None => vec![item.to_owned()],
            };
            for column in columns {
                let id = elements::cell_id(record, &column);
                let mut cell = match marked.remove(&id) {
                    Some(cell) => MetaCell::from_value(cell)?,
                    None => MetaCell::default(),
                };
                cell.set_id(id);
                cells.push(cell);
            }
        }
        ensure!(!cells.is_empty(), "table record {record} has no cells");
        let mut row = MetaRow::new(cells);
        if let Some(parent) = parents.remove(record) {
            let parent = string(&parent)?;
            row.set_parent(if categories.contains(parent) {
                json!(parent)
            } else {
                json!(elements::token("record", &[parent]))
            });
        }
        rows.push(row);
    }
    for (description, id) in written {
        let id = string(&id)?;
        let mut cell = match marked.remove(id) {
            Some(cell) => MetaCell::from_value(cell)?,
            None => MetaCell::default(),
        };
        cell.set_id(id);
        let mut row = MetaRow::new(vec![cell]);
        row.set_id(elements::token(description.name(), &[id]));
        row.set_description(description);
        rows.push(row);
    }
    if let Some(id) = marked.keys().next() {
        bail!("table cell {id} is in no record of its table");
    }
    if let Some(record) = parents.keys().next() {
        bail!("table parent of {record} is for no record of its table");
    }
    Meta::table(value, rows)
}

/// Calls `visit` with each table cell of the element metadata of a layout
/// `sheet`.
fn table_cells(
    sheet: &mut LayoutSheet,
    mut visit: impl FnMut(&mut MetaCell) -> Result<()>,
) -> Result<()> {
    for element in &mut sheet.metadata {
        for row in element.records_mut().into_iter().flatten() {
            for cell in &mut row.cells {
                visit(cell)?;
            }
        }
    }
    Ok(())
}

/// The members of an element or table cell that can have a font, as
/// [`font_holders`] gives them.
pub(super) enum Holder<'a> {
    Element(&'a mut MetaText),
    Cell(&'a mut MetaCell),
}

impl Holder<'_> {
    /// The font, null for none.
    pub(super) fn font(&self) -> Cow<'_, Value> {
        self.has_font().unwrap_or(Cow::Owned(Value::Null))
    }

    /// The font, null or not, if the holder has one.
    pub(super) fn has_font(&self) -> Option<Cow<'_, Value>> {
        match self {
            Self::Element(element) => element.get("font").map(Cow::Borrowed),
            Self::Cell(cell) => cell.font(),
        }
    }

    pub(super) fn insert(&mut self, key: &str, value: Value) {
        match self {
            Self::Element(element) => {
                element.insert(key, value);
            }
            Self::Cell(cell) => {
                cell.insert(key, value);
            }
        }
    }

    pub(super) fn remove(&mut self, key: &str) {
        match self {
            Self::Element(element) => {
                element.remove(key);
            }
            Self::Cell(cell) => {
                cell.remove(key);
            }
        }
    }
}

/// Calls `visit` with the ID and the members of each element and table cell
/// of the element `metadata` of a page that can have a font, in order.
fn font_holders(
    metadata: &mut [Meta],
    mut visit: impl FnMut(&str, &mut Holder<'_>) -> Result<()>,
) -> Result<()> {
    for element in metadata {
        match element {
            Meta::Text(element) => {
                let id = string(&element["id"])?.to_owned();
                visit(&id, &mut Holder::Element(element))?;
            }
            Meta::Table { rows, .. } => {
                for row in rows {
                    for cell in &mut row.cells {
                        let id = cell.id()?.to_owned();
                        visit(&id, &mut Holder::Cell(cell))?;
                    }
                }
            }
            Meta::Other(_) => {}
        }
    }
    Ok(())
}

/// The font each cell of a layout `sheet` has from the cell of the extraction
/// it names by the keys of its row and column, by element ID: the font import
/// gives it. A sheet the extraction does not hold once under its name, such
/// as a copied slide, has none, nor does a sheet an operation adds, which not
/// every reading of the extraction shows, or a row or column inserted.
fn inherited_fonts<'e>(
    sheet: &LayoutSheet,
    extraction: &'e Extraction,
    operations: &[excel::StructuralOperation],
) -> Result<Inherited<'e>> {
    let sources: Vec<_> = extraction
        .sheets
        .iter()
        .filter(|source| source["name"] == sheet["name"] && source["added_by"].is_null())
        .collect();
    let [source] = sources.as_slice() else {
        return Ok(Inherited::default());
    };
    // The number of the row or column each identity's key names, of the
    // identity a number is last found for: a cell is placed by its address.
    let numbers = |axis: &str, rows: bool| -> HashMap<String, u32> {
        let mut identities = HashMap::default();
        for (id, entry) in sheet.axis(axis).iter() {
            if let Some(position) = excel::original_line(&entry.key, rows) {
                identities.insert(position, id.as_str());
            }
        }
        identities
            .into_iter()
            .map(|(position, id)| (id.to_owned(), position))
            .collect()
    };
    let mut cells = vec![];
    // A cell shifted within a band is at the row and column it ends in.
    let name = string(&source["name"])?;
    let shifted = shifts_cells(name, operations);
    let own = sheet_operations(name, operations);
    for (at, cell) in source.cells.iter().enumerate() {
        let font = crate::extraction::font(source, cell)?;
        if font.is_null() {
            continue;
        }
        let (column, row) = if shifted {
            let Some((row, column)) = shifted_place(name, cell.address(), &own)? else {
                continue;
            };
            let (Some(row), Some(column)) = (
                excel::original_line(&row, true),
                excel::original_line(&column, false),
            ) else {
                continue;
            };
            (column, row)
        } else {
            excel::coordinate(cell.address())?
        };
        cells.push((place_key(row, column), at as u32, font));
    }
    cells.sort_unstable_by_key(|&(key, at, _)| (key, at));
    Ok(Inherited {
        rows: numbers("rows", true),
        columns: numbers("columns", false),
        cells,
    })
}

/// The row and column numbers of a cell, as one number in their order.
fn place_key(row: u32, column: u32) -> u64 {
    (u64::from(row) << 32) | u64::from(column)
}

/// The fonts of [`inherited_fonts`]: the cells of the extraction with a font
/// in the order of their places, found by the row and column the ID of a cell
/// of the layout names, as a large sheet has a cell for each of its values,
/// and a map of their IDs took several times their room.
#[derive(Default)]
struct Inherited<'e> {
    rows: HashMap<String, u32>,
    columns: HashMap<String, u32>,
    /// The place, number and font of each cell with a font, in order.
    cells: Vec<(u64, u32, &'e Value)>,
}

impl<'e> Inherited<'e> {
    /// The font of the element or cell `id`, of the last cell of the
    /// extraction at its place.
    fn get(&self, id: &str) -> Option<&'e Value> {
        if self.cells.is_empty() {
            return None;
        }
        let (row, column) = elements::cell_axes(id)?;
        if elements::cell_id(&row, &column) != id {
            return None;
        }
        let key = place_key(*self.rows.get(&row)?, *self.columns.get(&column)?);
        let end = self.cells.partition_point(|&(at, ..)| at <= key);
        let &(at, _, font) = self.cells.get(end.checked_sub(1)?)?;
        (at == key).then_some(font)
    }
}

/// Puts back in place what [`stored`] leaves out of the element metadata of
/// a layout `sheet` whose rows and columns are placed: the fonts, an element
/// without one taking the font it has from the extraction (`inherited`), and
/// what [`elements::complete`] gives.
fn restore_metadata(sheet: &mut LayoutSheet, inherited: &Inherited<'_>) -> Result<()> {
    let stored = sheet["fonts"].as_array().cloned().unwrap_or_default();
    let mut fonts = elements::Fonts::default();
    let mut metadata = std::mem::take(&mut sheet.metadata);
    font_holders(&mut metadata, |id, holder| {
        let font = match holder.has_font().as_deref() {
            None => inherited.get(id).map_or(Value::Null, Value::clone),
            Some(Value::Null) => Value::Null,
            Some(index) => {
                let index = index.as_u64().context("font index must be a number")?;
                usize::try_from(index)
                    .ok()
                    .and_then(|index| stored.get(index))
                    .with_context(|| format!("unknown font index {index}"))?
                    .clone()
            }
        };
        if font.is_null() {
            holder.remove("font");
        } else {
            holder.insert("font", fonts.add(&font));
        }
        Ok(())
    })?;
    elements::complete(sheet, &mut metadata)?;
    sheet.metadata = metadata;
    sheet["fonts"] = Value::Array(fonts.list);
    Ok(())
}

/// The element metadata of a layout `sheet` with each font in place of its
/// index, to compare metadata whatever order their font tables have.
fn resolved(sheet: &LayoutSheet) -> Result<Vec<Meta>> {
    let mut metadata = sheet.metadata.clone();
    font_holders(&mut metadata, |_, holder| {
        let font = elements::table_font(&sheet["fonts"], &holder.font())?.clone();
        if font.is_null() {
            holder.remove("font");
        } else {
            holder.insert("font", font);
        }
        Ok(())
    })?;
    Ok(metadata)
}

/// The stored layout `text` with its rows and columns placed under the
/// pending `operations` of the same version, as [`load`] places them with
/// the `extraction` of that version, and its element metadata complete. Its
/// elements keep only the fonts stored.
pub(super) fn placed(text: &str, extraction: &Extraction, mappings: &Value) -> Result<Layout> {
    let mut layout = Stored::parse(text).context("layout.yml")?.layout;
    layout.readings = std::sync::Arc::new(super::visual_readings::Readings::of(
        extraction,
        &mappings["interpretation"],
    )?);
    place(&mut layout, extraction, &mappings["operations"], false)?;
    Ok(layout)
}

/// Places the rows and columns of an expanded `layout` under the pending
/// `operations`, with the merges and visuals the `extraction` gives under
/// them, and completes its element metadata ([`restore_metadata`]); with
/// `inherit`, an element without a font stored takes the font of the
/// extraction cell it was imported from.
fn place(
    layout: &mut Layout,
    extraction: &Extraction,
    operations: &Value,
    inherit: bool,
) -> Result<()> {
    let operated = operated_extraction(extraction, operations)?;
    layout.placements = std::sync::Arc::new(excel::parse_place_operations(
        array(operations)?,
        &operated.sheets,
    )?);
    layout.pictures = std::sync::Arc::new(excel::parse_picture_operations(
        array(operations)?,
        &operated.sheets,
    )?);
    let operations = excel::parse_operations(array(operations)?, &operated.sheets)?;
    arrange(layout, &operated, &operations)?;
    for sheet in layout.sheets.values_mut() {
        let inherited = if inherit {
            inherited_fonts(sheet, extraction, &layout.operations)?
        } else {
            Inherited::default()
        };
        restore_metadata(sheet, &inherited)?;
    }
    Ok(())
}

/// Places the rows and columns of `layout` under the pending `operations`
/// ([`update`]), with the rows and columns cells shifted within a band reach
/// ([`shifted_identities`]), and the merges and visuals the `operated`
/// extraction gives under them.
pub(super) fn arrange(
    layout: &mut Layout,
    operated: &Extraction,
    operations: &[excel::StructuralOperation],
) -> Result<()> {
    let placed = layout.operations.clone();
    place_formulas(layout, &placed, false)?;
    update(layout, operations)?;
    shifted_identities(layout, operated, operations)?;
    place_formulas(layout, operations, true)?;
    elements::geometry(layout, operated, operations)?;
    layout.operations = std::sync::Arc::new(operations.to_vec());
    Ok(())
}

pub(super) fn is_excel(extraction: &Extraction) -> bool {
    extraction["parser"]
        .as_str()
        .is_some_and(|p| p.contains(";cells/"))
}

pub(super) fn page_id(sheet: &Value, index: usize) -> String {
    sheet["page"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("sheet-{}", index + 1))
}

pub(super) fn initial(extraction: &Extraction) -> Result<Layout> {
    let mut sheets = BTreeMap::new();
    for (index, sheet) in extraction.sheets.iter().enumerate() {
        sheets.insert(page_id(&sheet.fields, index), initial_sheet(sheet)?);
    }
    let layout = Layout {
        fields: json!({"schema_version":LAYOUT_VERSION,"history":[]}),
        sheets,
        operations: Default::default(),
        placements: Default::default(),
        pictures: Default::default(),
        readings: Default::default(),
    };
    check_axes(&layout)?;
    Ok(layout)
}

/// The layout of a page before its content is encoded: its rows, columns and
/// formulas by their positions in the extraction `sheet`. Every row and column
/// up to the last cell has an identity, so they are stored as one run each.
pub(super) fn initial_sheet(sheet: &Sheet) -> Result<LayoutSheet> {
    {
        let mut formulas = json!({});
        let (mut max_column, mut max_row) = (0, 0);
        for cell in &sheet.cells {
            let (column, row) = excel::coordinate(cell.address())?;
            max_row = max_row.max(row);
            max_column = max_column.max(column);
            if cell.kind() == CellKind::Formula {
                formulas[cell.id()] =
                    json!({"row":format!("r{row}"),"column":excel::column_name(column)?});
            }
        }
        // Made at once ([`Lines::of`]): a large sheet has a row for each of
        // its texts.
        let line = |key: &str, position: u32| {
            let line = Line {
                key: Short::new(key),
                position: Some(u64::from(position)),
            };
            (Short::new(key), line)
        };
        let rows = Lines::of(
            (1..=max_row)
                .map(|row| line(&format!("r{row}"), row))
                .collect(),
        )?;
        let columns = Lines::of(
            (1..=max_column)
                .map(|column| Ok(line(&excel::column_name(column)?, column)))
                .collect::<Result<_>>()?,
        )?;
        let mut initial = json!({"name":sheet["name"],"fonts":[],"notes":{},"merges":sheet["merges"],"block_titles":{},"visuals":{}});
        initial["formulas"] = formulas;
        Ok(LayoutSheet {
            fields: initial,
            metadata: vec![],
            rows,
            columns,
            diagrams: Default::default(),
            readings: Default::default(),
        })
    }
}

/// Checks that the rows and columns of every sheet have valid identities and
/// unique keys and positions. Their order follows from the positions and is
/// not stored.
pub(super) fn check_axes(layout: &Layout) -> Result<()> {
    for sheet in layout.sheets.values() {
        for axis in [&sheet.rows, &sheet.columns] {
            let mut positions = BTreeSet::new();
            let mut keys = BTreeSet::new();
            for (id, entry) in axis.iter() {
                member_identifier(id)?;
                ensure!(keys.insert(entry.key.as_str()), "duplicate layout key");
                let position = entry.position.context("layout position missing")?;
                ensure!(positions.insert(position), "duplicate layout position");
            }
        }
    }
    Ok(())
}

pub(super) fn load(dir: &Path, extraction: &Extraction, planned: &Planned) -> Result<Layout> {
    load_stored(read_stored(dir, planned)?, dir, extraction, planned)
}

/// [`load`] of the layout `stored` [`read_stored`] read of `dir`.
pub(super) fn load_stored(
    stored: Stored,
    dir: &Path,
    extraction: &Extraction,
    planned: &Planned,
) -> Result<Layout> {
    let mut ordered = stored.layout;
    let notes = notes(extraction);
    for sheet in ordered.sheets.values_mut() {
        sheet["notes"] = notes.clone();
    }
    let mappings = complete_mappings(read_planned(
        "mappings.yml",
        &dir.join("mappings.yml"),
        planned,
        "mappings",
    )?);
    // The pages write what is read of the visuals under the interpretation.
    // The interpretation is of the original's sheets: a view with the sheets
    // operations add, and without those they delete, has others in their places.
    let view = extraction
        .sheets
        .iter()
        .any(|sheet| sheet["page"].is_string());
    let original = (view && super::visual_readings::read(extraction, &mappings["interpretation"]))
        .then(|| crate::extraction::read_record(dir))
        .transpose()?;
    ordered.readings = std::sync::Arc::new(super::visual_readings::Readings::of(
        original.as_ref().unwrap_or(extraction),
        &mappings["interpretation"],
    )?);
    place(&mut ordered, extraction, &mappings["operations"], true)?;
    // mappings operations are the writeback authority. Project them even when
    // authored directly; the CLI saves the resulting layout atomically and
    // apply persists it through reimport. Only the current element format is accepted.
    Ok(ordered)
}

/// The identity of the row or column (`axis` "rows" or "columns") of the
/// layout `sheet` with each key: the last in order with it. The key of an
/// identity is read from the sheet itself ([`crate::documents::Lines::key`]).
fn axis_keys(sheet: &LayoutSheet, axis: &str) -> BTreeMap<String, Name> {
    sheet
        .axis(axis)
        .iter()
        .map(|(id, entry)| (entry.key.to_string(), id.as_str().into()))
        .collect()
}

/// The row and column keys of the formulas of each page, by page and by the
/// key a runtime grid names each formula by, with the operation each is
/// written after, if any.
pub(super) type FormulaPlaces = BTreeMap<String, BTreeMap<String, FormulaPlace>>;

/// The row and column keys of a formula, and the operation it is written
/// after, if any.
pub(super) type FormulaPlace = (String, String, Option<String>);

/// The row and column keys of each formula of each page of `layout`, by the
/// key a runtime grid names the formula by ([`formula_name`]): where a
/// formula given to a cell the original leaves empty, or to one an
/// operation inserts, is written.
pub(super) fn formula_places(layout: &Layout) -> Result<FormulaPlaces> {
    let mut places = BTreeMap::new();
    for (page, sheet) in &layout.sheets {
        let keyed = sheet_formula_places(page, sheet)?;
        if !keyed.is_empty() {
            places.insert(page.clone(), keyed);
        }
    }
    Ok(places)
}

/// [`formula_places`] of the page `page` alone, laid out by `sheet`.
pub(super) fn sheet_formula_places(
    page: &str,
    sheet: &LayoutSheet,
) -> Result<BTreeMap<String, FormulaPlace>> {
    let mut keyed = BTreeMap::new();
    for target in sheet["formulas"]
        .as_object()
        .into_iter()
        .flat_map(|f| f.values())
    {
        let (Some(row), Some(column)) = (
            sheet.rows.key(string(&target["row"])?),
            sheet.columns.key(string(&target["column"])?),
        ) else {
            continue;
        };
        keyed.insert(
            formula_name(page, row, column),
            (
                row.to_string(),
                column.to_string(),
                target["written_after"].as_str().map(str::to_owned),
            ),
        );
    }
    Ok(keyed)
}

/// Makes each of `cells`, by its row and column identities, a formula of the
/// page `page`: one given to a cell the original leaves empty, or to one an
/// operation inserts. One that is a formula already stays it.
pub(super) fn add_formulas<'c>(
    layout: &mut Layout,
    page: &str,
    cells: impl IntoIterator<Item = (&'c str, &'c str)>,
) -> Result<()> {
    let sheet = layout.sheet_mut(page)?;
    let formulas = sheet["formulas"]
        .as_object_mut()
        .context("layout formulas missing")?;
    let mut held: foldhash::HashSet<(String, String)> = formulas
        .values()
        .map(|target| {
            let at = |axis: &str| target[axis].as_str().unwrap_or_default().to_owned();
            (at("row"), at("column"))
        })
        .collect();
    for (row, column) in cells {
        if !held.insert((row.to_owned(), column.to_owned())) {
            continue;
        }
        let mut id = elements::token("formula", &[row, column]);
        let mut n = 2;
        while formulas.contains_key(&id) {
            id = format!("{}-{n}", elements::token("formula", &[row, column]));
            n += 1;
        }
        formulas.insert(id, json!({"row":row,"column":column}));
    }
    Ok(())
}

/// Records, for each of `formulas`, that the formula a page names by its key
/// is written as the cells stand after the operation beside it, or, with
/// none, as the original's places give them.
pub(super) fn frame_formulas<'f>(
    layout: &mut Layout,
    page: &str,
    formulas: impl IntoIterator<Item = (&'f str, Option<&'f str>)>,
) -> Result<()> {
    let keys = formula_keys(layout.sheet(page)?, page, false)?;
    let targets = layout.sheet_mut(page)?["formulas"]
        .as_object_mut()
        .context("layout formulas missing")?;
    for (key, written_after) in formulas {
        let Some(id) = keys.get(key) else {
            ensure!(
                written_after.is_none(),
                "formula {key} of {page} has no identity to keep its operation by"
            );
            continue;
        };
        let target = targets
            .get_mut(&**id)
            .and_then(Value::as_object_mut)
            .context("layout formula missing")?;
        match written_after {
            Some(operation) => {
                target.insert("written_after".into(), json!(operation));
            }
            None => {
                target.remove("written_after");
            }
        }
    }
    Ok(())
}

/// The row and column identities of the page `page` at the keys `row` and
/// `column`, when it has both.
pub(super) fn identities_at(
    layout: &Layout,
    page: &str,
    row: &str,
    column: &str,
) -> Result<Option<(String, String)>> {
    let sheet = layout.sheet(page)?;
    let (rows, columns) = (axis_keys(sheet, "rows"), axis_keys(sheet, "columns"));
    Ok(rows
        .get(row)
        .zip(columns.get(column))
        .map(|(row, column)| (row.to_string(), column.to_string())))
}

/// Takes the formulas a page names by `gone` back to empty cells.
pub(super) fn drop_formulas<'k>(
    layout: &mut Layout,
    page: &str,
    gone: impl IntoIterator<Item = &'k str>,
) -> Result<()> {
    let keys = formula_keys(layout.sheet(page)?, page, false)?;
    let formulas = layout.sheet_mut(page)?["formulas"]
        .as_object_mut()
        .context("layout formulas missing")?;
    for id in gone.into_iter().filter_map(|key| keys.get(key)) {
        formulas.remove(&**id);
    }
    Ok(())
}

/// The key a page names the formula at the row and column keys `row` and
/// `column` of the page `page` by.
pub(super) fn formula_name(page: &str, row: &str, column: &str) -> String {
    format!(
        "c-{}-{column}{}",
        page.trim_start_matches("sheet-"),
        row.trim_start_matches('r')
    )
}

/// The key of each formula of the layout `sheet` of `page` by its identity
/// (`to_runtime`), or its identity by its key.
pub(super) fn formula_keys(
    sheet: &LayoutSheet,
    page: &str,
    to_runtime: bool,
) -> Result<BTreeMap<String, Name>> {
    sheet["formulas"]
        .as_object()
        .context("layout formulas missing")?
        .iter()
        .map(|(id, target)| {
            let row = sheet
                .rows
                .key(string(&target["row"])?)
                .context("formula row identity missing")?;
            let col = sheet
                .columns
                .key(string(&target["column"])?)
                .context("formula column identity missing")?;
            let key = formula_name(page, row, col);
            Ok(if to_runtime {
                (id.clone(), key.into())
            } else {
                (key, id.as_str().into())
            })
        })
        .collect()
}

/// The identity of the row or column (`axis` "rows" or "columns") of the
/// layout `sheet` with each key: the first in order with it.
pub(super) fn key_identities(sheet: &LayoutSheet, axis: &str) -> HashMap<String, String> {
    let mut identities = HashMap::default();
    for (id, entry) in sheet.axis(axis).iter() {
        identities
            .entry(entry.key.to_string())
            .or_insert_with(|| id.to_string());
    }
    identities
}

/// What edits naming many places of the layout `sheet` of `page` look up,
/// read once for all of them rather than for each: the identity of each row
/// and column key, and, when first asked for, the element bindings and the
/// runtime keys of the formulas.
pub(super) struct SheetLookup<'a> {
    sheet: &'a LayoutSheet,
    page: &'a str,
    /// The identity of each key of the rows and of the columns: the first
    /// in order, as [`identity_of`] finds it.
    identities: std::cell::OnceCell<[HashMap<&'a str, &'a str>; 2]>,
    bindings: std::cell::OnceCell<super::elements::Bindings>,
    formulas: std::cell::OnceCell<BTreeMap<String, Name>>,
}

impl<'a> SheetLookup<'a> {
    pub(super) fn new(sheet: &'a LayoutSheet, page: &'a str) -> Self {
        Self {
            sheet,
            page,
            identities: Default::default(),
            bindings: Default::default(),
            formulas: Default::default(),
        }
    }

    /// The identity of the row (`axis` "rows") or column with `key`: the
    /// first in order with it.
    pub(super) fn identity(&self, axis: &str, key: &str) -> Option<String> {
        let identities = self.identities.get_or_init(|| {
            ["rows", "columns"].map(|axis| {
                let mut keys = HashMap::default();
                for (id, entry) in self.sheet.axis(axis).iter() {
                    keys.entry(entry.key.as_str()).or_insert(id.as_str());
                }
                keys
            })
        });
        let keys = &identities[usize::from(axis != "rows")];
        keys.get(key).map(|id| (*id).to_owned())
    }

    /// The place an element ID names, as [`super::elements::Bindings`] reads it.
    pub(super) fn binding(&self, element: &str) -> Result<Result<(String, String, String)>> {
        if self.bindings.get().is_none() {
            let _ = self
                .bindings
                .set(super::elements::Bindings::of(&self.sheet.fields)?);
        }
        Ok(self.bindings.get().unwrap().get(element))
    }

    /// The keys a runtime page has for the place `row` and `column` of
    /// `block`, as [`super::elements::Bindings`] reads the place from an
    /// element ID; None for a row or column the sheet has no identity for, as
    /// one an operation deletes.
    pub(super) fn place(
        &self,
        block: &str,
        row: &str,
        column: &str,
    ) -> Result<Option<(String, String)>> {
        Ok(match block {
            "table-1" => match (self.sheet.rows.key(row), self.sheet.columns.key(column)) {
                (Some(row), Some(column)) => Some((row.to_owned(), column.to_owned())),
                _ => None,
            },
            "formulas" => {
                if self.formulas.get().is_none() {
                    let _ = self
                        .formulas
                        .set(formula_keys(self.sheet, self.page, true)?);
                }
                self.formulas
                    .get()
                    .unwrap()
                    .get(row)
                    .map(|key| (key.to_string(), column.to_owned()))
            }
            _ => Some((row.to_owned(), column.to_owned())),
        })
    }
}

/// The version of the writer's private grid pages, values by block, row and
/// column, which content pages are encoded from and decoded to.
pub(super) const GRID_VERSION: &str = "4";

/// What [`grid`] places the values of a page by: the layout sheet of the
/// page, and the identity of each row, column and formula key of it.
pub(super) struct GridPlaces<'a> {
    pub(super) sheet: &'a LayoutSheet,
    pub(super) rows: BTreeMap<String, Name>,
    pub(super) columns: BTreeMap<String, Name>,
    pub(super) formulas: BTreeMap<String, Name>,
}

/// The [`GridPlaces`] of the page `page_id` titled `title` of `layout`.
pub(super) fn grid_places<'a>(
    layout: &'a Layout,
    page_id: &str,
    title: &Value,
) -> Result<GridPlaces<'a>> {
    let sheet = layout
        .sheets
        .get(page_id)
        .filter(|sheet| sheet["name"] == *title)
        .context("layout page mismatch")?;
    Ok(GridPlaces {
        sheet,
        rows: axis_keys(sheet, "rows"),
        columns: axis_keys(sheet, "columns"),
        formulas: formula_keys(sheet, page_id, false)?,
    })
}

/// The grid page `grid`, by the keys of the writer, by the identities of the
/// rows, columns and formulas of `layout` instead, without the formula caches
/// [`runtime_grid`] gives it: what [`super::elements::encode_grid`] reads.
pub(super) fn stored_grid(
    mut grid: super::elements::GridPage,
    layout: &Layout,
) -> Result<super::elements::GridPage> {
    ensure!(
        grid.fields["schema_version"] == GRID_VERSION,
        "Document body requires document elements"
    );
    let page_id = string(&grid.fields["page_id"])?.to_owned();
    let GridPlaces {
        sheet,
        rows,
        columns,
        formulas,
    } = grid_places(layout, &page_id, &grid.fields["title"])?;
    let name = sheet["name"].as_str().unwrap_or("sheet");
    for value in grid.values.iter_mut().filter(|v| &*v.block == "table-1") {
        value.row = rows
            .get(&*value.row)
            .with_context(|| {
                format!(
                    "unknown row identity: deleted by operations or unmapped ({name} {})",
                    value.row
                )
            })?
            .clone();
        value.column = columns
            .get(&*value.column)
            .context("unknown column identity")?
            .clone();
    }
    for value in grid.values.iter_mut().filter(|v| &*v.block == "formulas") {
        value.row = formulas
            .get(&*value.row)
            .with_context(|| {
                format!(
                    "{name}!{} is deleted or has unknown formula identity",
                    value.row.rsplit('-').next().unwrap_or(&value.row)
                )
            })?
            .clone();
    }
    // Formula caches are extraction metadata, not editable body values.
    let caches: foldhash::HashSet<(&str, &str)> = sheet["formulas"]
        .as_object()
        .context("layout formulas missing")?
        .values()
        .map(|target| Ok((string(&target["row"])?, string(&target["column"])?)))
        .collect::<Result<_>>()?;
    grid.values
        .retain(|v| &*v.block != "table-1" || !caches.contains(&(&*v.row, &*v.column)));
    grid.order();
    Ok(grid)
}

/// The grid of the content page `text` by the keys of the writer, with the
/// formula caches of a workbook, as an inspection and an edit read it: held
/// typed, as the JSON of a page took several times its values for rows of few
/// cells, and read straight into the grid when it can be.
pub(super) fn runtime_grid(
    text: &str,
    layout: &Layout,
    extraction: &Extraction,
) -> Result<super::elements::GridPage> {
    let mut grid = match super::elements::read_grid(text, layout) {
        Some(grid) => grid,
        None => super::elements::decode_grid(crate::document_body::Content::read(text)?, layout)?,
    };
    let page_id = string(&grid.fields["page_id"])?.to_owned();
    let sheet = layout
        .sheets
        .get(&page_id)
        .filter(|sheet| sheet["name"] == grid.fields["title"])
        .context("layout page mismatch")?;
    let formulas = formula_keys(sheet, &page_id, true)?;
    let name = sheet["name"].as_str().unwrap_or("sheet");
    // As grid gives them to the writer: the body's values first, then the
    // formulas. Each key is read from the sheet, not from a map of them all,
    // which for a sheet of many rows took more room than the page; a key is
    // shared by the values of its row, which follow each other, and of its
    // column.
    let mut row: Option<(Name, Name)> = None;
    let mut columns: HashMap<Name, Name> = HashMap::default();
    for value in grid.values.iter_mut().filter(|v| &*v.block == "table-1") {
        let key = match &row {
            Some((id, key)) if *id == value.row => key.clone(),
            _ => {
                let key: Name = sheet
                    .rows
                    .key(&value.row)
                    .with_context(|| {
                        format!(
                            "unknown row identity: deleted by operations or unmapped ({name} {})",
                            value.row
                        )
                    })?
                    .into();
                row = Some((value.row.clone(), key.clone()));
                key
            }
        };
        value.row = key;
        let column = match columns.get(&value.column) {
            Some(key) => key.clone(),
            None => {
                let key: Name = sheet
                    .columns
                    .key(&value.column)
                    .context("unknown column identity")?
                    .into();
                columns.insert(value.column.clone(), key.clone());
                key
            }
        };
        value.column = column;
    }
    for value in grid.values.iter_mut().filter(|v| &*v.block == "formulas") {
        value.row = formulas
            .get(&*value.row)
            .with_context(|| {
                format!(
                    "{name}!{} is deleted or has unknown formula identity",
                    value.row.rsplit('-').next().unwrap_or(&value.row)
                )
            })?
            .clone();
    }
    grid.order();
    if is_excel(extraction) {
        let source = extraction
            .sheets
            .iter()
            .enumerate()
            .find(|(index, sheet)| self::page_id(&sheet.fields, *index) == page_id)
            .map(|(_, sheet)| sheet)
            .context("missing layout sheet")?;
        // A set, looked up once per cell: a sheet may hold thousands of formulas.
        let fields: BTreeSet<Name> = formula_keys(layout.sheet(&page_id)?, &page_id, true)?
            .into_values()
            .collect();
        let mut caches = vec![];
        let body: Name = "table-1".into();
        let sheet_name = string(&source["name"])?;
        // A cell shifted within a band holds its formula where it ends.
        let shifted = shifts_cells(sheet_name, &layout.operations);
        let own = sheet_operations(sheet_name, &layout.operations);
        for cell in source
            .cells
            .iter()
            .filter(|c| c.kind() == CellKind::Formula)
        {
            let (row, column) = if shifted {
                match shifted_place(sheet_name, cell.address(), &own)? {
                    Some(place) => place,
                    None => continue,
                }
            } else {
                let (column, row) = excel::coordinate(cell.address())?;
                (format!("r{row}"), excel::column_name(column)?)
            };
            let key = if shifted {
                formula_name(&page_id, &row, &column)
            } else {
                cell.id().to_owned()
            };
            if fields.contains(key.as_str()) {
                ensure!(
                    grid.block("table-1")
                        .binary_search_by(|v| (&*v.row, &*v.column).cmp(&(&*row, &*column)))
                        .is_err(),
                    "{}!{} is not written back: formula caches belong to extraction metadata, not body YAML",
                    source["name"].as_str().unwrap_or("sheet"),
                    cell.address()
                );
                caches.push(super::elements::GridValue {
                    block: body.clone(),
                    row: row.into(),
                    column: column.into(),
                    value: cell.value().to_json(),
                    font: None,
                });
            }
        }
        if !caches.is_empty() && !grid.titles.contains_key("table-1") {
            grid.titles.insert("table-1".into(), json!("本文"));
        }
        grid.values.extend(caches);
        grid.order();
    }
    Ok(grid)
}

impl Store {
    pub(super) fn read_content(
        &self,
        dir: &Path,
        name: &str,
        extraction: &Extraction,
    ) -> Result<Value> {
        self.read_content_with(
            dir,
            name,
            extraction,
            &load(dir, extraction, &Planned::new())?,
        )
    }
    /// [`Store::read_content`] with the document's `layout` already loaded.
    pub(super) fn read_content_with(
        &self,
        dir: &Path,
        name: &str,
        extraction: &Extraction,
        layout: &Layout,
    ) -> Result<Value> {
        Ok(self
            .read_content_grid_with(dir, name, extraction, layout)?
            .to_value())
    }
    /// [`Store::read_content_with`] held typed.
    pub(super) fn read_content_grid_with(
        &self,
        dir: &Path,
        name: &str,
        extraction: &Extraction,
        layout: &Layout,
    ) -> Result<super::elements::GridPage> {
        let path = under(dir, name)?;
        let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        runtime_grid(&text, layout, extraction).with_context(|| name.to_owned())
    }
}

/// The operations of `operations` on `sheet`, found once for the many cells
/// of it [`shifted_place`] places.
pub(super) fn sheet_operations(
    sheet: &str,
    operations: &[excel::StructuralOperation],
) -> Vec<excel::StructuralOperation> {
    operations
        .iter()
        .filter(|operation| operation.sheet == sheet)
        .cloned()
        .collect()
}

/// The keys of the place (row, column) the cell `address` of `sheet` ends in
/// under `own`, the operations on the sheet ([`sheet_operations`]), none
/// when one deletes it: the keys of the row and column there, as
/// [`excel::axis_key`] names them.
pub(super) fn shifted_place(
    sheet: &str,
    address: &str,
    own: &[excel::StructuralOperation],
) -> Result<Option<(String, String)>> {
    let Some(mapped) = excel::map_coordinate(sheet, address, own)? else {
        return Ok(None);
    };
    let (column, row) = excel::coordinate(&mapped)?;
    Ok(Some((
        excel::axis_key(row, own, true)?,
        excel::axis_key(column, own, false)?,
    )))
}

/// Whether `sheet` has operations shifting cells within a band.
pub(super) fn shifts_cells(sheet: &str, operations: &[excel::StructuralOperation]) -> bool {
    operations
        .iter()
        .any(|operation| operation.sheet == sheet && !operation.whole())
}

/// Gives each sheet whose cells shift within a band the identities of the
/// rows and columns of the original its cells reach that it has none for:
/// a shift down or right may push a cell past the last row or column. The
/// formulas of shifted cells take the keys of where they end.
fn shifted_identities(
    layout: &mut Layout,
    extraction: &Extraction,
    operations: &[excel::StructuralOperation],
) -> Result<()> {
    for sheet in &extraction.sheets {
        let name = string(&sheet["name"])?;
        if !shifts_cells(name, operations) {
            continue;
        }
        let Some(layout_sheet) = layout.sheets.values_mut().find(|s| s["name"] == name) else {
            continue;
        };
        let own: Vec<excel::StructuralOperation> = operations
            .iter()
            .filter(|operation| operation.sheet == name)
            .cloned()
            .collect();
        let mut lines = KeyLines::new(layout_sheet);
        for cell in &sheet.cells {
            let Some(mapped) = excel::map_coordinate(name, cell.address(), &own)? else {
                continue;
            };
            let (column, row) = excel::coordinate(&mapped)?;
            lines.line(
                layout_sheet,
                "rows",
                &excel::axis_key(row, &own, true)?,
                row,
            );
            lines.line(
                layout_sheet,
                "columns",
                &excel::axis_key(column, &own, false)?,
                column,
            );
        }
    }
    Ok(())
}

/// The keys, by axis, of the rows and columns of the layout `sheet` pending
/// deletions removed, by identity ([`WITHDRAWN`]).
fn withdrawn_keys(sheet: &LayoutSheet) -> [HashMap<String, String>; 2] {
    ["rows", "columns"].map(|axis| {
        sheet
            .fields
            .get(WITHDRAWN)
            .and_then(|withdrawn| withdrawn[axis].as_object())
            .into_iter()
            .flatten()
            .filter_map(|(id, entry)| Some((id.clone(), entry["key"].as_str()?.to_owned())))
            .collect()
    })
}

/// The keys of the row and the column the cell now at the keys `row` and
/// `column` of the sheet `name` is in under the whole rows and columns, as
/// layout.yml stores the place of a formula: other ones for a cell the
/// operations `own` shift within a band. None for a row or column of no
/// position.
fn whole_place(
    name: &str,
    (row, column): (&str, &str),
    own: &[excel::StructuralOperation],
) -> Result<Option<(String, String)>> {
    let (Some(y), Some(x)) = (
        excel::key_position(name, row, own, true),
        excel::key_position(name, column, own, false),
    ) else {
        return Ok(None);
    };
    Ok(Some(match excel::origin_of(name, (x, y), own)? {
        excel::Origin::Original(address) => {
            let (x, y) = excel::coordinate(&address)?;
            (format!("r{y}"), excel::column_name(x)?)
        }
        excel::Origin::Inserted {
            operation,
            offset,
            across,
        } => {
            let key = format!("{operation}-{}", offset + 1);
            if own.iter().any(|o| o.id == operation && o.row_operation()) {
                (key, across)
            } else {
                (across, key)
            }
        }
    }))
}

/// Places the formulas of each sheet whose cells `operations` shift within a
/// band: with `shift`, from the rows and columns of their cells under the
/// whole rows and columns, as layout.yml stores them, to where the cells end,
/// those of the cells deleted set aside; without, back, those set aside
/// returned. A formula keeps its identity either way, and its own row or
/// column may be one deleted after the shift took its cell off it.
fn place_formulas(
    layout: &mut Layout,
    operations: &[excel::StructuralOperation],
    shift: bool,
) -> Result<()> {
    for sheet in layout.sheets.values_mut() {
        let name = string(&sheet["name"])?.to_owned();
        if !shifts_cells(&name, operations) {
            continue;
        }
        let own: Vec<excel::StructuralOperation> = operations
            .iter()
            .filter(|operation| operation.sheet == name)
            .cloned()
            .collect();
        let formulas = sheet["formulas"]
            .as_object()
            .context("layout formulas missing")?
            .clone();
        let mut lines = KeyLines::new(sheet);
        let withdrawn = withdrawn_keys(sheet);
        let withdrawn_ids = withdrawn.each_ref().map(|keys| {
            keys.iter()
                .map(|(id, key)| (key.as_str(), id))
                .collect::<HashMap<_, _>>()
        });
        let mut placed = serde_json::Map::new();
        let mut aside = serde_json::Map::new();
        for (id, target) in formulas {
            let (row, column) = (string(&target["row"])?, string(&target["column"])?);
            let (Some(row), Some(column)) = (
                (sheet.rows.key(row).map(str::to_owned)).or_else(|| withdrawn[0].get(row).cloned()),
                (sheet.columns.key(column).map(str::to_owned))
                    .or_else(|| withdrawn[1].get(column).cloned()),
            ) else {
                continue;
            };
            let place = if shift {
                let mapped = excel::cell_position(&name, &row, &column, &own)?;
                let Some(mapped) = mapped else {
                    aside.insert(id, target);
                    continue;
                };
                let (x, y) = excel::coordinate(&mapped)?;
                let row = lines.line(sheet, "rows", &excel::axis_key(y, &own, true)?, y);
                let column = lines.line(sheet, "columns", &excel::axis_key(x, &own, false)?, x);
                (row, column)
            } else {
                let Some((row, column)) = whole_place(&name, (&row, &column), &own)? else {
                    placed.insert(id, target);
                    continue;
                };
                // A row or column deleted since gave its key up, and its
                // identity names it still.
                let line = |axis: usize, key: &String| {
                    lines
                        .get(["rows", "columns"][axis], key)
                        .or_else(|| withdrawn_ids[axis].get(key.as_str()).copied())
                };
                let (Some(row), Some(column)) = (line(0, &row), line(1, &column)) else {
                    placed.insert(id, target);
                    continue;
                };
                (row.clone(), column.clone())
            };
            // The operation it is written after stays with it.
            let mut target = target;
            target["row"] = json!(place.0);
            target["column"] = json!(place.1);
            placed.insert(id, target);
        }
        if !shift {
            if let Some(set) = sheet
                .fields
                .get_mut(WITHDRAWN)
                .and_then(Value::as_object_mut)
                .and_then(|withdrawn| withdrawn.remove("formulas"))
                .and_then(|set| set.as_object().cloned())
            {
                placed.extend(set);
            }
        } else if !aside.is_empty() {
            sheet[WITHDRAWN]["formulas"] = Value::Object(aside);
        }
        sheet["formulas"] = Value::Object(placed);
    }
    Ok(())
}

/// Gives the original cell `address` of the sheet of page `page`, whose rows
/// and columns are `lines`, the row and column identities it lacks when it
/// lies past the rows and columns the extraction's cells reach, so that a
/// value or formula can be given to it, as Excel takes one in any cell: its
/// own, and those of the place cells shifted within a band leave it at. None
/// is added for a cell an operation deletes.
pub(super) fn reach_cell(
    layout: &mut Layout,
    page: &str,
    lines: &mut KeyLines,
    address: &str,
) -> Result<()> {
    let (column, row) = excel::coordinate(address)?;
    let own = (format!("r{row}"), excel::column_name(column)?);
    let name = string(&layout.sheet(page)?["name"])?.to_owned();
    let has = |lines: &KeyLines, (row, column): &(String, String)| {
        lines.get("rows", row).is_some() && lines.get("columns", column).is_some()
    };
    let shifted = shifts_cells(&name, &layout.operations);
    if !shifted && has(lines, &own) {
        return Ok(());
    }
    let operations = &layout.operations;
    let Some(mapped) = excel::map_coordinate(&name, address, operations)? else {
        return Ok(());
    };
    let (column, row) = excel::coordinate(&mapped)?;
    let mut places = vec![own];
    if shifted {
        places.push((
            excel::line_key(&name, row, operations, true)?,
            excel::line_key(&name, column, operations, false)?,
        ));
    }
    // A row or column stands where the whole ones put it, not where the cell
    // was shifted to; one deleted since the cell left it stands nowhere.
    let missing: Vec<(&str, String, u32)> = places
        .into_iter()
        .filter(|place| !has(lines, place))
        .flat_map(|(row_key, column_key)| [("rows", row_key, row), ("columns", column_key, column)])
        .map(|(axis, key, shown)| {
            let line = excel::key_position(&name, &key, operations, axis == "rows");
            (axis, key, line.unwrap_or(shown))
        })
        .collect();
    let sheet = layout.sheet_mut(page)?;
    for (axis, key, position) in missing {
        lines.line(sheet, axis, &key, position);
    }
    Ok(())
}

/// Gives the row and column `element` names, as [`KeyLines::cell`] names a
/// cell, the identities they lack on the sheet of page `page`: those of the
/// original past the rows and columns the sheet's cells reach, crossed by a
/// row or column an operation inserts.
pub(super) fn reach_element(
    layout: &mut Layout,
    page: &str,
    lines: &mut KeyLines,
    element: &str,
) -> Result<()> {
    let Some((row, column)) = super::elements::cell_axes(element) else {
        return Ok(());
    };
    for (axis, id, rows) in [("rows", row, true), ("columns", column, false)] {
        if layout.sheet(page)?.axis(axis).contains_key(&id) {
            continue;
        }
        let key = id.split('_').next().unwrap_or(&id);
        if excel::original_line(key, rows).is_none() || lines.get(axis, key).is_some() {
            continue;
        }
        let name = string(&layout.sheet(page)?["name"])?;
        if let Some(position) = excel::key_position(name, key, &layout.operations, rows) {
            lines.line(layout.sheet_mut(page)?, axis, key, position);
        }
    }
    Ok(())
}

/// The identities of the rows and columns of a layout sheet by key, the
/// first in order with each, found once for the many cells that look them up
/// and kept as [`KeyLines::line`] adds rows and columns.
pub(super) struct KeyLines([HashMap<String, String>; 2]);

impl KeyLines {
    pub(super) fn new(sheet: &LayoutSheet) -> Self {
        Self(["rows", "columns"].map(|axis| key_identities(sheet, axis)))
    }

    /// The identity of the row (`axis` "rows") or column with `key`, none
    /// for one the sheet has none for.
    pub(super) fn get(&self, axis: &str, key: &str) -> Option<&String> {
        self.0[usize::from(axis != "rows")].get(key)
    }

    /// The element naming the cell of `sheet` in the row and the column with
    /// the keys `row` and `column`, each by its identity or, past the rows
    /// and columns the sheet has, by the one [`reach_element`] gives it.
    pub(super) fn cell(&self, sheet: &LayoutSheet, row: &str, column: &str) -> String {
        let identity = |axis: &str, key: &str| {
            self.get(axis, key)
                .cloned()
                .unwrap_or_else(|| fresh_identity(sheet.axis(axis), key))
        };
        super::elements::cell_id(&identity("rows", row), &identity("columns", column))
    }

    /// The identity of the row (`axis` "rows") or column of `sheet` with
    /// `key`, given a new one at `position` when it has none: a row or
    /// column of the original no cell reached before cells shifted within a
    /// band.
    pub(super) fn line(
        &mut self,
        sheet: &mut LayoutSheet,
        axis: &str,
        key: &str,
        position: u32,
    ) -> String {
        let keys = &mut self.0[usize::from(axis != "rows")];
        if let Some(id) = keys.get(key) {
            return id.clone();
        }
        let entries = sheet.axis_mut(axis);
        let id = fresh_identity(entries, key);
        entries.insert(
            id.clone(),
            Line {
                key: Short::new(key),
                position: Some(u64::from(position)),
            },
        );
        keys.insert(key.to_owned(), id.clone());
        id
    }
}

/// `layout` with the rows and columns pending deletions removed, where one of
/// the `operations` left shifts cells within a band: such a cell is told by
/// its own row still, which may be deleted since. None where there is none.
pub(super) fn with_withdrawn(
    layout: &Layout,
    operations: &[excel::StructuralOperation],
) -> Option<Layout> {
    let shifted = |sheet: &LayoutSheet| {
        sheet["name"]
            .as_str()
            .is_some_and(|name| shifts_cells(name, operations))
    };
    if !layout.sheets.values().any(shifted) {
        return None;
    }
    let mut layout = layout.clone();
    for sheet in layout.sheets.values_mut().filter(|sheet| shifted(sheet)) {
        for (axis, withdrawn) in ["rows", "columns"].into_iter().zip(withdrawn_keys(sheet)) {
            let lines = sheet.axis_mut(axis);
            for (id, key) in withdrawn {
                let key = Short::new(&key);
                let position = None;
                lines.insert(id, Line { key, position });
            }
        }
    }
    Some(layout)
}

/// The IDs the cells of the original have in a layout sheet by the rows and
/// columns they are in there, those pending deletions removed among them: a
/// cell shifted off its row before the row was deleted is told by it still.
/// Found once for the many cells looked up.
pub(super) struct OriginalCells([HashMap<String, String>; 2]);

impl OriginalCells {
    pub(super) fn new(sheet: &LayoutSheet) -> Self {
        let mut lines = ["rows", "columns"].map(|axis| key_identities(sheet, axis));
        for (lines, withdrawn) in lines.iter_mut().zip(withdrawn_keys(sheet)) {
            for (id, key) in withdrawn {
                lines.entry(key).or_insert(id);
            }
        }
        Self(lines)
    }

    /// The ID of the original cell `address`.
    pub(super) fn id(&self, address: &str) -> Result<Option<String>> {
        let (column, row) = excel::coordinate(address)?;
        let row = self.0[0].get(&format!("r{row}"));
        let column = self.0[1].get(&excel::column_name(column)?);
        Ok(row
            .zip(column)
            .map(|(row, column)| super::elements::cell_id(row, column)))
    }
}

/// Drops the rows and columns of the layout `sheet` that lie past those of
/// its original `source` and no value, font or formula of its grid `page` is
/// in, nor any the deletions `mappings` holds keep: an operation taken back
/// leaves those it moved cells to. One shifted
/// within a band by the `operations` left is in the row and column it was
/// shifted from too, where layout.yml has its formula.
pub(super) fn drop_unused_lines(
    sheet: &mut LayoutSheet,
    page: &Value,
    source: &Sheet,
    (operations, mappings): (&[excel::StructuralOperation], &Value),
) -> Result<()> {
    let name = string(&source["name"])?;
    let shifted = shifts_cells(name, operations);
    let mut from: [HashSet<String>; 2] = Default::default();
    let mut shifted_from = |row: &str, column: &str| -> Result<()> {
        if shifted && let Some((row, column)) = whole_place(name, (row, column), operations)? {
            from[0].insert(row);
            from[1].insert(column);
        }
        Ok(())
    };
    let (mut last_row, mut last_column) = (0, 0);
    for cell in &source.cells {
        let (column, row) = excel::coordinate(cell.address())?;
        last_row = last_row.max(row);
        last_column = last_column.max(column);
    }
    let mut used: [HashSet<&str>; 2] = Default::default();
    for grid in ["/blocks/table-1/rows", "/fonts/table-1"] {
        for (row, cells) in page
            .pointer(grid)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            used[0].insert(row);
            for column in cells.as_object().into_iter().flat_map(|c| c.keys()) {
                used[1].insert(column);
                shifted_from(row, column)?;
            }
        }
    }
    for (row, column) in super::deleted_values::places(mappings, name) {
        used[0].insert(row);
        used[1].insert(column);
    }
    let mut formulas: [HashSet<String>; 2] = Default::default();
    for target in sheet["formulas"]
        .as_object()
        .into_iter()
        .flat_map(|f| f.values())
    {
        let (row, column) = (string(&target["row"])?, string(&target["column"])?);
        if let (Some(row), Some(column)) = (sheet.rows.key(row), sheet.columns.key(column)) {
            shifted_from(row, column)?;
        }
        formulas[0].insert(row.to_owned());
        formulas[1].insert(column.to_owned());
    }
    for (index, (axis, last)) in [("rows", last_row), ("columns", last_column)]
        .into_iter()
        .enumerate()
    {
        sheet.axis_mut(axis).retain(|id, line| {
            let key = line.key.as_str();
            excel::original_line(key, axis == "rows").is_none_or(|line| line <= last)
                || used[index].contains(key)
                || from[index].contains(key)
                || formulas[index].contains(id.as_str())
        });
    }
    Ok(())
}

/// The key each formula of the layout sheet `before` of `page` has in
/// `after`, by its key in `before`; one `after` has none of is left out.
pub(super) fn formula_renames(
    before: &LayoutSheet,
    after: &LayoutSheet,
    page: &str,
) -> Result<HashMap<String, String>> {
    let after = formula_keys(after, page, true)?;
    Ok(formula_keys(before, page, true)?
        .into_iter()
        .filter_map(|(id, key)| Some((key.to_string(), after.get(&id)?.to_string())))
        .collect())
}

/// Takes the pending operations `gone`, by their IDs, out of the history of
/// `layout`, which goes on to tell only those applied and those pending.
pub(super) fn forget(layout: &mut Layout, gone: &[String]) {
    if let Some(history) = layout.fields["history"].as_array_mut() {
        let gone: HashSet<&str> = gone.iter().map(String::as_str).collect();
        history.retain(|record| !record["id"].as_str().is_some_and(|id| gone.contains(id)));
    }
}

/// Refresh placements without renaming existing identities or body keys.
pub(super) fn update(layout: &mut Layout, operations: &[excel::StructuralOperation]) -> Result<()> {
    update_for(layout, operations, "ARP recorded structural operation")
}

/// [`update`] with the `reason` the history gives for each operation.
fn update_for(
    layout: &mut Layout,
    operations: &[excel::StructuralOperation],
    reason: &str,
) -> Result<()> {
    let history = layout["history"]
        .as_array_mut()
        .context("layout history missing")?;
    // Applied operations by ID, looked up once per operation: the history
    // keeps every operation the document has had applied.
    let mut applied: HashMap<String, usize> = history
        .iter()
        .enumerate()
        .filter_map(|(i, o)| Some((o["id"].as_str()?.to_owned(), i)))
        .collect();
    for operation in operations {
        {
            let kind = match operation.kind {
                excel::OperationKind::InsertRows => "insert_rows",
                excel::OperationKind::DeleteRows => "delete_rows",
                excel::OperationKind::InsertColumns => "insert_columns",
                excel::OperationKind::DeleteColumns => "delete_columns",
                excel::OperationKind::MoveColumns { .. } => "move_columns",
            };
            let mut record = match operation.band {
                None => {
                    json!({"id":operation.id,"sheet":operation.sheet,"kind":kind,"at":operation.at,"count":operation.count,"reason":reason})
                }
                // Cells shifted within a band, as the operation names them.
                Some((first, last)) => {
                    let end = operation.at + operation.count - 1;
                    let (range, shift) = if operation.row_operation() {
                        (
                            format!(
                                "{}{}:{}{end}",
                                excel::column_name(first)?,
                                operation.at,
                                excel::column_name(last)?
                            ),
                            if operation.insertion() { "down" } else { "up" },
                        )
                    } else {
                        (
                            format!(
                                "{}{first}:{}{last}",
                                excel::column_name(operation.at)?,
                                excel::column_name(end)?
                            ),
                            if operation.insertion() {
                                "right"
                            } else {
                                "left"
                            },
                        )
                    };
                    let kind = if operation.insertion() {
                        "insert_cells"
                    } else {
                        "delete_cells"
                    };
                    json!({"id":operation.id,"sheet":operation.sheet,"kind":kind,"range":range,"shift":shift,"reason":reason})
                }
            };
            if let excel::OperationKind::MoveColumns { to } = operation.kind {
                record["to"] = json!(to);
            }
            if let Some(style_from) = operation.style_from {
                record["style_from"] = json!(style_from);
            }
            if operation.style_rows > 1 {
                record["style_rows"] = json!(operation.style_rows);
            }
            if operation.style_above {
                record["style_above"] = json!(true);
            }
            if operation.merges {
                record["merges"] = json!(true);
            }
            if let Some(&existing) = applied.get(&operation.id) {
                ensure!(
                    history[existing] == record,
                    "operation history mismatch; do not rewrite applied operations"
                );
            } else {
                applied.insert(operation.id.clone(), history.len());
                history.push(record);
            }
        }
    }
    for sheet in layout.sheets.values_mut() {
        let name = string(&sheet["name"])?.to_owned();
        for (axis, rows) in [("rows", true), ("columns", false)] {
            // Only this sheet's operations move its rows and columns; cells
            // shifted within a band move no row or column.
            let axis_operations: Vec<_> = operations
                .iter()
                .filter(|op| op.sheet == name && op.row_operation() == rows && op.whole())
                .cloned()
                .collect();
            let entries = sheet.axis_mut(axis);
            for entry in entries.values_mut() {
                if let Some(number) = excel::original_line(&entry.key, rows) {
                    entry.position =
                        excel::line_position(&name, number, &axis_operations, rows).map(u64::from);
                }
            }
            let mut removed = vec![];
            entries.retain(|id, entry| {
                if entry.position.is_none() {
                    removed.push((id.to_string(), entry.key.to_string()));
                }
                entry.position.is_some()
            });
            for (id, key) in removed {
                sheet[WITHDRAWN][axis][id] = json!({ "key": key });
            }
            let entries = sheet.axis_mut(axis);
            for op in operations.iter().filter(|o| {
                o.sheet == name && o.row_operation() == rows && o.insertion() && o.whole()
            }) {
                for offset in 0..op.count {
                    let id = format!("{}-{}", op.id, offset + 1);
                    if let Some(position) =
                        excel::inserted_line(&name, &op.id, offset, &axis_operations, rows)
                    {
                        if let Some(present) = entries.get(&id) {
                            ensure!(
                                present.key == id,
                                "operation identity already used; choose a fresh --id"
                            );
                        }
                        entries.insert(
                            id.clone(),
                            Line {
                                key: Short::new(&id),
                                position: Some(u64::from(position)),
                            },
                        );
                    } else {
                        entries.remove(&id);
                    }
                }
            }
        }
        // Cells shifted within a band may have left a row or column deleted
        // since; [`place_formulas`] sets aside those that went with it.
        if shifts_cells(&name, operations) {
            continue;
        }
        let kept_rows: BTreeSet<_> = sheet.rows.keys().cloned().collect();
        let kept_columns: BTreeSet<_> = sheet.columns.keys().cloned().collect();
        sheet["formulas"]
            .as_object_mut()
            .context("layout formulas missing")?
            .retain(|_, target| {
                target["row"]
                    .as_str()
                    .is_some_and(|row| kept_rows.contains(row))
                    && target["column"]
                        .as_str()
                        .is_some_and(|col| kept_columns.contains(col))
            });
    }
    check_axes(layout)
}

/// The cells of an extraction `sheet` that hold a value or a formula, by
/// address. An empty cell is left out, whether it only carries formatting or
/// holds an empty string: whether a writer stores one, as Excel does for each
/// cell of a merged range, and in which form, says nothing of the grid.
fn filled(sheet: &Sheet) -> BTreeMap<&str, Cell<'_>> {
    sheet
        .cells
        .iter()
        .filter(|cell| cell.formula().is_some() || !(cell.value().is_null() || cell.value() == ""))
        .map(|cell| (cell.address(), cell))
        .collect()
}

/// An identity for the row or column at the position `key` names, which has
/// none: the key itself, as it would have been from the start, or the key with
/// the first free suffix when an operation has moved another identity onto
/// that name.
fn fresh_identity(entries: &Lines, key: &str) -> String {
    std::iter::once(key.to_owned())
        .chain((1..).map(|n| format!("{key}_{n}")))
        .find(|id| !entries.contains_key(id))
        .unwrap()
}

/// The trusted apply path knows the placement of every retained identity.
/// External sources have no such proof: only one-cell changes on the same grid
/// are accepted; structural or multi-cell changes are [`Ambiguous`].
/// Cells that only carry formatting are not compared. A row or column without
/// an identity takes a new one when such a cell is there or, for an external
/// source, the one cell edited: no value moved there.
/// How the rows and columns of a version of an original are known to be
/// those of the version before.
#[derive(Clone, Copy)]
pub(super) enum Correspondence<'a> {
    /// `documents apply` wrote the original: by the operations it recorded.
    Applied,
    /// The original was edited outside ARP: they are the same, the grid
    /// differing in one cell at most. Nothing is guessed.
    Same,
    /// The original is a later version the user named (`documents
    /// supersede`): by these operations, found by aligning the values of the
    /// two versions. A row or column they leave without an identity takes a
    /// new one.
    Aligned(&'a [excel::StructuralOperation]),
}

/// The reason the history gives for the operations alignment found.
const ALIGNED: &str = "aligned with the version before";

/// The refusal to take the rows and columns of an original changed outside
/// ARP for those of its document: more than the value of one cell changed, so
/// they may have moved.
#[derive(Debug)]
pub(super) struct Ambiguous {
    /// What changed.
    told: String,
    /// Whether that is the sheets, whose rows and columns are not matched
    /// then.
    sheets: bool,
}

/// The most changed cells an [`Ambiguous`] names.
const AMBIGUOUS_CELLS: usize = 5;

impl std::fmt::Display for Ambiguous {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ambiguous correspondence: {}", self.told)
    }
}

impl std::error::Error for Ambiguous {}

impl Ambiguous {
    /// The refusal told to the user of the document `id`, which holds
    /// `work`, and whose original is at `path`.
    pub(super) fn refusal(&self, id: &str, path: &str, work: &[&str]) -> anyhow::Error {
        let taken = match self.sheets {
            true => "are named anew, as of an original first imported",
            false => {
                "are matched with those of the document by their values, as of a later version"
            }
        };
        super::Rejection(json!({"code":"ambiguous_correspondence","message":format!(
            "{self}. Its rows and columns may have moved, and are not guessed while the document of {id} holds work on them ({}). Ask the user whether the original as it is now is to be taken: with --force its rows and columns {taken}, and what the proposal changes is checked before it takes the place of edits or a review. To keep the document as it is, put back the original it was made from",
            work.join(", ")),
            "work":work,
            "next_actions":[suggest("documents import", &[path], "--force --adopt")]}))
        .into()
    }
}

/// How the grids of the sheets `old` of a document and `new` of its original,
/// changed outside ARP, differ where their rows and columns may have moved:
/// in more than the value of one cell.
fn moved_grid(old: &[Sheet], new: &[Sheet]) -> Result<Option<Ambiguous>> {
    let names = |sheets: &[Sheet]| -> Result<Vec<String>> {
        let names = sheets.iter();
        names.map(|s| Ok(string(&s["name"])?.to_owned())).collect()
    };
    let (before, after) = (names(old)?, names(new)?);
    if before != after {
        let listed = |of: &[String], other: &[String]| -> Vec<String> {
            let other: BTreeSet<&String> = other.iter().collect();
            of.iter().filter(|s| !other.contains(s)).cloned().collect()
        };
        let (gone, added) = (listed(&before, &after), listed(&after, &before));
        let mut told = vec![];
        for (what, names) in [("without", gone), ("new", added)] {
            if !names.is_empty() {
                told.push(format!("{what}: {}", names.join(", ")));
            }
        }
        if told.is_empty() {
            told.push("in another order".into());
        }
        return Ok(Some(Ambiguous {
            told: format!(
                "the sheets of the original changed outside ARP ({})",
                told.join("; ")
            ),
            sheets: true,
        }));
    }
    let mut changed = 0;
    let mut cells = vec![];
    let mut kinds = false;
    for (a, b) in old.iter().zip(new) {
        let name = string(&a["name"])?;
        if a["merges"] != b["merges"] {
            return Ok(Some(Ambiguous {
                told: format!("the merged ranges of the sheet {name} changed outside ARP"),
                sheets: false,
            }));
        }
        let (ac, bc) = (filled(a), filled(b));
        let addresses: BTreeSet<_> = ac.keys().chain(bc.keys()).collect();
        for address in addresses {
            let differs = match (ac.get(address), bc.get(address)) {
                (Some(x), Some(y)) if x.kind() != y.kind() => {
                    kinds = true;
                    true
                }
                (Some(x), Some(y)) => {
                    (x.kind() != CellKind::Formula && x.value() != y.value())
                        || x.formula() != y.formula()
                }
                // A cell filled or emptied.
                _ => true,
            };
            if differs {
                changed += 1;
                if cells.len() < AMBIGUOUS_CELLS {
                    cells.push(format!("{name}!{address}"));
                }
            }
        }
    }
    if changed <= 1 && !kinds {
        return Ok(None);
    }
    let more = match changed - cells.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let cells = cells.join(", ");
    let told = match changed {
        1 => format!(
            "a cell of the original changed outside ARP to a value of another type ({cells})"
        ),
        _ => format!("{changed} cells of the original changed outside ARP ({cells}{more})"),
    };
    Ok(Some(Ambiguous {
        told,
        sheets: false,
    }))
}

/// The refusal to import the original with the hash `sha`, changed or, with
/// --force, as it was, over the `pending` operations of the document or
/// proposal in `dir`, whose rows and columns the new extraction must not be
/// guessed to have, with the commands that take the operations back, the
/// last first.
pub(super) fn pending_operations(
    dir: &Path,
    pending: &[Value],
    sha: &Value,
) -> Result<anyhow::Error> {
    let meta = read(&dir.join("document.yml"), Some("document"))?;
    let changed = meta["source"]["sha256"] != *sha;
    let document = string(&meta["document_id"])?;
    let proposal = if dir.join("proposal.json").is_file() {
        "--proposal"
    } else {
        ""
    };
    let list = suggest("documents operations list", &[document], proposal);
    let ids: Vec<&str> = pending
        .iter()
        .map(|operation| string(&operation["id"]))
        .collect::<Result<_>>()?;
    let mut next: Vec<String> = ids
        .iter()
        .rev()
        .map(|id| {
            suggest(
                "documents operations remove",
                &[document],
                format!("{proposal} --id {}", word(id)).trim_start(),
            )
        })
        .collect();
    next.push(suggest(
        "documents import",
        &[string(&meta["source"]["path"])?],
        // Of one that changed, an import that may lose more than the
        // operations is refused until the user chooses it.
        if changed {
            "--adopt"
        } else {
            "--force --adopt"
        },
    ));
    let recorded = ids.join(", ");
    let message = if changed {
        format!(
            "the original changed while operations {recorded} are recorded on the document and not written to it, and where their rows and columns are in the changed original must not be guessed. Either put back the original they were recorded on and apply them, or take them back (the last first), import the original as it is now, and record again those still wanted; `{list}` shows what they do"
        )
    } else {
        format!(
            "operations {recorded} are recorded on the document and not written to its original, which has not changed: importing it again with --force would lose them. Leave --force out to go on with the document as it is, or write them to the original first (documents export, then documents apply), or take them back (the last first) and import again; `{list}` shows what they do"
        )
    };
    Ok(super::Rejection(json!({"code":"pending_operations",
        "message":message,
        "operations":ids,"next_actions":next}))
    .into())
}

/// The refusal `error` of [`pending_operations`] where the original changed
/// is the export of the document: it holds what the operations made.
pub(super) fn exported_already(error: anyhow::Error) -> anyhow::Error {
    let Some(refusal) =
        crate::data::rejection(&error).filter(|refusal| refusal["code"] == "pending_operations")
    else {
        return error;
    };
    let mut refusal = refusal.clone();
    refusal["message"] = json!(
        "the original is now the export of the document: it was put in its place without documents apply, and the operations it holds are still recorded as not written. Either put back the original they were recorded on and apply them, or take them back (the last first) and import the original as it is now, which holds what they did: nothing is to be recorded again"
    );
    super::Rejection(refusal).into()
}

pub(super) fn reimport(
    dir: &Path,
    extraction: &Extraction,
    correspondence: Correspondence<'_>,
) -> Result<Layout> {
    if !dir.join("document.yml").exists() {
        return initial(extraction);
    }
    let trusted = matches!(correspondence, Correspondence::Applied);
    let before = crate::extraction::read_record(dir)?;
    let mut layout = load(dir, &before, &Planned::new())?;
    if !trusted {
        let mappings = read_mappings(&dir.join("mappings.yml"))?;
        let pending = array(&mappings["operations"])?;
        if !pending.is_empty() {
            return Err(pending_operations(
                dir,
                pending,
                &extraction["source"]["sha256"],
            )?);
        }
    }
    if trusted {
        let mappings = read_mappings(&dir.join("mappings.yml"))?;
        let values = array(&mappings["operations"])?;
        let operated = operated_extraction(&before, &mappings["operations"])?;
        update(
            &mut layout,
            &excel::parse_operations(values, &operated.sheets)?,
        )?;
        // The pages stand where the sheets are written, by the names they
        // are given.
        let written = excel::written_sheets(
            &before.sheets,
            &excel::parse_sheet_operations(values, &before.sheets)?,
            &excel::parse_sheet_changes(values, &before.sheets)?,
        )?;
        let mut pages = std::mem::take(&mut layout.sheets);
        for (index, sheet) in written.into_iter().enumerate() {
            let mut page = pages
                .remove(&sheet.page)
                .with_context(|| format!("layout page {} missing", sheet.page))?;
            page["name"] = json!(sheet.name);
            layout.sheets.insert(format!("sheet-{}", index + 1), page);
        }
        ensure!(pages.is_empty(), "layout sheet coverage mismatch");
    } else if let Correspondence::Aligned(operations) = correspondence {
        update_for(&mut layout, operations, ALIGNED)?;
    } else if before.sheets != extraction.sheets
        && let Some(ambiguous) = moved_grid(&before.sheets, &extraction.sheets)?
    {
        return Err(ambiguous.into());
    }
    let new_sheets = &extraction.sheets;
    ensure!(
        layout.sheets.len() == new_sheets.len(),
        "layout sheet coverage mismatch"
    );
    for (index, source) in new_sheets.iter().enumerate() {
        let sheet = layout.sheet_mut(&format!("sheet-{}", index + 1))?;
        ensure!(
            sheet["name"] == source["name"],
            "layout sheet order changed"
        );
        // The deletions are applied: their rows and columns are gone.
        if let Some(fields) = sheet.fields.as_object_mut() {
            fields.remove(WITHDRAWN);
        }
        for (axis, rows) in [("rows", true), ("columns", false)] {
            for entry in sheet.axis_mut(axis).values_mut() {
                let position = u32::try_from(entry.position.context("layout position missing")?)?;
                entry.key = Short::new(&if rows {
                    format!("r{position}")
                } else {
                    excel::column_name(position)?
                });
            }
        }
        for (axis, rows) in [("rows", true), ("columns", false)] {
            let entries = sheet.axis_mut(axis);
            let mut held: BTreeSet<u64> = entries.iter().filter_map(|(_, e)| e.position).collect();
            for cell in source
                .cells
                .iter()
                .filter(|cell| !trusted || cell.kind() == CellKind::Null)
            {
                let (column, row) = excel::coordinate(cell.address())?;
                let position = if rows { row } else { column };
                if held.insert(u64::from(position)) {
                    let key = name_of(position, rows)?;
                    let id = fresh_identity(entries, &key);
                    let position = Some(u64::from(position));
                    let key = Short::new(&key);
                    entries.insert(id, Line { key, position });
                }
            }
            // Every row and column before the last keeps an identity, as from
            // the start. A cell holding a value where the trusted path placed
            // none is left without one: its correspondence is not proven.
            let unproven: BTreeSet<u64> = source
                .cells
                .iter()
                .filter(|cell| trusted && cell.kind() != CellKind::Null)
                .map(|cell| {
                    let (column, row) = excel::coordinate(cell.address())?;
                    Ok(u64::from(if rows { row } else { column }))
                })
                .collect::<Result<_>>()?;
            let last = held.last().copied().unwrap_or(0);
            for position in 1..=last {
                if !unproven.contains(&position) && held.insert(position) {
                    let key = name_of(u32::try_from(position)?, rows)?;
                    let id = fresh_identity(entries, &key);
                    let position = Some(position);
                    let key = Short::new(&key);
                    entries.insert(id, Line { key, position });
                }
            }
        }
        let identities = |axis: &str| -> Result<BTreeMap<u64, String>> {
            sheet
                .axis(axis)
                .iter()
                .map(|(id, e)| {
                    Ok((
                        e.position.context("layout position missing")?,
                        id.to_string(),
                    ))
                })
                .collect()
        };
        let rows = identities("rows")?;
        let columns = identities("columns")?;
        let mut formula_cells = BTreeSet::new();
        for cell in &source.cells {
            let (column, row) = excel::coordinate(cell.address())?;
            let (Some(row), Some(column)) =
                (rows.get(&u64::from(row)), columns.get(&u64::from(column)))
            else {
                bail!("layout does not cover imported cell; correspondence not proven");
            };
            if cell.kind() == CellKind::Formula {
                formula_cells.insert((row.clone(), column.clone()));
            }
        }
        // The formulas of this version: a cell keeps its formula identity, one
        // that holds a value now loses it, and a formula the writer added, such
        // as a table's calculated column in an inserted row, takes a new one.
        let formulas = sheet["formulas"]
            .as_object_mut()
            .context("layout formulas missing")?;
        formulas.retain(|_, target| {
            formula_cells.remove(&(
                target["row"].as_str().unwrap_or("").to_owned(),
                target["column"].as_str().unwrap_or("").to_owned(),
            ))
        });
        for (row, column) in formula_cells {
            let id = elements::token("formula", &[&row, &column]);
            ensure!(
                !formulas.contains_key(&id),
                "formula identity {id} already used"
            );
            formulas.insert(id, json!({"row":row,"column":column}));
        }
        // They read as this version has them, after no operation recorded.
        for target in formulas.values_mut().filter_map(Value::as_object_mut) {
            target.remove("written_after");
        }
    }
    // The operations are applied: the cells are where they placed them, and
    // the drawings where and as they left them, as the new extraction has them.
    layout.operations = Default::default();
    layout.placements = Default::default();
    layout.pictures = Default::default();
    check_axes(&layout)?;
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_records_are_stored_as_lines_of_identities() {
        let cell = |row: &str, column: &str| json!({"id": elements::cell_id(row, column)});
        let mut marked = cell("r2", "ins-1");
        marked["font"] = json!(0);
        let mut formula = cell("r2", "D");
        formula["formula"] = Value::Null;
        let metadata = json!([{"type":"text","id":"cell_r1_A"},{"type":"table","rows":[
            {"cells":[cell("r1", "A"), cell("r1", "B"), cell("r1", "C"), cell("r1", "E")]},
            {"cells":[cell("r2", "A"), cell("r2", "B"), marked, formula, cell("r2", "F"), cell("r2", "G"), cell("r2", "H")]}]}]);
        let stored = stored_tables(metadata_from(metadata.clone()).unwrap()).unwrap();
        assert_eq!(
            stored[1],
            json!({"type":"table","rows":["r1 A..C E","r2 A B ins-1 D F..H"],
                "cells":{"cell_r2_ins-1":{"font":0},"cell_r2_D":{"formula":null}}})
        );
        assert_eq!(metadata_value(&expand_tables(stored).unwrap()), metadata);
        let two_rows =
            json!([{"type":"table","rows":[{"cells":[cell("r1", "A"), cell("r2", "B")]}]}]);
        assert!(stored_tables(metadata_from(two_rows).unwrap()).is_err());
        let stray = json!([{"type":"table","rows":["r1 A"],"cells":{"cell_r2_A":{"font":0}}}]);
        assert!(expand_tables(stray).is_err());
    }

    /// A stored layout is read with the element metadata of each sheet taken
    /// apart an element at a time: each element is checked against its part
    /// of the contract, and the elements of a sheet against their digest.
    #[test]
    fn a_stored_layout_is_read_an_element_at_a_time() {
        let metadata = json!([{"type":"text","id":"cell_r1_A"},
            {"type":"table","headings":1,"labels":{"column_A":"cell_r2_A"},"rows":["r2 A B","r3 A B"],
                "title":"cell_r1_B","cells":{"cell_r3_B":{"font":0}}}]);
        let layout = |metadata: &Value, digest: &str| {
            json!({"schema_version":LAYOUT_VERSION,"structure_sha256":"0".repeat(64),
                "sheets":{"sheet-1":{"name":"Sheet","rows":["r1..r3"],"columns":["A..B"],
                    "fonts":[{"latin":"Arial","east_asian":null,"size":11,"color":null}],"metadata_sha256":digest,"element_metadata":metadata}}})
        };
        let text = |layout: &Value| {
            String::from_utf8(serialized(Path::new("layout.yml"), layout).unwrap()).unwrap()
        };
        let digest = crate::data::hash_encoded(&metadata);
        let stored = Stored::parse(&text(&layout(&metadata, &digest))).unwrap();
        let sheet = &stored.layout.sheets["sheet-1"];
        assert_eq!(sheet.metadata, expand_tables(metadata.clone()).unwrap());
        assert_eq!(sheet.rows, expand_axis(&json!(["r1..r3"]), true).unwrap());
        assert_eq!(sheet.columns, expand_axis(&json!(["A..B"]), false).unwrap());
        assert_eq!(sheet.fields["formulas"], json!({}));
        assert_eq!(sheet.fields["fonts"][0]["latin"], "Arial");
        assert!(sheet.fields.get("metadata_sha256").is_none());
        assert_eq!(stored.layout.fields["history"], json!([]));
        assert_eq!(
            stored.axes_digest,
            crate::data::hash_encoded(&json!({"Sheet":[["r1..r3"], ["A..B"]]}))
        );
        // An element the contract does not allow, named by its place.
        let mut wrong = metadata.clone();
        wrong[1]["width"] = json!(3);
        let error = Stored::parse(&text(&layout(&wrong, &crate::data::hash_encoded(&wrong))))
            .err()
            .unwrap()
            .to_string();
        assert!(
            error.contains("/sheets/sheet-1/element_metadata/1"),
            "{error}"
        );
        // Elements other than those the digest is of.
        let mut changed = metadata.clone();
        changed[0]["id"] = json!("cell_r9_A");
        let error = Stored::parse(&text(&layout(&changed, &digest)))
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("element structure differs"), "{error}");
        // The rest of the layout is checked against the whole contract.
        let mut missing = layout(&metadata, &digest);
        missing["sheets"]["sheet-1"]
            .as_object_mut()
            .unwrap()
            .remove("name");
        assert!(Stored::parse(&text(&missing)).is_err());
        // A member given twice.
        let twice = text(&layout(&metadata, &digest)).replacen(
            "    name: Sheet\n",
            "    name: Sheet\n    name: Sheet\n",
            1,
        );
        assert!(Stored::parse(&twice).is_err());
    }

    #[test]
    fn axes_are_stored_as_runs_of_identities_by_their_keys() {
        let keys = |pairs: &[(&'static str, &'static str)]| -> BTreeMap<&str, &str> {
            pairs.iter().copied().collect()
        };
        let lines = |keys: &BTreeMap<&str, &str>| {
            let mut lines = Lines::default();
            for (id, key) in keys {
                let key = Short::new(key);
                lines.insert(
                    id.to_string(),
                    Line {
                        key,
                        position: None,
                    },
                );
            }
            lines
        };
        let rows = keys(&[
            ("r1", "r1"),
            ("r2", "r2"),
            ("ins-1", "r3"),
            ("r3", "r4"),
            ("r4", "r5"),
            ("r6", "r6"),
            ("r5_1", "r7"),
            ("pending-1", "pending-1"),
        ]);
        let stored = stored_axis(&rows, true).unwrap();
        assert_eq!(
            stored,
            json!(["r1..r2", "ins-1=r3", "r3..r4 +1", "r6", "r5_1=r7"])
        );
        let mut kept = rows.clone();
        kept.remove("pending-1");
        assert_eq!(expand_axis(&stored, true).unwrap(), lines(&kept));
        let columns = keys(&[("C", "A"), ("A", "B"), ("B", "C"), ("Z", "AA")]);
        let stored = stored_axis(&columns, false).unwrap();
        assert_eq!(stored, json!(["C -2", "A..B +1", "Z +1"]));
        assert_eq!(expand_axis(&stored, false).unwrap(), lines(&columns));
        assert!(expand_axis(&json!(["r1 -1"]), true).is_err());
        assert!(expand_axis(&json!(["r1..r2", "r2"]), true).is_err());
    }

    #[test]
    fn deleting_first_row_keeps_original_and_inserted_columns() {
        let extraction =
            crate::extraction::sample(json!({"document_id":"book.xlsx","source":{"sha256":"hash"},
            "sheets":[{"name":"Sheet1","merges":[],"cells":[
                {"address":"A1","type":"string"},{"address":"B2","type":"string"}
            ]}]}));
        let mut layout = initial(&extraction).unwrap();
        let operations = excel::parse_operations(
            &[
                json!({"id":"add","kind":"insert_columns","sheet":"Sheet1","at":2,"count":1,"reason":"test"}),
                json!({"id":"delete","kind":"delete_rows","sheet":"Sheet1","at":1,"count":1,"reason":"test"}),
            ],
            &extraction.sheets,
        ).unwrap();
        update(&mut layout, &operations).unwrap();
        let sheet = &layout.sheets["sheet-1"];
        let position = |axis: &str, id: &str| json!(sheet.axis(axis).position(id));
        assert_eq!(
            ["A", "add-1", "B"].map(|id| position("columns", id)),
            [json!(1), json!(2), json!(3)]
        );
        assert!(sheet.rows.get("r1").is_none());
        assert_eq!(position("rows", "r2"), 1);
    }
}
