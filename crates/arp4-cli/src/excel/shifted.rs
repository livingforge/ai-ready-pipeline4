//! The cells of a worksheet whose operations shift cells within a band
//! (`insert_cells`, `delete_cells`). Such cells leave their rows, so the
//! sheet is laid out cell by cell rather than row by row: its cells and rows
//! are taken from the original and every operation is applied in the order
//! recorded, Excel's way. Whole rows carry their attributes; cells move with
//! the operations that move them, and inserted cells take the format of the
//! cell before them, as Excel formats inserted rows, columns and cells. The
//! cells are then written where they end, with their formulas rewritten.
use super::*;

/// What a place of the laid-out sheet holds.
enum Slot<'a> {
    /// A cell of the original.
    Cell(Node<'a, 'a>),
    /// A cell an insertion formats, holding only that format (`s`), and the
    /// original cell of the style row it was made like, when a later
    /// operation deletes that row.
    Styled(Option<String>, Option<Node<'a, 'a>>),
}

/// A row of the laid-out sheet: the original row's opening tag, or the one
/// an inserted row takes from its style row; none for a row only cells make.
type RowTag = Option<String>;

/// The worksheet laid out as the operations go.
struct Layout<'a> {
    /// By (row, column).
    cells: BTreeMap<(u32, u32), Slot<'a>>,
    rows: BTreeMap<u32, RowTag>,
    /// Whether rows or columns give the cells left out of them a format, so
    /// that a cell like one of the default format is written.
    lined: bool,
}

impl<'a> Layout<'a> {
    fn style(&self, place: (u32, u32)) -> Option<String> {
        match self.cells.get(&place)? {
            Slot::Cell(cell) => self.kept(cell),
            Slot::Styled(style, _) => style.clone(),
        }
        .filter(|style| self.lined || style != "0")
    }

    /// The format `cell` gives one made like it, none for the default one
    /// where nothing else gives a cell left out a format.
    fn kept(&self, cell: &Node<'_, '_>) -> Option<String> {
        let style = cell.attribute("s").unwrap_or("0");
        (self.lined || style != "0").then(|| style.to_owned())
    }

