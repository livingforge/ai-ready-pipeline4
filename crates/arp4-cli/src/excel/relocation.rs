//! Workbook parts that hold cell positions of edited sheets: Excel tables,
//! pivot sources and locations, defined names, chart series and the
//! calculation chain. Row/column operations update them together with cells.
use super::*;

type Changes = BTreeMap<(String, u32, u32), Value>;
/// Formulas for new cells, keyed like changes: (sheet, row, column).
pub(super) type NewFormulas = BTreeMap<(String, u32, u32), String>;

/// Parts related to `base` by a relationship type ending with `kind`.
pub(super) fn related_parts(
    parts: &BTreeMap<String, Vec<u8>>,
    base: &str,
    kind: &str,
) -> Result<Vec<String>> {
    let rels = relationships_part(base)?;
    let Some(bytes) = parts.get(&rels) else {
        return Ok(vec![]);
    };
    let doc = xml(bytes)?;
    let mut related = vec![];
    for rel in doc
        .descendants()
        .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
    {
        if rel.attribute("TargetMode") == Some("External")
            || !rel.attribute("Type").is_some_and(|t| t.ends_with(kind))
        {
            continue;
        }
        let target = relationship_target(base, rel.attribute("Target").context("missing target")?)?;
        ensure!(
            parts.contains_key(&target),
            "missing related part: {target}"
        );
        related.push(target);
    }
    Ok(related)
}

fn text_of(bytes: &[u8]) -> Result<&str> {
    Ok(std::str::from_utf8(bytes)?)
}

fn table_source<'a>(
    parts: &'a BTreeMap<String, Vec<u8>>,
    labeled: &'a BTreeMap<String, String>,
    part: &str,
) -> Result<&'a str> {
    match labeled.get(part) {
        Some(text) => Ok(text),
        None => text_of(&parts[part]),
    }
}

/// Rewrites a table column's formulas, returning its XML and the rewritten
/// calculated-column formula. `data_shift` re-bases that formula (written for
/// the first data row) when the first data rows are deleted.
fn rewrite_table_column(
    original: &str,
    node: Node<'_, '_>,
    sheet: &str,
    moves: &Moves<'_>,
    data_shift: i64,
) -> Result<(String, Option<String>)> {
    let base = node.range().start;
    let mut edits = vec![];
    let mut calculated = None;
    for formula in node.descendants().filter(|n| {
        n.is_element()
            && matches!(
                n.tag_name().name(),
                "calculatedColumnFormula" | "totalsRowFormula"
            )
    }) {
        let (Some(text), Some(text_node)) =
            (formula.text(), formula.children().find(Node::is_text))
        else {
            continue;
        };
        let is_calculated = formula.tag_name().name() == "calculatedColumnFormula";
        let shifted = if is_calculated && data_shift != 0 {
            shift_relative(text, data_shift, 0)?
        } else {
            text.to_owned()
        };
        let rewritten = moves.rewrite(&shifted, Some(sheet))?;
        if is_calculated && formula.attribute("array") != Some("1") {
            calculated = Some(rewritten.clone());
        }
        if rewritten != text {
            let range = text_node.range();
            edits.push((range.start - base..range.end - base, xml_attr(&rewritten)));
        }
    }
    Ok((
        apply_edits(&original[node.range()], edits, vec![])?,
        calculated,
    ))
}

/// Columns deleted from Excel tables on edited sheets, by lowercase table name.
pub(super) fn removed_table_columns(
    parts: &BTreeMap<String, Vec<u8>>,
    sheets: &[Value],
    operations: &[StructuralOperation],
) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut removed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for sheet in sheets {
        let own = sheet_operations(string(&sheet["name"])?, operations);
        if !own.iter().any(|o| !o.row_operation() && !o.insertion()) {
            continue;
        }
        for part in related_parts(parts, string(&sheet["part"])?, "/table")? {
            let doc = xml(&parts[&part])?;
            let root = doc.root_element();
            let Some(name) = root
                .attribute("displayName")
                .or_else(|| root.attribute("name"))
            else {
                continue;
            };
            let area = Area::parse(root.attribute("ref").context("table without ref")?)?;
            let met = operations_meeting(area, &own, &format!("table {name}"))?;
            let met: Vec<&StructuralOperation> = met.iter().collect();
            let first = area.first_column();
            let columns = child(root, "tableColumns").context("table without tableColumns")?;
            for (offset, column) in columns.children().filter(Node::is_element).enumerate() {
                let index = first + offset as u32;
                if map_span(index, index, &met, false)?.is_none()
                    && let Some(column_name) = column.attribute("name")
                {
                    removed
                        .entry(name.to_lowercase())
                        .or_default()
                        .insert(column_name.to_lowercase());
                }
            }
        }
    }
    Ok(removed)
}