    /// Applies one operation of the sheet; `style_rows` gives an inserted
    /// row's text and cells from the original row its style comes from, `done`
    /// are the operations applied before, and `deleted` whether an original
    /// row is deleted by any.
    fn apply(
        &mut self,
        operation: &StructuralOperation,
        style_rows: &BTreeMap<u32, (&str, Node<'a, 'a>)>,
        done: &[StructuralOperation],
        deleted: impl Fn(u32) -> bool,
        borders: &mut super::writeback::SharedBorders<'_>,
    ) -> Result<()> {
        ensure!(
            !matches!(operation.kind, OperationKind::MoveColumns { .. }),
            "{} moves columns of a sheet whose cells other operations shift within a band; record them separately",
            operation.id
        );
        let rows = operation.row_operation();
        // The formats inserted cells take: those of the cells before them
        // on the operation's axis, read before anything moves.
        let mut formats = vec![];
        if operation.insertion() && operation.at > 1 {
            let before = operation.at - 1;
            let crossing: Vec<u32> = match operation.band {
                Some((first, last)) => (first..=last).collect(),
                None if rows => vec![],
                None => self
                    .cells
                    .keys()
                    .map(|(row, _)| *row)
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect(),
            };
            for across in crossing {
                let place = if rows {
                    (before, across)
                } else {
                    (across, before)
                };
                if let Some(style) = self.style(place) {
                    // Across columns, Excel keeps only the borders the cells
                    // on both sides of the insertion draw alike.
                    let style = if rows {
                        style
                    } else {
                        let next = self.style((across, operation.at));
                        borders.between(&style, next.as_deref())?
                    };
                    formats.push((across, style));
                }
            }
        }
        let mut cells = BTreeMap::new();
        for ((row, column), slot) in std::mem::take(&mut self.cells) {
            if !operation.moves_cell(column, row) {
                cells.insert((row, column), slot);
                continue;
            }
            let position = if rows { row } else { column };
            let Some(moved) = shift_index(position, operation) else {
                ensure!(
                    !operation.insertion(),
                    "{} would push cells past the end of the sheet",
                    operation.id
                );
                continue;
            };
            ensure!(
                moved <= if rows { MAX_ROW } else { MAX_COLUMN },
                "{} would push cells past the end of the sheet; delete cells at the end first",
                operation.id
            );
            cells.insert(if rows { (moved, column) } else { (row, moved) }, slot);
        }
        self.cells = cells;
        if rows && operation.whole() {
            let mut moved = BTreeMap::new();
            for (row, tag) in std::mem::take(&mut self.rows) {
                if let Some(row) = shift_index(row, operation) {
                    moved.insert(row, tag);
                }
            }
            self.rows = moved;
            if operation.insertion() {
                let current = operation.row_above(done).or_else(|| {
                    let from = operation.style_from?;
                    transform_index(from, done, true)
                });
                for offset in 0..operation.count {
                    let row = operation.at + offset;
                    let template = operation
                        .style_from
                        .map(|from| from + offset % operation.style_rows.max(1));
                    let tag = template
                        .and_then(|from| style_rows.get(&from))
                        .map(|(raw, _)| inserted_row_tag(raw, row))
                        .transpose()?;
                    self.rows.insert(row, tag);
                    // Excel formats every cell of an inserted row like its
                    // style row, the empty ones that draw borders included.
                    let Some(source) =
                        current.map(|row| row + offset % operation.style_rows.max(1))
                    else {
                        // The style row is deleted: its cells as they were.
                        let line = template.and_then(|from| style_rows.get(&from));
                        for cell in line.iter().flat_map(|(_, line)| {
                            line.children().filter(|n| n.has_tag_name((NS, "c")))
                        }) {
                            let (column, _) =
                                coordinate(cell.attribute("r").context("missing cell address")?)?;
                            if let Some(column) = transform_index(column, done, false) {
                                let style = self.kept(&cell);
                                self.cells
                                    .insert((row, column), Slot::Styled(style, Some(cell)));
                            }
                        }
                        continue;
                    };
                    let source = if source >= operation.at {
                        source + operation.count
                    } else {
                        source
                    };
                    let moves = template.is_some_and(&deleted);
                    let styled: Vec<(u32, Slot<'a>)> = self
                        .cells
                        .range((source, 0)..=(source, u32::MAX))
                        .filter_map(|(&(_, column), slot)| {
                            let held = match slot {
                                Slot::Cell(cell) => Some(*cell),
                                Slot::Styled(_, held) => *held,
                            }
                            .filter(|_| moves);
                            let style = self.style((source, column));
                            (style.is_some() || held.is_some())
                                .then_some((column, Slot::Styled(style, held)))
                        })
                        .collect();
                    for (column, slot) in styled {
                        self.cells.insert((row, column), slot);
                    }
                }
                return Ok(());
            }
        }
        for offset in 0..if operation.insertion() {
            operation.count
        } else {
            0
        } {
            let along = operation.at + offset;
            for (across, style) in &formats {
                let place = if rows {
                    (along, *across)
                } else {
                    (*across, along)
                };
                self.cells
                    .insert(place, Slot::Styled(Some(style.clone()), None));
            }
        }
        Ok(())
    }
}

/// The first and last column a row gives a format in, with the format.
type Across<'f> = ((u32, u32), &'f str);

/// The formats rows and columns give the cells left out of them, as areas,
/// those of rows before those of columns.
struct Lines<'f> {
    rows: writeback::FormatAreas<'f>,
    columns: writeback::FormatAreas<'f>,
}

impl<'f> Lines<'f> {
    /// The formats of the original's lines after `operations`, or after those
    /// of whole rows and columns alone: what the cells left out have then, and
    /// what the lines give the cells at their places.
    fn after(
        formats: &'f super::writeback::CellFormats<'_>,
        operations: &[StructuralOperation],
        whole: bool,
    ) -> Result<Self> {
        let (mut rows, mut columns) = formats.lines();
        for (index, operation) in operations.iter().enumerate() {
            if whole && !operation.whole() {
                continue;
            }
            for areas in [&mut rows, &mut columns] {
                let mut moved = Vec::with_capacity(areas.len());
                for (area, style) in std::mem::take(areas) {
                    if pushed_out(area, operation) {
                        continue;
                    }
                    let (own, alike) =
                        super::formatting::through(area, operation, &operations[..index], None)?;
                    moved.extend(own.into_iter().chain(alike).map(|area| (area, style)));
                }
                *areas = moved;
            }
        }
        Ok(Self { rows, columns })
    }

    /// The formats by the rows that give one, with the columns they give it in.
    fn by_row(&self) -> BTreeMap<u32, Vec<Across<'f>>> {
        let mut found: BTreeMap<u32, Vec<_>> = BTreeMap::new();
        for (area, style) in &self.rows {
            for row in area.first_row()..=area.last_row() {
                let columns = (area.first_column(), area.last_column());
                found.entry(row).or_default().push((columns, *style));
            }
        }
        found
    }
}

/// Whether the insertion `operation` pushes the cells of `area` it reaches
/// past the end of the sheet.
fn pushed_out(area: Area, operation: &StructuralOperation) -> bool {
    let (first, max) = if operation.row_operation() {
        (area.first_row(), MAX_ROW)
    } else {
        (area.first_column(), MAX_COLUMN)
    };
    operation.insertion() && first >= operation.at && first.saturating_add(operation.count) > max
}

/// The cells left out, by (row, column), whose format is another than the one
/// their row or column gives where `operations` shift them to within a band.
/// Excel keeps such a cell with its format; `held` tells the places of cells.
fn left_out<'f>(
    formats: &'f super::writeback::CellFormats<'_>,
    operations: &[StructuralOperation],
    held: impl Fn((u32, u32)) -> bool,
) -> Result<Vec<((u32, u32), &'f str)>> {
    let own = Lines::after(formats, operations, false)?;
    let given = Lines::after(formats, operations, true)?;
    let (own_rows, given_rows) = (own.by_row(), given.by_row());
    let rows: BTreeSet<u32> = own_rows.keys().chain(given_rows.keys()).copied().collect();
    let mut found = vec![];
    // Where rows give no format, the columns do.
    for (area, style) in &own.columns {
        for (line, other) in given.columns.iter().filter(|(_, other)| other != style) {
            let columns = (
                area.first_column().max(line.first_column()),
                area.last_column().min(line.last_column()),
            );
            let span = (
                area.first_row().max(line.first_row()),
                area.last_row().min(line.last_row()),
            );
            debug_assert_ne!(style, other);
            if columns.0 > columns.1 {
                continue;
            }
            for row in (span.0..=span.1).filter(|row| !rows.contains(row)) {
                for column in (columns.0..=columns.1).filter(|column| !held((row, *column))) {
                    found.push(((row, column), *style));
                }
            }
        }
    }
    let none = vec![];
    for &row in &rows {
        let on_row = |columns: &[(Area, &'f str)]| -> Vec<((u32, u32), &'f str)> {
            columns
                .iter()
                .filter(|(area, _)| (area.first_row()..=area.last_row()).contains(&row))
                .map(|(area, style)| ((area.first_column(), area.last_column()), *style))
                .collect()
        };
        let layers = [
            own_rows.get(&row).unwrap_or(&none),
            &on_row(&own.columns),
            given_rows.get(&row).unwrap_or(&none),
            &on_row(&given.columns),
        ];
        // The columns the formats change at.
        let mut edges: BTreeSet<u32> = layers
            .iter()
            .flat_map(|layer| {
                layer
                    .iter()
                    .flat_map(|((first, last), _)| [*first, last + 1])
            })
            .collect();
        edges.insert(MAX_COLUMN + 1);
        let style = |layers: &[&Vec<((u32, u32), &'f str)>], column: u32| {
            layers.iter().find_map(|layer| {
                layer
                    .iter()
                    .find(|((first, last), _)| (*first..=*last).contains(&column))
                    .map(|(_, style)| *style)
            })
        };
        let edges: Vec<u32> = edges.into_iter().collect();
        for pair in edges.windows(2) {
            if let (Some(own), Some(given)) =
                (style(&layers[..2], pair[0]), style(&layers[2..], pair[0]))
                && own != given
            {
                for column in (pair[0]..pair[1]).filter(|column| !held((row, *column))) {
                    found.push(((row, column), own));
                }
            }
        }
    }
    Ok(found)
}

/// The opening tag an inserted row `row` takes from its style row's `raw`
/// XML: shown even when that row is hidden or collapsed.
fn inserted_row_tag(raw: &str, row: u32) -> Result<String> {
    let (opening, _) = xml_opening(raw)?;
    let opening = replace_xml_attribute(opening, "r", &row.to_string())?;
    let opening = remove_xml_attribute(&opening, "hidden")?;
    remove_xml_attribute(&opening, "collapsed")
}

/// The rows of `sheet_data` as the sheet's `operations` leave them, with the
/// values of `changes` and the calculated column formulas of
/// `table_formulas` written in, both by final (row, column).
pub(super) fn shifted_rows(
    sheet_data: Node<'_, '_>,
    prefix: &str,
    context: &RowTransform<'_, '_, '_>,
    formats: &super::writeback::CellFormats<'_>,
    table_formulas: &BTreeMap<(u32, u32), &str>,
    borders: &mut super::writeback::SharedBorders<'_>,
) -> Result<Vec<RowOutput>> {
    let mut layout = Layout {
        cells: BTreeMap::new(),
        rows: BTreeMap::new(),
        lined: formats.lines_give(),
    };
    let mut style_rows = BTreeMap::new();
    for row in sheet_data
        .children()
        .filter(|node| node.has_tag_name((NS, "row")))
    {
        let number: u32 = row.attribute("r").context("missing row number")?.parse()?;
        let raw = &context.original[row.range()];
        style_rows.insert(number, (raw, row));
        let (opening, _) = xml_opening(raw)?;
        layout.rows.insert(number, Some(opening.to_owned()));
        for cell in row.children().filter(|node| node.has_tag_name((NS, "c"))) {
            let (column, row) = coordinate(cell.attribute("r").context("missing cell address")?)?;
            layout.cells.insert((row, column), Slot::Cell(cell));
        }
    }
    for (index, operation) in context.operations.iter().enumerate() {
        layout.apply(
            operation,
            &style_rows,
            &context.operations[..index],
            |row| transform_index(row, context.operations, true).is_none(),
            borders,
        )?;
    }
    let left_out = left_out(formats, context.operations, |place| {
        layout.cells.contains_key(&place)
    })?;
    for (place, style) in left_out {
        let slot = Slot::Styled(Some(style.to_owned()), None);
        layout.cells.insert(place, slot);
    }
    // Rows the cells end in, the values and the formulas need.
    let mut numbers: BTreeSet<u32> = layout.rows.keys().copied().collect();
    numbers.extend(layout.cells.keys().map(|(row, _)| *row));
    numbers.extend(context.changes.keys().map(|(row, _)| *row));
    numbers.extend(table_formulas.keys().map(|(row, _)| *row));
    let mut output = Vec::with_capacity(numbers.len());
    for number in numbers {
        let opening = match layout.rows.get(&number).cloned().flatten() {
            Some(tag) => {
                // Cells moved into or out of the row leave its span of
                // columns behind; Excel does not need it.
                let tag = replace_xml_attribute(&tag, "r", &number.to_string())?;
                let tag = remove_xml_attribute(&tag, "spans")?;
                format!(
                    "{}>",
                    tag.trim_end_matches('>').trim_end_matches('/').trim_end()
                )
            }
            None => format!("<{prefix}row r=\"{number}\">"),
        };
        let tag = element_tag(&opening)?.to_owned();
        let mut row = RowOutput {
            number,
            raw: format!("{opening}</{tag}>"),
            cells: BTreeSet::new(),
        };
        let mut columns: BTreeSet<u32> = layout
            .cells
            .range((number, 0)..=(number, u32::MAX))
            .map(|(&(_, column), _)| column)
            .collect();
        columns.extend(
            context
                .changes
                .range((number, 0)..=(number, u32::MAX))
                .map(|(&(_, column), _)| column),
        );
        columns.extend(
            table_formulas
                .range((number, 0)..=(number, u32::MAX))
                .map(|(&(_, column), _)| column),
        );
        let mut cells = vec![];
        // A place without a cell has the format of the place it comes from,
        // not the one of the original cell of that address, which has moved.
        for column in columns {
            let address = format!("{}{number}", column_name(column)?);
            let slot = layout.cells.get(&(number, column));
            let value = context.changes.get(&(number, column));
            let rendered = match (slot, value) {
                (Some(Slot::Cell(cell)), Some(value)) => {
                    render_cell(context.original, *cell, &address, value, context.shared)?
                }
                (Some(Slot::Cell(cell)), None) => rewrite_cell(*cell, &address, context)?,
                (Some(Slot::Styled(style, held)), Some(value)) => {
                    let own = held
                        .map(|cell| own_text(cell, context.original, context.shared))
                        .transpose()?
                        .flatten();
                    let style = match style {
                        Some(style) => Some(style.clone()),
                        None => formats.shifted_style(number, column),
                    };
                    render_moved_cell(&address, value, prefix, style.as_deref(), own.as_ref())?
                }
                (None, Some(value)) => render_new_cell(
                    &address,
                    value,
                    prefix,
                    formats.shifted_style(number, column).as_deref(),
                )?,
                (slot, None) => {
                    let style: Option<String> = match slot {
                        Some(Slot::Styled(Some(style), _)) => Some(style.clone()),
                        // Made for the text alone, which is not written there.
                        Some(Slot::Styled(None, _))
                            if !table_formulas.contains_key(&(number, column)) =>
                        {
                            continue;
                        }
                        _ => formats.shifted_style(number, column),
                    };
                    let style = style
                        .map(|s: String| format!(" s=\"{}\"", xml_attr(&s)))
                        .unwrap_or_default();
                    match table_formulas.get(&(number, column)) {
                        Some(formula) => format!(
                            "<{prefix}c r=\"{address}\"{style}><{prefix}f>{}</{prefix}f></{prefix}c>",
                            xml_attr(formula)
                        ),
                        None => format!("<{prefix}c r=\"{address}\"{style}/>"),
                    }
                }
            };
            cells.push((column, rendered));
        }
        row.insert_cells(cells)?;
        output.push(row);
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation(
        kind: OperationKind,
        at: u32,
        count: u32,
        band: Option<(u32, u32)>,
    ) -> StructuralOperation {
        StructuralOperation {
            id: "op".into(),
            sheet: "S".into(),
            kind,
            at,
            count,
            style_from: None,
            style_rows: 1,
            style_above: false,
            merges: false,
            vba_unchanged: false,
            band,
            unmerged: vec![],
        }
    }

    /// Cells of column B (row 1) shifted down (right) from `at`.
    fn down(at: u32, count: u32) -> StructuralOperation {
        operation(OperationKind::InsertRows, at, count, Some((2, 2)))
    }

    fn up(at: u32, count: u32) -> StructuralOperation {
        operation(OperationKind::DeleteRows, at, count, Some((2, 2)))
    }

    /// The rows of the sheet whose `sheetData` holds `rows`, as `operations`
    /// leave them with `changes` written at their final places.
    fn shifted(
        rows: &str,
        operations: &[StructuralOperation],
        changes: &[((u32, u32), Value)],
    ) -> Result<String> {
        shifted_sheet(
            &format!(r#"<worksheet xmlns="{NS}"><sheetData>{rows}</sheetData></worksheet>"#),
            operations,
            changes,
        )
    }

    fn shifted_sheet(
        sheet: &str,
        operations: &[StructuralOperation],
        changes: &[((u32, u32), Value)],
    ) -> Result<String> {
        let doc = Document::parse(sheet)?;
        let sheet_data = child(doc.root_element(), "sheetData").unwrap();
        let parts = BTreeMap::new();
        let shared = SharedStrings::new(&parts);
        let moves = Moves::new(operations, BTreeMap::new());
        let changes: BTreeMap<(u32, u32), Value> = changes.iter().cloned().collect();
        let context = RowTransform {
            shared: &shared,
            original: sheet,
            original_row: 0,
            final_row: 0,
            sheet: "S",
            operations,
            moves: &moves,
            changes: &changes,
            // Structural operations always ask Excel to calculate again.
            recalc: true,
        };
        let formats = super::super::writeback::CellFormats::read(doc.root_element(), operations)?;
        let mut borders = super::super::writeback::SharedBorders::new(None);
        let rows = shifted_rows(
            sheet_data,
            "",
            &context,
            &formats,
            &BTreeMap::new(),
            &mut borders,
        )?;
        Ok(rows.into_iter().map(|row| row.raw).collect())
    }

    #[test]
    fn an_inserted_row_is_shown_with_the_attributes_of_its_style_row() {
        assert_eq!(
            inserted_row_tag(
                r#"<row r="3" spans="1:3" hidden="1" collapsed="1" ht="20" customHeight="1"><c r="A3"/></row>"#,
                7
            )
            .unwrap(),
            r#"<row r="7" spans="1:3" ht="20" customHeight="1">"#
        );
        assert_eq!(
            inserted_row_tag(r#"<x:row r="3" hidden="true"/>"#, 1_048_576).unwrap(),
            r#"<x:row r="1048576"/>"#
        );
    }

    /// The cells of the band below the insertion move down; those beside it
    /// stay, and the inserted cells take the format of the cell above.
    #[test]
    fn inserted_cells_push_the_bands_cells_down_and_take_the_format_above() {
        let rows = r#"<row r="1"><c r="B1" s="3"><v>9</v></c></row><row r="2" spans="1:3" ht="20" customHeight="1"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c><c r="C2"><v>3</v></c></row><row r="3"><c r="B3"><v>4</v></c></row>"#;
        assert_eq!(
            shifted(rows, &[down(2, 2)], &[]).unwrap(),
            concat!(
                r#"<row r="1"><c r="B1" s="3"><v>9</v></c></row>"#,
                r#"<row r="2" ht="20" customHeight="1"><c r="A2"><v>1</v></c><c r="B2" s="3"/><c r="C2"><v>3</v></c></row>"#,
                r#"<row r="3"><c r="B3" s="3"/></row>"#,
                r#"<row r="4"><c r="B4"><v>2</v></c></row>"#,
                r#"<row r="5"><c r="B5"><v>4</v></c></row>"#,
            )
        );
    }

    /// Excel leaves a cell inserted below one in the default format unformatted.
    #[test]
    fn cells_inserted_below_the_default_format_take_none() {
        let rows = r#"<row r="1"><c r="B1" s="0"><v>9</v></c></row><row r="2"><c r="B2"><v>2</v></c></row>"#;
        assert_eq!(
            shifted(rows, &[down(2, 1)], &[]).unwrap(),
            concat!(
                r#"<row r="1"><c r="B1" s="0"><v>9</v></c></row>"#,
                r#"<row r="2"></row>"#,
                r#"<row r="3"><c r="B3"><v>2</v></c></row>"#,
            )
        );
    }

    #[test]
    fn deleted_cells_are_filled_by_the_cells_below_in_the_band() {
        let rows = r#"<row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c></row><row r="3"><c r="A3"><v>3</v></c><c r="B3"><v>4</v></c></row>"#;
        assert_eq!(
            shifted(rows, &[up(2, 1)], &[]).unwrap(),
            concat!(
                r#"<row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>4</v></c></row>"#,
                r#"<row r="3"><c r="A3"><v>3</v></c></row>"#,
            )
        );
    }

    #[test]
    fn cells_shifted_right_take_the_format_of_the_cell_to_their_left() {
        let rows = r#"<row r="1"><c r="A1" s="2"><v>1</v></c><c r="B1"><v>2</v></c></row><row r="2"><c r="B2"><v>3</v></c></row>"#;
        let right = operation(OperationKind::InsertColumns, 2, 1, Some((1, 1)));
        assert_eq!(
            shifted(rows, &[right], &[]).unwrap(),
            concat!(
                r#"<row r="1"><c r="A1" s="2"><v>1</v></c><c r="B1" s="2"/><c r="C1"><v>2</v></c></row>"#,
                r#"<row r="2"><c r="B2"><v>3</v></c></row>"#,
            )
        );
    }

    /// Formulas name the cells where the band leaves them, their cached
    /// results left for Excel to calculate; values written land in the
    /// cells' final places.
    #[test]
    fn formulas_follow_the_shifted_cells_and_values_land_where_cells_end() {
        let rows = r#"<row r="1"><c r="C1"><f>A2+B2</f><v>3</v></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c></row>"#;
        assert_eq!(
            shifted(
                rows,
                &[down(2, 1)],
                &[((3, 2), json!(7)), ((2, 4), json!("x"))]
            )
            .unwrap(),
            concat!(
                r#"<row r="1"><c r="C1"><f>A2+B3</f></c></row>"#,
                r#"<row r="2"><c r="A2"><v>1</v></c><c r="D2" t="inlineStr"><is><t xml:space="preserve">x</t></is></c></row>"#,
                r#"<row r="3"><c r="B3" t="n"><v>7</v></c></row>"#,
            )
        );
    }

    /// A cell left out has the format of its row, or else its column, and
    /// takes it along; the default format is written where the lines at its
    /// place give another.
    #[test]
    fn cells_left_out_keep_the_formats_of_their_lines() {
        let sheet = |rows: &str| {
            format!(
                r#"<worksheet xmlns="{NS}"><cols><col min="2" max="3" width="9"/><col min="4" max="4" width="9" style="7"/></cols><sheetData>{rows}</sheetData></worksheet>"#
            )
        };
        let rows = r#"<row r="1" s="6" customFormat="1"><c r="A1" s="6"><v>1</v></c></row><row r="2"><c r="B2"><v>2</v></c></row>"#;
        let left = |at, band| operation(OperationKind::DeleteColumns, at, 1, Some(band));
        // Column D's format goes to C, and D takes that of E; row 1 has one
        // format all along.
        assert_eq!(
            shifted_sheet(&sheet(rows), &[left(2, (1, 2))], &[]).unwrap(),
            concat!(
                r#"<row r="1" s="6" customFormat="1"><c r="A1" s="6"><v>1</v></c></row>"#,
                r#"<row r="2"><c r="C2" s="7"/><c r="D2" s="0"/></row>"#,
            )
        );
        // Row 1's format goes down in column B and is that of the cell put in.
        assert_eq!(
            shifted_sheet(
                &sheet(rows),
                &[down(2, 1), down(2, 1), left(4, (3, 3))],
                &[]
            )
            .unwrap(),
            concat!(
                r#"<row r="1" s="6" customFormat="1"><c r="A1" s="6"><v>1</v></c></row>"#,
                r#"<row r="2"><c r="B2" s="6"/></row>"#,
                r#"<row r="3"><c r="B3" s="6"/><c r="D3" s="0"/></row>"#,
                r#"<row r="4"><c r="B4"><v>2</v></c></row>"#,
            )
        );
        // It outlives its column.
        let gone = operation(OperationKind::DeleteColumns, 4, 1, None);
        assert_eq!(
            shifted_sheet(&sheet(rows), &[left(2, (2, 2)), gone], &[]).unwrap(),
            concat!(
                r#"<row r="1" s="6" customFormat="1"><c r="A1" s="6"><v>1</v></c></row>"#,
                r#"<row r="2"><c r="C2" s="7"/></row>"#,
            )
        );
    }

    /// A value written where a cell of the default format moved to takes no
    /// format from the original cell of that address, which moved on.
    #[test]
    fn a_value_takes_no_format_of_the_cell_that_left_its_place() {
        let rows = r#"<row r="1"><c r="B1"><v>9</v></c></row><row r="2"><c r="B2" s="3"><v>2</v></c><c r="C2" s="4"><v>3</v></c></row>"#;
        assert_eq!(
            shifted(rows, &[down(2, 1)], &[((2, 2), json!(7))]).unwrap(),
            concat!(
                r#"<row r="1"><c r="B1"><v>9</v></c></row>"#,
                r#"<row r="2"><c r="B2" t="n"><v>7</v></c><c r="C2" s="4"><v>3</v></c></row>"#,
                r#"<row r="3"><c r="B3" s="3"><v>2</v></c></row>"#,
            )
        );
    }

    #[test]
    fn inserting_then_deleting_the_same_cells_restores_the_rows() {
        let rows = r#"<row r="1"><c r="B1" s="3"><v>9</v></c></row><row r="2"><c r="A2"><v>1</v></c><c r="B2"><v>2</v></c></row><row r="3"><c r="B3"><v>4</v></c></row>"#;
        assert_eq!(shifted(rows, &[down(2, 2), up(2, 2)], &[]).unwrap(), rows);
    }

    #[test]
    fn cells_pushed_past_the_last_row_are_refused() {
        let rows = r#"<row r="1048576"><c r="A1048576"><v>1</v></c></row>"#;
        // A cell beside the band stays where it is.
        assert!(shifted(rows, &[down(5, 1)], &[]).is_ok());
        let rows = r#"<row r="1048576"><c r="B1048576"><v>1</v></c></row>"#;
        let error = shifted(rows, &[down(5, 1)], &[]).unwrap_err().to_string();
        assert!(error.contains("past the end of the sheet"), "{error}");
        // Deleting cells above it makes room.
        assert!(shifted(rows, &[up(1, 1), down(5, 1)], &[]).is_ok());
    }

    #[test]
    fn columns_are_not_moved_on_a_sheet_whose_cells_shift_in_a_band() {
        let rows = r#"<row r="1"><c r="B1"><v>1</v></c></row>"#;
        let error = shifted(
            rows,
            &[
                down(2, 1),
                operation(OperationKind::MoveColumns { to: 3 }, 1, 1, None),
            ],
            &[],
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("record them separately"), "{error}");
    }

    /// Whole rows inserted among shifted cells take the tag and the cell
    /// formats of their style row, shown even when that row is hidden.
    #[test]
    fn whole_rows_inserted_take_their_style_rows_formats() {
        let rows = r#"<row r="1" hidden="1" ht="5" customHeight="1"><c r="A1" s="4"/><c r="B1" s="5"><v>1</v></c></row><row r="2"><c r="B2"><v>2</v></c></row>"#;
        let insert = StructuralOperation {
            style_from: Some(1),
            ..operation(OperationKind::InsertRows, 2, 1, None)
        };
        assert_eq!(
            shifted(rows, &[down(1, 1), insert], &[]).unwrap(),
            concat!(
                r#"<row r="1" hidden="1" ht="5" customHeight="1"><c r="A1" s="4"/></row>"#,
                r#"<row r="2" ht="5" customHeight="1"><c r="A2" s="4"/></row>"#,
                r#"<row r="3"><c r="B3" s="5"><v>1</v></c></row>"#,
                r#"<row r="4"><c r="B4"><v>2</v></c></row>"#,
            )
        );
    }

    /// A row or column inserted beside a cell of the default format has that
    /// format there, not the one its line gives cells left out; and a row
    /// under one inserted before takes the cells that one has by then.
    #[test]
    fn lines_inserted_take_the_cells_beside_them_as_they_are() {
        let rows = r#"<row r="1" s="6" customFormat="1"><c r="A1" s="6"/><c r="B1"/></row>"#;
        let column = operation(OperationKind::InsertColumns, 3, 1, None);
        assert_eq!(
            shifted(rows, &[down(5, 1), column], &[]).unwrap(),
            r#"<row r="1" s="6" customFormat="1"><c r="A1" s="6"/><c r="B1"/><c r="C1" s="0"/></row>"#
        );
        let rows = r#"<row r="1"><c r="A1" s="4"/><c r="B1" s="5"/></row>"#;
        let insert = |at, style_above| StructuralOperation {
            style_from: Some(1),
            style_above,
            ..operation(OperationKind::InsertRows, at, 1, None)
        };
        assert_eq!(
            shifted(rows, &[insert(2, false), up(1, 1), insert(3, true)], &[]).unwrap(),
            concat!(
                r#"<row r="1"><c r="A1" s="4"/><c r="B1" s="5"/></row>"#,
                r#"<row r="2"><c r="A2" s="4"/></row>"#,
                r#"<row r="3"><c r="A3" s="4"/></row>"#,
            )
        );
    }

    /// A row inserted like one deleted before has its cells as they were, and
    /// a value has the format of the row or column its place comes from.
    #[test]
    fn formats_go_with_the_places_and_outlive_their_rows() {
        let rows = r#"<row r="1"><c r="A1" s="4"/><c r="B1" s="5"><v>1</v></c></row><row r="2" s="6" customFormat="1"><c r="A2"><v>2</v></c></row>"#;
        let insert = StructuralOperation {
            style_from: Some(1),
            ..operation(OperationKind::InsertRows, 1, 1, None)
        };
        let delete = operation(OperationKind::DeleteRows, 1, 1, None);
        assert_eq!(
            shifted(rows, &[delete, insert, down(2, 1)], &[((3, 2), json!(7))]).unwrap(),
            concat!(
                r#"<row r="1"><c r="A1" s="4"/><c r="B1" s="5"/></row>"#,
                r#"<row r="2" s="6" customFormat="1"><c r="A2"><v>2</v></c><c r="B2" s="5"/></row>"#,
                r#"<row r="3"><c r="B3" s="6" t="n"><v>7</v></c></row>"#,
            )
        );
    }
}