/// Moves Excel tables on edited sheets. Columns inserted inside a table become
/// new table columns whose header cells are written (from the user's value when
/// present); deleted columns are removed. Rows inserted inside a table, and
/// those written right under it, receive its calculated-column formulas, as
/// Excel fills them. Deleting a header or
/// totals row, the last data row or the whole table is rejected, as Excel would.
pub(super) fn relocate_tables(
    parts: &BTreeMap<String, Vec<u8>>,
    labeled: &BTreeMap<String, String>,
    sheets: &[Value],
    moves: &Moves<'_>,
    changes: &mut Changes,
    formulas: &mut NewFormulas,
    patched: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    for sheet in sheets {
        let sheet_name = string(&sheet["name"])?;
        let own = sheet_operations(sheet_name, moves.operations);
        if own.is_empty() {
            // The table stays put, but its calculated-column and totals formulas
            // may point at a sheet whose rows or columns move.
            for part in related_parts(parts, string(&sheet["part"])?, "/table")? {
                let original = table_source(parts, labeled, &part)?;
                let doc = xml(original.as_bytes())?;
                let mut edits = vec![];
                for column in doc
                    .descendants()
                    .filter(|n| n.has_tag_name((NS, "tableColumn")))
                {
                    let (rewritten, _) =
                        rewrite_table_column(original, column, sheet_name, moves, 0)?;
                    if rewritten != original[column.range()] {
                        edits.push((column.range(), rewritten));
                    }
                }
                if !edits.is_empty() {
                    patched.insert(part, apply_edits(original, edits, vec![])?.into_bytes());
                }
            }
            continue;
        }
        for part in related_parts(parts, string(&sheet["part"])?, "/table")? {
            let original = table_source(parts, labeled, &part)?;
            let updated = relocate_table(original, sheet_name, moves, &own, changes, formulas)?;
            patched.insert(part, updated.into_bytes());
        }
    }
    Ok(())
}

/// The operations moving an Excel table, as whole rows and columns, and how
/// many of the rows each of them inserts right under the table join it.
pub(super) struct TableMoves {
    operations: Vec<StructuralOperation>,
    joined: Vec<u32>,
}

impl TableMoves {
    /// The operations of `operations` that move `what` over `area`. Excel
    /// takes what is typed right under a table into it, so rows inserted
    /// there join it down to the last that `holds` something in the table's
    /// columns, both given where the operations leave them. Rows under a
    /// table's totals (`closed`) stay out.
    pub(super) fn new(
        area: Area,
        operations: &[&StructuralOperation],
        what: &str,
        closed: bool,
        holds: impl Fn(u32, (u32, u32)) -> bool,
    ) -> Result<Self> {
        let without = operations_meeting(area, operations, what)?;
        let mut moves = Self {
            joined: vec![0; without.len()],
            operations: without,
        };
        if closed || !operations.iter().any(|o| joining(o)) {
            return Ok(moves);
        }
        let own: Vec<&StructuralOperation> = moves.operations.iter().collect();
        let Some(columns) = map_area(area, &own)?.and_then(|area| area.columns) else {
            return Ok(moves);
        };
        let mut current = area;
        let mut met = vec![];
        let mut joined = vec![];
        for (at, operation) in operations.iter().enumerate() {
            // Cells shifted under the table meet the rows that joined it.
            let Some(whole) = operations_meeting(current, &operations[at..=at], what)?.pop() else {
                continue;
            };
            let mut joins = 0;
            if joining(operation) && current.rows.is_some_and(|(_, last)| last + 1 == whole.at) {
                let after = &operations[at + 1..];
                for offset in (0..whole.count).rev() {
                    let row = whole.at + offset;
                    let cells = Area {
                        columns: current.columns,
                        rows: Some((row, row)),
                    };
                    let row = moved(cells, after)?.and_then(|area| area.rows);
                    if row.is_some_and(|(row, _)| holds(row, columns)) {
                        joins = offset + 1;
                        break;
                    }
                }
            }
            if let Some(mut next) = map_area(current, &[&whole])? {
                if let Some((_, last)) = &mut next.rows {
                    *last += joins;
                }
                current = next;
            }
            met.push(whole);
            joined.push(joins);
        }
        moves.operations = met;
        moves.joined = joined;
        Ok(moves)
    }

    /// Where the operations leave the table over `area`, with the rows that
    /// joined it.
    pub(super) fn through(&self, area: Area) -> Result<Option<Area>> {
        let mut current = area;
        for (operation, joined) in self.operations.iter().zip(&self.joined) {
            let Some(next) = map_area(current, &[operation])? else {
                return Ok(None);
            };
            current = next;
            if let Some((_, last)) = &mut current.rows {
                *last += joined;
            }
        }
        Ok(Some(current))
    }

    fn operations(&self) -> Vec<&StructuralOperation> {
        self.operations.iter().collect()
    }
}

/// Where `operations` leave the cells `cells`: whole rows and columns move
/// them, and cells shifted in a band do where it holds them across.
fn moved(cells: Area, operations: &[&StructuralOperation]) -> Result<Option<Area>> {
    let mut current = cells;
    for operation in operations {
        let held = match operation.band {
            None => None,
            Some(_) => match operations_holding(current, &[operation])?.pop() {
                None => continue,
                held => held,
            },
        };
        match map_area(current, &[held.as_ref().unwrap_or(operation)])? {
            Some(next) => current = next,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// Whether `operation` inserts rows, which join a table right above them.
fn joining(operation: &StructuralOperation) -> bool {
    matches!(operation.kind, OperationKind::InsertRows) && operation.whole()
}

fn relocate_table(
    original: &str,
    sheet: &str,
    moves: &Moves<'_>,
    own: &[&StructuralOperation],
    changes: &mut Changes,
    formulas: &mut NewFormulas,
) -> Result<String> {
    let doc = xml(original.as_bytes())?;
    let root = doc.root_element();
    let name = root
        .attribute("displayName")
        .or_else(|| root.attribute("name"))
        .unwrap_or("table");
    let area = Area::parse(root.attribute("ref").context("table without ref")?)?;
    let (Some((first_column, last_column)), Some((first_row, last_row))) =
        (area.columns, area.rows)
    else {
        bail!("table {name} must cover a cell range");
    };
    // Cells shifted in a band move a table as whole rows or columns when the
    // band holds it across; Excel refuses to move part of one.
    let header_rows: u32 = root.attribute("headerRowCount").unwrap_or("1").parse()?;
    let totals_rows: u32 = root.attribute("totalsRowCount").unwrap_or("0").parse()?;
    let holds = |row: u32, (first, last): (u32, u32)| {
        let cell = |column| (sheet.to_owned(), row, column);
        changes
            .range(cell(first)..=cell(last))
            .any(|(_, value)| !value.is_null())
    };
    let through = TableMoves::new(area, own, &format!("table {name}"), totals_rows > 0, holds)?;
    let own = through.operations();
    let own = own.as_slice();
    let mapped = through.through(area)?.with_context(|| {
        format!("row/column changes would delete table {name}; delete it in Excel")
    })?;
    if header_rows > 0 {
        ensure!(
            map_span(first_row, first_row, own, true)?.is_some(),
            "row/column changes cannot delete the header row of table {name}"
        );
    }
    if totals_rows > 0 {
        ensure!(
            map_span(last_row, last_row, own, true)?.is_some(),
            "row/column changes cannot delete the totals row of table {name}"
        );
    }
    let (new_first_row, new_last_row) = mapped.rows.context("table rows")?;
    ensure!(
        new_last_row - new_first_row + 1 > header_rows + totals_rows,
        "row/column changes would leave table {name} without data rows"
    );
    let (new_first_column, new_last_column) = mapped.columns.context("table columns")?;
    let columns = child(root, "tableColumns").context("table without tableColumns")?;
    let old: Vec<_> = columns.children().filter(Node::is_element).collect();
    ensure!(
        old.len() as u32 == last_column - first_column + 1,
        "table {name} column count does not match its range"
    );
    let positions = (first_column..=last_column)
        .map(|column| Ok(map_span(column, column, own, false)?.map(|(p, _)| p)))
        .collect::<Result<Vec<_>>>()?;
    let mut position_index = BTreeMap::new();
    for (index, position) in positions.iter().enumerate() {
        if let Some(column) = position {
            position_index.entry(*column).or_insert(index);
        }
    }
    let mut names: BTreeSet<String> = old
        .iter()
        .zip(&positions)
        .filter(|(_, position)| position.is_some())
        .filter_map(|(column, _)| column.attribute("name"))
        .map(str::to_lowercase)
        .collect();
    let mut next_id = old
        .iter()
        .filter_map(|c| c.attribute("id")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1;
    let prefix = element_prefix(&original[old[0].range()])?;
    // Calculated-column formulas are written for the first data row; re-express
    // them from the old row that becomes the new first data row.
    let old_first_data = first_row + header_rows;
    let mut surviving_first_data = old_first_data;
    while map_span(surviving_first_data, surviving_first_data, own, true)?.is_none() {
        surviving_first_data += 1;
    }
    let data_shift = i64::from(surviving_first_data - old_first_data);
    let new_first_data = new_first_row + header_rows;
    let new_last_data = new_last_row - totals_rows;
    // Only inserted rows can lack an original table row. Derive their final
    // positions from the operations instead of visiting every row in the table.
    let mut inserted_rows = BTreeSet::new();
    for (index, operation) in own.iter().enumerate() {
        if !matches!(operation.kind, OperationKind::InsertRows) {
            continue;
        }
        for offset in 0..operation.count {
            let Some(initial) = operation.at.checked_add(offset) else {
                continue;
            };
            let mut position = Some(initial);
            for later in &own[index + 1..] {
                position = position
                    .and_then(|row| transform_index(row, std::slice::from_ref(*later), true));
            }
            if let Some(row) = position.filter(|row| (new_first_data..=new_last_data).contains(row))
            {
                inserted_rows.insert(row);
            }
        }
    }
    let mut inner = String::new();
    for column in new_first_column..=new_last_column {
        if let Some(&index) = position_index.get(&column) {
            // An existing column's name and totals label live in this part too,
            // already set to what is written over them (see `LabelEdits`).
            for (rows, row, label) in [
                (header_rows, new_first_row, old[index].attribute("name")),
                (
                    totals_rows,
                    new_last_row,
                    old[index].attribute("totalsRowLabel"),
                ),
            ] {
                ensure!(
                    rows == 0
                        || changes
                            .get(&(sheet.to_owned(), row, column))
                            .is_none_or(|value| label.is_some_and(|label| value == label)),
                    "{sheet}!{}{row} is a header or totals cell of table {name} whose table definition was not updated",
                    column_name(column)?
                );
            }
            let (xml, calculated) =
                rewrite_table_column(original, old[index], sheet, moves, data_shift)?;
            inner.push_str(&xml);
            if let Some(calculated) = calculated {
                for row in &inserted_rows {
                    let formula = shift_relative(&calculated, i64::from(row - new_first_data), 0)?;
                    formulas.insert((sheet.to_owned(), *row, column), formula);
                }
            }
            continue;
        }
        let header = (sheet.to_owned(), new_first_row, column);
        let column_name = match (header_rows > 0).then(|| changes.get(&header)).flatten() {
            Some(value) => super::table_labels::check_label(value, true)
                .with_context(|| format!("the header of a new column in table {name}"))?
                .to_owned(),
            None => (1..)
                .map(|n| format!("Column{n}"))
                .find(|candidate| !names.contains(&candidate.to_lowercase()))
                .unwrap(),
        };
        ensure!(
            names.insert(column_name.to_lowercase()),
            "table {name} would have duplicate column name {column_name}"
        );
        if header_rows > 0 {
            changes.entry(header).or_insert_with(|| json!(column_name));
        }
        inner.push_str(&format!(
            r#"<{prefix}tableColumn id="{next_id}" name="{}"/>"#,
            xml_attr(&column_name)
        ));
        next_id += 1;
    }
    let mut attributes = AttributeEdits::default();
    attributes.set(original, root, "ref", &mapped.render()?)?;
    let mut edits = vec![];
    let columns_open = opening_range(original, columns)?;
    let columns_close = original[..columns.range().end]
        .rfind("</")
        .context("tableColumns has no closing tag")?;
    let count = (new_last_column - new_first_column + 1).to_string();
    let opening = &original[columns_open.clone()];
    let opening = if columns.attribute("count").is_some() {
        replace_xml_attribute(opening, "count", &count)?
    } else {
        opening.to_owned()
    };
    edits.push((
        columns_open.start..columns_close,
        format!("{opening}{inner}"),
    ));
    let mut removals = vec![];
    for node in root
        .descendants()
        .filter(|n| n.is_element() && !n.ancestors().any(|a| a == columns))
    {
        match node.tag_name().name() {
            "autoFilter" | "sortState" | "sortCondition" => {
                if let Some(reference) = node.attribute("ref") {
                    let area = Area::parse(reference)?;
                    // The filter and the sort of all the data reach to its
                    // end, also over rows added there above the totals.
                    let whole = area
                        .rows
                        .is_some_and(|(_, last)| last == last_row - totals_rows);
                    let mut mapped = map_area(area, own)?;
                    if whole && let Some((_, last)) = mapped.as_mut().and_then(|m| m.rows.as_mut())
                    {
                        *last = new_last_data;
                    }
                    match mapped {
                        Some(new) if new != area => {
                            attributes.set(original, node, "ref", &new.render()?)?
                        }
                        Some(_) => {}
                        None => removals.push(node.range()),
                    }
                }
            }
            "filterColumn" => {
                filter_column_edit(original, node, own, &mut removals, &mut attributes)?
            }
            _ => {}
        }
    }
    edits.extend(attributes.into_edits());
    apply_edits(original, edits, removals)
}

fn element_prefix(raw: &str) -> Result<String> {
    let tag = raw[1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()
        .context("invalid XML element")?;
    Ok(tag
        .rsplit_once(':')
        .map(|(p, _)| format!("{p}:"))
        .unwrap_or_default())
}

/// Moves pivot cache source ranges and pivot tables placed on edited sheets,
/// as Excel does: the source range follows the cells and the cache is not
/// refreshed. Deleting the whole source or cutting through a pivot table is
/// rejected.
pub(super) fn relocate_pivots(
    parts: &BTreeMap<String, Vec<u8>>,
    sheets: &[Value],
    operations: &[StructuralOperation],
    patched: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    for (part, bytes) in parts {
        if !(part.starts_with("xl/pivotCache/pivotCacheDefinition") && part.ends_with(".xml")) {
            continue;
        }
        let original = text_of(bytes)?;
        let doc = xml(bytes)?;
        let mut attributes = AttributeEdits::default();
        for source in doc
            .descendants()
            .filter(|n| n.has_tag_name((NS, "worksheetSource")))
        {
            let (Some(sheet), Some(reference)) =
                (source.attribute("sheet"), source.attribute("ref"))
            else {
                continue;
            };
            let own = sheet_operations(sheet, operations);
            if own.is_empty() {
                continue;
            }
            let area = Area::parse(reference)?;
            let mapped = map_area(area, &own)?.with_context(|| {
                format!("row/column changes would delete the source of pivot cache {part}")
            })?;
            if mapped != area {
                attributes.set(original, source, "ref", &mapped.render()?)?;
            }
        }
        let edits: Vec<_> = attributes.into_edits().collect();
        if !edits.is_empty() {
            patched.insert(
                part.clone(),
                apply_edits(original, edits, vec![])?.into_bytes(),
            );
        }
    }
    for sheet in sheets {
        let name = string(&sheet["name"])?;
        let own = sheet_operations(name, operations);
        if own.is_empty() {
            continue;
        }
        for part in related_parts(parts, string(&sheet["part"])?, "/pivotTable")? {
            let original = text_of(&parts[&part])?;
            let doc = xml(original.as_bytes())?;
            let root = doc.root_element();
            let location = child(root, "location").context("pivot table without location")?;
            let area = Area::parse(
                location
                    .attribute("ref")
                    .context("pivot location without ref")?,
            )?;
            let pivot = root.attribute("name").unwrap_or(&part);
            operations_meeting(area, &own, &format!("pivot table {pivot}"))?;
            let mapped = map_area(area, &own)?
                .filter(|mapped| same_size(area, *mapped))
                .with_context(|| {
                    format!("row/column changes cannot cut through pivot table {pivot} on {name}; change it in Excel")
                })?;
            if mapped != area {
                let mut attributes = AttributeEdits::default();
                attributes.set(original, location, "ref", &mapped.render()?)?;
                let updated = apply_edits(original, attributes.into_edits().collect(), vec![])?;
                patched.insert(part, updated.into_bytes());
            }
        }
    }
    Ok(())
}

/// Rewrites defined names (including print areas and print titles).
pub(super) fn relocate_defined_names(workbook: &str, moves: &Moves<'_>) -> Result<Option<String>> {
    let doc = xml(workbook.as_bytes())?;
    let mut edits = vec![];
    for name in doc
        .descendants()
        .filter(|n| n.has_tag_name((NS, "definedName")))
    {
        if let (Some(text), Some(text_node)) = (name.text(), name.children().find(Node::is_text)) {
            let rewritten = moves.rewrite(text, None)?;
            if rewritten != text {
                edits.push((text_node.range(), xml_attr(&rewritten)));
            }
        }
    }
    (!edits.is_empty())
        .then(|| apply_edits(workbook, edits, vec![]))
        .transpose()
}

/// Rewrites chart series and label references (`c:f`, chartex `cx:f`).
/// Cached values stay; Excel refreshes them from the cells on open.
pub(super) fn relocate_charts(
    parts: &BTreeMap<String, Vec<u8>>,
    moves: &Moves<'_>,
    patched: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    for (part, bytes) in parts {
        if !(part.starts_with("xl/charts/") && part.ends_with(".xml")) || part[10..].contains('/') {
            continue;
        }
        let original = text_of(bytes)?;
        let doc = xml(bytes)?;
        let mut edits = vec![];
        for formula in doc
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "f")
        {
            if let (Some(text), Some(text_node)) =
                (formula.text(), formula.children().find(Node::is_text))
            {
                let rewritten = moves.rewrite(text, None)?;
                if rewritten != text {
                    edits.push((text_node.range(), xml_attr(&rewritten)));
                }
            }
        }
        if !edits.is_empty() {
            patched.insert(
                part.clone(),
                apply_edits(original, edits, vec![])?.into_bytes(),
            );
        }
    }
    Ok(())
}

/// The calculation chain lists formula cells by address; after cells move it
/// no longer matches and Excel reports the file as damaged. Excel rebuilds it.
pub(super) fn drop_calc_chain(
    parts: &BTreeMap<String, Vec<u8>>,
    patched: &mut BTreeMap<String, Vec<u8>>,
    removed: &mut BTreeSet<String>,
) -> Result<()> {
    const PART: &str = "xl/calcChain.xml";
    if !parts.contains_key(PART) {
        return Ok(());
    }
    removed.insert(PART.to_owned());
    for (name, element, matches) in [
        (
            "xl/_rels/workbook.xml.rels",
            (PKG_REL, "Relationship"),
            (|n: Node<'_, '_>| {
                n.attribute("Type")
                    .is_some_and(|t| t.ends_with("/calcChain"))
            }) as fn(Node<'_, '_>) -> bool,
        ),
        (
            "[Content_Types].xml",
            (CONTENT_TYPES, "Override"),
            |n: Node<'_, '_>| n.attribute("PartName") == Some("/xl/calcChain.xml"),
        ),
    ] {
        let current = match patched.get(name).or_else(|| parts.get(name)) {
            Some(bytes) => text_of(bytes)?.to_owned(),
            None => continue,
        };
        let doc = xml(current.as_bytes())?;
        let removals: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name(element) && matches(*n))
            .map(|n| n.range())
            .collect();
        if !removals.is_empty() {
            let updated = apply_edits(&current, vec![], removals)?;
            patched.insert(name.to_owned(), updated.into_bytes());
        }
    }
    Ok(())
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    #[test]
    fn table_source_prefers_label_edit() {
        let parts = BTreeMap::from([
            ("xl/tables/table1.xml".to_owned(), b"original".to_vec()),
            ("xl/tables/table2.xml".to_owned(), b"untouched".to_vec()),
        ]);
        let labeled = BTreeMap::from([("xl/tables/table1.xml".to_owned(), "edited".to_owned())]);
        assert_eq!(
            table_source(&parts, &labeled, "xl/tables/table1.xml").unwrap(),
            "edited"
        );
        assert_eq!(
            table_source(&parts, &labeled, "xl/tables/table2.xml").unwrap(),
            "untouched"
        );
    }

    #[test]
    #[ignore = "manual workbook part copy performance measurement"]
    fn measure_workbook_part_copy() {
        use std::{hint::black_box, time::Instant};

        let mut parts = BTreeMap::new();
        for index in 0..64 {
            parts.insert(
                format!("xl/media/image{index}.bin"),
                vec![index as u8; 1_048_576],
            );
        }
        parts.insert("xl/tables/table1.xml".to_owned(), b"original".to_vec());
        let labeled = BTreeMap::from([("xl/tables/table1.xml".to_owned(), "edited".to_owned())]);
        let start = Instant::now();
        for _ in 0..3 {
            let mut copied = black_box(parts.clone());
            for (part, text) in &labeled {
                copied.insert(part.clone(), text.clone().into_bytes());
            }
            black_box(copied);
        }
        let copy_us = start.elapsed().as_micros();
        let start = Instant::now();
        for _ in 0..3 {
            black_box(table_source(&parts, &labeled, "xl/tables/table1.xml").unwrap());
        }
        eprintln!(
            "workbook_part_copy_3x_us={copy_us} overlay_3x_us={}",
            start.elapsed().as_micros()
        );
    }

    const TABLE: &str = "xl/tables/table1.xml";

    fn operation(kind: OperationKind, at: u32, count: u32) -> StructuralOperation {
        StructuralOperation {
            id: "o".to_owned(),
            sheet: "S".to_owned(),
            kind,
            at,
            count,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band: None,
            unmerged: vec![],
        }
    }

    fn related(kind: &str, target: &str) -> Vec<u8> {
        format!(r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="r1" Type="{REL}/{kind}" Target="{target}"/></Relationships>"#).into_bytes()
    }

    fn sheets() -> Vec<Value> {
        vec![
            json!({"name":"S","part":"xl/worksheets/sheet1.xml"}),
            json!({"name":"T","part":"xl/worksheets/sheet2.xml"}),
        ]
    }

    /// What moving the table `A1:C4` of the sheet S (品名, 数量, 金額 of a
    /// calculated formula, filtered by 金額) leaves.
    struct Moved {
        table: String,
        changes: Changes,
        formulas: NewFormulas,
    }

    impl Moved {
        fn attribute(&self, element: &str, name: &str) -> Vec<String> {
            xml(self.table.as_bytes())
                .unwrap()
                .descendants()
                .filter(|n| n.tag_name().name() == element)
                .map(|n| n.attribute(name).unwrap_or("-").to_owned())
                .collect()
        }

        fn calculated(&self) -> String {
            let doc = xml(self.table.as_bytes()).unwrap();
            doc.descendants()
                .find(|n| n.tag_name().name() == "calculatedColumnFormula")
                .and_then(|n| n.text())
                .unwrap_or_default()
                .to_owned()
        }
    }

    fn moved(operations: &[StructuralOperation], written: &[(u32, u32, Value)]) -> Result<Moved> {
        moved_with(operations, written, "")
    }

    fn moved_with(
        operations: &[StructuralOperation],
        written: &[(u32, u32, Value)],
        attributes: &str,
    ) -> Result<Moved> {
        // The filter leaves the totals out, as Excel writes it.
        let filtered = if attributes.is_empty() {
            "A1:C4"
        } else {
            "A1:C3"
        };
        let table = format!(
            r#"<table xmlns="{NS}" id="1" name="Data" displayName="Data" ref="A1:C4"{attributes}><autoFilter ref="{filtered}"><filterColumn colId="2"><filters><filter val="1"/></filters></filterColumn></autoFilter><tableColumns count="3"><tableColumn id="1" name="品名"/><tableColumn id="2" name="数量"/><tableColumn id="7" name="金額"><calculatedColumnFormula>B2*10</calculatedColumnFormula></tableColumn></tableColumns></table>"#
        );
        let parts = BTreeMap::from([
            (
                "xl/worksheets/_rels/sheet1.xml.rels".to_owned(),
                related("table", "../tables/table1.xml"),
            ),
            (TABLE.to_owned(), table.clone().into_bytes()),
        ]);
        let sheets = sheets();
        let moves = Moves::new(
            operations,
            removed_table_columns(&parts, &sheets, operations)?,
        );
        let mut changes: Changes = written
            .iter()
            .map(|(row, column, value)| (("S".to_owned(), *row, *column), value.clone()))
            .collect();
        let mut formulas = NewFormulas::new();
        let mut patched = BTreeMap::new();
        relocate_tables(
            &parts,
            &BTreeMap::new(),
            &sheets,
            &moves,
            &mut changes,
            &mut formulas,
            &mut patched,
        )?;
        Ok(Moved {
            table: patched
                .remove(TABLE)
                .map_or(table, |bytes| String::from_utf8(bytes).unwrap()),
            changes,
            formulas,
        })
    }

    fn refusal(operations: &[StructuralOperation], written: &[(u32, u32, Value)]) -> String {
        match moved(operations, written) {
            Ok(moved) => panic!("the table was moved: {}", moved.table),
            Err(error) => format!("{error:#}"),
        }
    }

    #[test]
    fn rows_inserted_in_a_table_take_its_calculated_formulas() {
        let moved = moved(&[operation(OperationKind::InsertRows, 3, 2)], &[]).unwrap();
        assert_eq!(moved.attribute("table", "ref"), ["A1:C6"]);
        assert_eq!(moved.attribute("autoFilter", "ref"), ["A1:C6"]);
        assert_eq!(
            moved.formulas,
            NewFormulas::from([
                (("S".to_owned(), 3, 3), "B3*10".to_owned()),
                (("S".to_owned(), 4, 3), "B4*10".to_owned()),
            ])
        );
        // Rows put above the table move it and fill nothing.
        let below = self::moved(&[operation(OperationKind::InsertRows, 1, 2)], &[]).unwrap();
        assert_eq!(below.attribute("table", "ref"), ["A3:C6"]);
        assert_eq!(below.calculated(), "B4*10");
        assert!(below.formulas.is_empty());
    }

    /// The filter goes to the last row of the data, also when rows are put
    /// between it and the totals.
    #[test]
    fn the_filter_of_a_table_reaches_the_rows_above_its_totals() {
        for (at, filtered) in [(3, "A1:C5"), (4, "A1:C5"), (1, "A3:C5")] {
            let moved = moved_with(
                &[operation(OperationKind::InsertRows, at, 2)],
                &[],
                r#" totalsRowCount="1""#,
            )
            .unwrap();
            assert_eq!(moved.attribute("autoFilter", "ref"), [filtered], "{at}");
        }
    }

    #[test]
    fn a_column_inserted_in_a_table_is_one_of_it() {
        let insert = [operation(OperationKind::InsertColumns, 2, 1)];
        let unnamed = moved(&insert, &[]).unwrap();
        assert_eq!(unnamed.attribute("table", "ref"), ["A1:D4"]);
        assert_eq!(
            unnamed.attribute("tableColumn", "name"),
            ["品名", "Column1", "数量", "金額"]
        );
        assert_eq!(unnamed.attribute("tableColumn", "id"), ["1", "8", "2", "7"]);
        assert_eq!(unnamed.attribute("tableColumns", "count"), ["4"]);
        assert_eq!(unnamed.attribute("filterColumn", "colId"), ["3"]);
        assert_eq!(unnamed.calculated(), "C2*10");
        assert_eq!(unnamed.changes[&("S".to_owned(), 1, 2)], "Column1");
        // The heading written over it names it.
        let named = moved(&insert, &[(1, 2, json!("単価"))]).unwrap();
        assert_eq!(
            named.attribute("tableColumn", "name"),
            ["品名", "単価", "数量", "金額"]
        );
        assert!(refusal(&insert, &[(1, 2, json!("数量"))]).contains("duplicate column name"));
        assert!(refusal(&insert, &[(1, 2, json!(5))]).contains("must be text"));
    }

    #[test]
    fn a_deleted_column_leaves_the_table_and_its_formulas() {
        let moved = moved(&[operation(OperationKind::DeleteColumns, 2, 1)], &[]).unwrap();
        assert_eq!(moved.attribute("table", "ref"), ["A1:B4"]);
        assert_eq!(moved.attribute("tableColumn", "name"), ["品名", "金額"]);
        assert_eq!(moved.attribute("filterColumn", "colId"), ["1"]);
        assert_eq!(moved.calculated(), "#REF!*10");
    }

    /// The calculated formula is written for the first data row, also when
    /// that row is one after the rows deleted.
    #[test]
    fn the_calculated_formula_stays_that_of_the_first_data_row() {
        let moved = moved(&[operation(OperationKind::DeleteRows, 2, 2)], &[]).unwrap();
        assert_eq!(moved.attribute("table", "ref"), ["A1:C2"]);
        assert_eq!(moved.calculated(), "B2*10");
    }

    #[test]
    fn changes_that_would_break_a_table_are_refused() {
        let delete = |at, count| [operation(OperationKind::DeleteRows, at, count)];
        assert!(refusal(&delete(1, 1), &[]).contains("header row of table Data"));
        assert!(refusal(&delete(1, 4), &[]).contains("would delete table Data"));
        assert!(refusal(&delete(2, 3), &[]).contains("without data rows"));
        let totals = moved_with(&delete(4, 1), &[], r#" totalsRowCount="1""#)
            .err()
            .expect("the totals row is kept");
        assert!(totals.to_string().contains("totals row"), "{totals}");
        // A heading written over a column there needs the column renamed.
        let heading = refusal(
            &[operation(OperationKind::InsertRows, 1, 1)],
            &[(2, 1, json!("別名"))],
        );
        assert!(
            heading.contains("table definition was not updated"),
            "{heading}"
        );
    }

    /// The parts of a pivot table placed at D3:E6 of T reading S!A1:C4.
    fn pivot() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            (
                "xl/pivotCache/pivotCacheDefinition1.xml".to_owned(),
                format!(r#"<pivotCacheDefinition xmlns="{NS}"><cacheSource type="worksheet"><worksheetSource ref="A1:C4" sheet="S"/></cacheSource></pivotCacheDefinition>"#).into_bytes(),
            ),
            (
                "xl/worksheets/_rels/sheet2.xml.rels".to_owned(),
                related("pivotTable", "../pivotTables/pivotTable1.xml"),
            ),
            (
                "xl/pivotTables/pivotTable1.xml".to_owned(),
                format!(r#"<pivotTableDefinition xmlns="{NS}" name="集計"><location ref="D3:E6" firstHeaderRow="1"/></pivotTableDefinition>"#).into_bytes(),
            ),
        ])
    }

    fn pivots(
        sheet: &str,
        kind: OperationKind,
        at: u32,
        count: u32,
    ) -> Result<BTreeMap<String, Vec<u8>>> {
        let mut operation = operation(kind, at, count);
        operation.sheet = sheet.to_owned();
        let mut patched = BTreeMap::new();
        relocate_pivots(&pivot(), &sheets(), &[operation], &mut patched)?;
        Ok(patched)
    }

    #[test]
    fn a_pivot_table_follows_its_source_and_its_place() {
        let grown = pivots("S", OperationKind::InsertRows, 3, 2).unwrap();
        assert_eq!(grown.len(), 1);
        let cache = text_of(&grown["xl/pivotCache/pivotCacheDefinition1.xml"]).unwrap();
        assert!(cache.contains(r#"ref="A1:C6""#), "{cache}");
        let moved = pivots("T", OperationKind::InsertColumns, 1, 1).unwrap();
        assert_eq!(moved.len(), 1);
        let table = text_of(&moved["xl/pivotTables/pivotTable1.xml"]).unwrap();
        assert!(table.contains(r#"ref="E3:F6""#), "{table}");
        // Below both, nothing changes.
        assert!(
            pivots("S", OperationKind::InsertRows, 9, 1)
                .unwrap()
                .is_empty()
        );
        assert!(
            pivots("T", OperationKind::InsertRows, 9, 1)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_pivot_table_is_not_cut_and_its_source_is_not_deleted() {
        let source = pivots("S", OperationKind::DeleteRows, 1, 4).unwrap_err();
        assert!(source.to_string().contains("delete the source"), "{source}");
        for (kind, at) in [
            (OperationKind::InsertRows, 4),
            (OperationKind::DeleteRows, 4),
            (OperationKind::DeleteColumns, 4),
        ] {
            let cut = pivots("T", kind, at, 1).unwrap_err();
            assert!(
                cut.to_string().contains("cut through pivot table 集計"),
                "{cut}"
            );
        }
    }
}
