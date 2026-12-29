use super::*;

pub(super) fn operation_header(
    value: &Value,
    sheet_names: &BTreeSet<String>,
    ids: &mut BTreeSet<String>,
) -> Result<(String, String)> {
    let id = string(&value["id"])?;
    identifier(id)?;
    ensure!(ids.insert(id.to_owned()), "duplicate Excel operation ID");
    let sheet = string(&value["sheet"])?;
    ensure!(sheet_names.contains(sheet), "unknown operation sheet");
    ensure!(
        !crate::data::blank(string(&value["reason"])?),
        "operation reason required"
    );
    Ok((id.to_owned(), sheet.to_owned()))
}

pub(super) fn anchor_point(value: &Value, label: &str) -> Result<AnchorPoint> {
    let cell = string(&value["cell"])?;
    let (column, row) = coordinate(cell).with_context(|| format!("invalid {label} cell"))?;
    let column_offset = value["col_offset"].as_u64().unwrap_or(0);
    let row_offset = value["row_offset"].as_u64().unwrap_or(0);
    Ok(AnchorPoint {
        column,
        row,
        column_offset,
        row_offset,
    })
}

pub fn parse_image_operations(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<ImageOperation>> {
    let sheet_names: BTreeSet<String> = sheets
        .iter()
        .map(|sheet| string(&sheet.fields()["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    let mut ids = BTreeSet::new();
    let mut operations = vec![];
    // The row and column operations so far, counted as parse_operations
    // takes them.
    let mut preceding = 0;
    for value in values {
        if value["kind"] != "add_image" {
            preceding += usize::from(structural(value));
            continue;
        }
        let (id, sheet) = operation_header(value, &sheet_names, &mut ids)?;
        let asset = asset_path(value)?;
        let (from, to) = anchor_corners(value, "image")?;
        let name = value["name"].as_str().map(str::to_owned);
        if let Some(name) = &name {
            ensure!(!name.trim().is_empty(), "image name must be nonempty");
        }
        operations.push(ImageOperation {
            id,
            sheet,
            asset: asset.to_owned(),
            name,
            from,
            to,
            preceding,
        });
    }
    Ok(operations)
}

/// The corners of the anchor of an operation that adds an object over a cell
/// range, the second right of and below the first.
fn anchor_corners(value: &Value, what: &str) -> Result<(AnchorPoint, AnchorPoint)> {
    let anchor = value["anchor"]
        .as_object()
        .with_context(|| format!("{what} anchor required"))?;
    let from = anchor_point(
        anchor
            .get("from")
            .with_context(|| format!("{what} anchor from required"))?,
        "anchor from",
    )?;
    let to = anchor_point(
        anchor
            .get("to")
            .with_context(|| format!("{what} anchor to required"))?,
        "anchor to",
    )?;
    let width_positive = to.column > from.column
        || (to.column == from.column && to.column_offset > from.column_offset);
    let height_positive =
        to.row > from.row || (to.row == from.row && to.row_offset > from.row_offset);
    ensure!(
        width_positive && height_positive,
        "{what} anchor must have positive width and height"
    );
    Ok((from, to))
}

/// Whether `color` is six uppercase hexadecimal digits.
fn rgb(color: &str) -> bool {
    color.len() == 6
        && color
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
}

/// The `add_drawing` operations of `values`, in the order recorded.
pub fn parse_shape_additions(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<ShapeAddition>> {
    let sheet_names: BTreeSet<String> = sheets
        .iter()
        .map(|sheet| string(&sheet.fields()["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    let mut ids = BTreeSet::new();
    let mut operations = vec![];
    let mut preceding = 0;
    for value in values {
        if value["kind"] != "add_drawing" {
            preceding += usize::from(structural(value));
            continue;
        }
        let (id, sheet) = operation_header(value, &sheet_names, &mut ids)?;
        let geometry = string(&value["geometry"])?;
        ensure!(
            matches!(geometry, "rect" | "roundRect" | "ellipse" | "textBox"),
            "geometry must be rect, roundRect, ellipse or textBox"
        );
        let (from, to) = anchor_corners(value, "shape")?;
        let name = value["name"].as_str().map(str::to_owned);
        if let Some(name) = &name {
            ensure!(!name.trim().is_empty(), "shape name must be nonempty");
        }
        let text = value["text"].as_str().unwrap_or_default();
        ensure!(
            !text
                .chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t'),
            "shape text must not hold control characters but line breaks and tabs"
        );
        let color = |key: &str| -> Result<Option<String>> {
            match value[key].as_str() {
                None | Some("none") => Ok(None),
                Some(color) => {
                    ensure!(
                        rgb(color),
                        "{key} must be six uppercase hexadecimal digits (RRGGBB) or none"
                    );
                    Ok(Some(color.to_owned()))
                }
            }
        };
        let font = &value["font"];
        let size = font["size"].as_f64();
        ensure!(
            size.is_none_or(|size| (1.0..=409.0).contains(&size)),
            "font size must be 1 to 409 points"
        );
        let font_name = font["name"].as_str().map(str::to_owned);
        if let Some(name) = &font_name {
            ensure!(
                !name.trim().is_empty() && !name.chars().any(char::is_control),
                "font name must be one nonempty font name"
            );
        }
        let font_color = font["color"].as_str().map(str::to_owned);
        if let Some(color) = &font_color {
            ensure!(
                rgb(color),
                "font color must be six uppercase hexadecimal digits (RRGGBB)"
            );
        }
        let side = |key: &str, default: &str, allowed: [&str; 3]| -> Result<String> {
            let side = value[key].as_str().unwrap_or(default);
            ensure!(
                allowed.contains(&side),
                "{key} must be {}",
                allowed.join(", ")
            );
            Ok(side.to_owned())
        };
        operations.push(ShapeAddition {
            id,
            sheet,
            geometry: geometry.to_owned(),
            name,
            from,
            to,
            text: text.to_owned(),
            fill: color("fill")?,
            line: color("line")?,
            font: ShapeFont {
                name: font_name,
                size,
                color: font_color,
                bold: font["bold"] == true,
                italic: font["italic"] == true,
                underline: font["underline"] == true,
                strike: font["strike"] == true,
            },
            horizontal: side("horizontal", "left", ["left", "center", "right"])?,
            vertical: side("vertical", "top", ["top", "middle", "bottom"])?,
            preceding,
        });
    }
    Ok(operations)
}

/// The image asset an operation names: a path under the document's assets.
fn asset_path(value: &Value) -> Result<&str> {
    let asset = string(&value["asset"])?;
    ensure!(
        asset.starts_with("assets/")
            && !asset.contains('\\')
            && !asset
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == ".."),
        "image asset must be a project assets path"
    );
    Ok(asset)
}

/// The kinds of operation on a picture named by its ID, which no row or
/// column operation places.
const PICTURE_KINDS: [&str; 2] = ["replace_image", "delete_drawing"];

/// The `replace_image` and `delete_drawing` operations of `values`, in the
/// order recorded.
pub fn parse_picture_operations(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<PictureOperation>> {
    let sheet_names: BTreeSet<String> = sheets
        .iter()
        .map(|sheet| string(&sheet.fields()["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    let mut ids = BTreeSet::new();
    let mut operations = vec![];
    for value in values {
        let replaced = match value["kind"].as_str() {
            Some("replace_image") => true,
            Some("delete_drawing") => false,
            _ => continue,
        };
        let (id, sheet) = operation_header(value, &sheet_names, &mut ids)?;
        let drawing = string(&value["drawing"])?.to_owned();
        drawing
            .rsplit_once('#')
            .context("drawing ID without its part")?;
        let asset = if replaced {
            Some(asset_path(value)?.to_owned())
        } else {
            None
        };
        operations.push(PictureOperation {
            id,
            sheet,
            drawing,
            asset,
        });
    }
    Ok(operations)
}

/// Whether `value` is a row or column operation, one parse_operations takes.
pub(crate) fn structural(value: &Value) -> bool {
    !crate::document_source::is_presentation_operation(value)
        && !super::is_sheet_operation(value)
        && !matches!(
            value["kind"].as_str(),
            Some("add_image" | "add_drawing" | "format_cells" | "copy_cells" | "place_drawing")
        )
        && !value["kind"]
            .as_str()
            .is_some_and(|kind| PICTURE_KINDS.contains(&kind))
        && !value["kind"]
            .as_str()
            .is_some_and(|kind| super::cell_objects::KINDS.contains(&kind))
}

/// The `place_drawing` operations of `values`, in the order recorded.
pub fn parse_place_operations(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<PlaceOperation>> {
    let sheet_names: BTreeSet<String> = sheets
        .iter()
        .map(|sheet| string(&sheet.fields()["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    let mut ids = BTreeSet::new();
    let mut operations = vec![];
    let mut preceding = 0;
    for value in values {
        if value["kind"] != "place_drawing" {
            preceding += usize::from(structural(value));
            continue;
        }
        let (id, sheet) = operation_header(value, &sheet_names, &mut ids)?;
        let drawing = string(&value["drawing"])?.to_owned();
        drawing
            .rsplit_once('#')
            .context("drawing ID without its part")?;
        let cell = |name: &str| value[name].as_str().map(coordinate).transpose();
        let (from, to) = (cell("from")?, cell("to")?);
        let size = match (
            value["size"]["width"].as_f64(),
            value["size"]["height"].as_f64(),
        ) {
            (Some(width), Some(height)) => {
                ensure!(
                    width > 0.0 && height > 0.0 && width <= 20_000.0 && height <= 20_000.0,
                    "a drawing's width and height are points above 0"
                );
                Some((width, height))
            }
            (None, None) => None,
            _ => bail!("a drawing is sized by both its width and height"),
        };
        ensure!(
            if size.is_some() {
                to.is_none() && value["placement"].is_null()
            } else {
                from.is_some() == to.is_some()
            },
            "a drawing is placed by both corners, from and to, or sized by its width and height from its top left corner (from, or where it is), which sets how it moves"
        );
        let offset = |name: &str| -> Option<(u64, u64)> {
            Some((value[name]["col"].as_u64()?, value[name]["row"].as_u64()?))
        };
        let offsets = match (offset("from_offset"), offset("to_offset")) {
            (Some(a), Some(b)) => Some([a, b]),
            (None, None) => None,
            _ => {
                bail!("a drawing is placed in its cells by both corners, from_offset and to_offset")
            }
        };
        if let (Some(from), Some(to)) = (from, to) {
            let [a, b] = offsets.unwrap_or_default();
            ensure!(
                (to.0, b.0) > (from.0, a.0) && (to.1, b.1) > (from.1, a.1),
                "the to corner must lie right of and below the from corner"
            );
        }
        operations.push(PlaceOperation {
            id,
            sheet,
            drawing,
            from,
            to,
            offsets,
            placement: value["placement"].as_str().map(str::to_owned),
            size,
            preceding,
        });
    }
    Ok(operations)
}

/// The `format_cells` operations of `values`, in the order recorded.
pub fn parse_format_operations(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<FormatOperation>> {
    let sheet_names: BTreeSet<String> = sheets
        .iter()
        .map(|sheet| string(&sheet.fields()["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    let mut ids = BTreeSet::new();
    let mut operations = vec![];
    let mut preceding = 0;
    for value in values {
        if value["kind"] != "format_cells" && value["kind"] != "copy_cells" {
            preceding += usize::from(structural(value));
            continue;
        }
        let (id, sheet) = operation_header(value, &sheet_names, &mut ids)?;
        let range = string(&value["range"])?;
        Area::parse(range)?;
        let from = value["from"].as_str().map(str::to_owned);
        if let Some(from) = &from {
            coordinate(from).context("invalid format source cell")?;
        }
        let flag = |name: &str| value[name].as_bool();
        let text = |name: &str| value[name].as_str().map(str::to_owned);
        let row_height = match &value["row_height"] {
            Value::Null => None,
            Value::String(text) if text == "auto" => Some(None),
            height => Some(Some(height.as_f64().context("row height must be points")?)),
        };
        if let Some(code) = value["number_format"].as_str() {
            super::number_format::check(code).with_context(|| {
                format!(
                    "the number format of operation {id}; documents operations remove takes it back"
                )
            })?;
        }
        let borders = value["borders"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|line| -> Result<BorderLine> {
                Ok(BorderLine {
                    edges: string(&line["edges"])?.to_owned(),
                    style: string(&line["style"])?.to_owned(),
                    color: line["color"].as_str().map(str::to_owned),
                })
            })
            .collect::<Result<_>>()?;
        operations.push(FormatOperation {
            id,
            sheet,
            range: range.to_owned(),
            from,
            alignment: Alignment {
                wrap: flag("wrap"),
                shrink: flag("shrink"),
                horizontal: text("horizontal"),
                vertical: text("vertical"),
            },
            look: CellLook {
                bold: flag("bold"),
                italic: flag("italic"),
                strike: flag("strike"),
                underline: text("underline"),
                fill: text("fill"),
                number_format: text("number_format"),
                fill_of: None,
            },
            borders,
            copy_to: if value["kind"] == "copy_cells" {
                let to = string(&value["to"])?;
                coordinate(to).context("invalid copy destination cell")?;
                Some(to.to_owned())
            } else {
                None
            },
            row_height,
            column_width: value["column_width"].as_f64(),
            merge: flag("merge"),
            preceding,
        });
    }
    Ok(operations)
}

pub fn parse_operations(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
) -> Result<Vec<StructuralOperation>> {
    let sheet_names: BTreeSet<String> = sheets
        .iter()
        .map(|sheet| string(&sheet.fields()["name"]).map(str::to_owned))
        .collect::<Result<_>>()?;
    let mut ids = BTreeSet::new();
    let mut operations: Vec<StructuralOperation> = Vec::with_capacity(values.len());
    let mut unmerged = Unmerged::new(values);
    for value in values {
        // Slide operations name slides, not sheets, and sheet operations add
        // sheets; they are parsed on their own.
        if crate::document_source::is_presentation_operation(value)
            || super::is_sheet_operation(value)
        {
            continue;
        }
        let (id, sheet) = operation_header(value, &sheet_names, &mut ids)?;
        unmerged.follow(&operations)?;
        if let Some(mut operation) = cell_shift(value, &id, &sheet)? {
            operation.unmerged = unmerged.ranges(&sheet)?;
            operations.push(operation);
            continue;
        }
        let kind = match string(&value["kind"])? {
            "insert_rows" => OperationKind::InsertRows,
            "delete_rows" => OperationKind::DeleteRows,
            "insert_columns" => OperationKind::InsertColumns,
            "delete_columns" => OperationKind::DeleteColumns,
            "move_columns" => OperationKind::MoveColumns {
                to: u32::try_from(value["to"].as_u64().context("move to must be integer")?)?,
            },
            "format_cells" | "copy_cells" => {
                unmerged.record(value, &sheet)?;
                continue;
            }
            "add_image" | "add_drawing" | "place_drawing" => continue,
            kind if PICTURE_KINDS.contains(&kind) => continue,
            kind if super::cell_objects::KINDS.contains(&kind) => continue,
            other => bail!("unsupported Excel operation: {other}"),
        };
        let at = u32::try_from(
            value["at"]
                .as_u64()
                .context("operation at must be integer")?,
        )?;
        let count = u32::try_from(
            value["count"]
                .as_u64()
                .context("operation count must be integer")?,
        )?;
        let limit = if matches!(
            kind,
            OperationKind::InsertColumns
                | OperationKind::DeleteColumns
                | OperationKind::MoveColumns { .. }
        ) {
            16384
        } else {
            1048576
        };
        ensure!(
            (1..=limit).contains(&at)
                && (1..=limit).contains(&count)
                && at.checked_add(count - 1).is_some_and(|last| last <= limit),
            "Excel operation range outside bounds"
        );
        let style_from = value["style_from"]
            .as_u64()
            .map(u32::try_from)
            .transpose()?;
        if let OperationKind::MoveColumns { to } = kind {
            ensure!(
                to >= 1 && to.checked_add(count - 1).is_some_and(|last| last <= 16384) && to != at,
                "invalid move_columns destination"
            );
        }
        if let Some(style_from) = style_from {
            ensure!(
                kind == OperationKind::InsertRows,
                "style_from applies to insert_rows only; inserted columns take the format of the column to their left, as in Excel"
            );
            ensure!(
                (1..=limit).contains(&style_from),
                "style_from outside bounds"
            );
        }
        let style_rows = u32::try_from(value["style_rows"].as_u64().unwrap_or(1))?;
        let merges = value["merges"].as_bool().unwrap_or(false);
        let style_above = value["style_above"].as_bool().unwrap_or(false);
        ensure!(
            !style_above || kind == OperationKind::InsertRows && at > 1 && style_rows == 1,
            "style_above applies to insert_rows under another row, without style_rows"
        );
        if style_rows != 1 || merges {
            let style_from = style_from.context("style_rows and merges need style_from")?;
            ensure!(
                style_rows >= 1
                    && style_from
                        .checked_add(style_rows - 1)
                        .is_some_and(|last| last <= limit),
                "style rows outside bounds"
            );
            ensure!(
                count % style_rows == 0,
                "an insert_rows taking {style_rows} style rows inserts a multiple of {style_rows} rows"
            );
        }
        operations.push(StructuralOperation {
            id,
            sheet,
            kind,
            at,
            count,
            style_from,
            style_rows,
            style_above,
            merges,
            vba_unchanged: value["vba_unchanged"].as_bool().unwrap_or(false),
            band: None,
            unmerged: vec![],
        });
    }
    Ok(operations)
}

/// The ranges of each sheet whose merges format operations took apart, as the
/// row and column operations recorded since leave them. Followed only on the
/// sheets where cells are shifted within a band, which these are for.
struct Unmerged<'v> {
    sheets: BTreeMap<&'v str, Vec<Area>>,
    /// How many operations the ranges were followed through.
    through: usize,
}

impl<'v> Unmerged<'v> {
    fn new(values: &'v [Value]) -> Self {
        let shifting = values
            .iter()
            .filter(|value| {
                matches!(
                    value["kind"].as_str(),
                    Some("insert_cells" | "delete_cells")
                )
            })
            .filter_map(|value| value["sheet"].as_str());
        Self {
            sheets: shifting.map(|sheet| (sheet, vec![])).collect(),
            through: 0,
        }
    }

    /// Follows the ranges through the operations recorded since.
    fn follow(&mut self, operations: &[StructuralOperation]) -> Result<()> {
        for (index, operation) in operations.iter().enumerate().skip(self.through) {
            let Some(ranges) = self.sheets.get_mut(operation.sheet.as_str()) else {
                continue;
            };
            let mut moved = Vec::with_capacity(ranges.len());
            for &range in ranges.iter() {
                let before = &operations[..index];
                let (own, alike) =
                    super::formatting::through(range, operation, before, Some(false))?;
                moved.extend(own.into_iter().chain(alike));
            }
            *ranges = moved;
        }
        self.through = operations.len();
        Ok(())
    }

    /// Notes what the format or copy `value` does to the merges of `sheet`.
    fn record(&mut self, value: &Value, sheet: &str) -> Result<()> {
        let Some(ranges) = self.sheets.get_mut(sheet) else {
            return Ok(());
        };
        let area = Area::parse(string(&value["range"])?)?;
        match (value["merge"].as_bool(), value["to"].as_str()) {
            (Some(false), _) => ranges.push(area),
            // Cells merged since are held by that merge.
            (Some(true), _) => ranges.retain(|range| !super::coordinates::overlap(*range, area)),
            (None, Some(to)) => {
                let ((first, last), (top, bottom)) = super::painting::span_of(area)?;
                let (column, row) = coordinate(to)?;
                let pasted = Area {
                    columns: Some((column, column.saturating_add(last - first))),
                    rows: Some((row, row.saturating_add(bottom - top))),
                };
                ranges.retain(|range| !super::coordinates::overlap(*range, pasted));
            }
            _ => {}
        }
        Ok(())
    }

    fn ranges(&self, sheet: &str) -> Result<Vec<String>> {
        let ranges = self.sheets.get(sheet).into_iter().flatten();
        ranges.map(Area::render).collect()
    }
}

/// An `insert_cells` or `delete_cells` operation as the row or column
/// operation it is within its band: cells shifted down or up are a row
/// insertion or deletion in the range's columns, cells shifted right or left
/// a column one in its rows. None for another kind.
fn cell_shift(value: &Value, id: &str, sheet: &str) -> Result<Option<StructuralOperation>> {
    let insertion = match value["kind"].as_str() {
        Some("insert_cells") => true,
        Some("delete_cells") => false,
        _ => return Ok(None),
    };
    let area = Area::parse(string(&value["range"])?)?;
    let (columns, rows) = (
        area.columns.context("cell range without columns")?,
        area.rows.context("cell range without rows")?,
    );
    let shift = string(&value["shift"])?;
    let (kind, (at, last), band) = match (insertion, shift) {
        (true, "down") => (OperationKind::InsertRows, rows, columns),
        (false, "up") => (OperationKind::DeleteRows, rows, columns),
        (true, "right") => (OperationKind::InsertColumns, columns, rows),
        (false, "left") => (OperationKind::DeleteColumns, columns, rows),
        _ => bail!(
            "{} shifts cells {}",
            if insertion {
                "insert_cells"
            } else {
                "delete_cells"
            },
            if insertion {
                "down or right"
            } else {
                "up or left"
            }
        ),
    };
    Ok(Some(StructuralOperation {
        id: id.to_owned(),
        sheet: sheet.to_owned(),
        kind,
        at,
        count: last - at + 1,
        style_from: None,
        style_rows: 1,
        style_above: false,
        merges: false,
        vba_unchanged: value["vba_unchanged"].as_bool().unwrap_or(false),
        band: Some(band),
        unmerged: vec![],
    }))
}

/// The operations of `values` on `sheet` that format, copy, place or set
/// what cells carry on cells that, as the row and column operations recorded
/// after it leave them, reach the rows `rows` of the sheet all those leave:
/// the ID of each, with its cells so left.
pub fn recorded_on_rows(
    values: &[Value],
    sheets: &[impl crate::extraction::Fields],
    sheet: &str,
    rows: (u32, u32),
) -> Result<Vec<(String, String)>> {
    let structural = parse_operations(values, sheets)?;
    // The cells of each operation on the sheet, with the row and column
    // operations recorded before it.
    let mut recorded: Vec<(String, String, usize)> = vec![];
    let corners = |from: (u32, u32), to: (u32, u32)| -> Result<String> {
        Ok(format!(
            "{}{}:{}{}",
            column_name(from.0)?,
            from.1,
            column_name(to.0)?,
            to.1
        ))
    };
    for operation in parse_format_operations(values, sheets)? {
        if operation.sheet != sheet {
            continue;
        }
        if let Some(to) = &operation.copy_to {
            recorded.push((operation.id.clone(), to.clone(), operation.preceding));
        }
        recorded.push((operation.id, operation.range, operation.preceding));
    }
    for operation in parse_cell_object_operations(values, sheets)? {
        if operation.sheet != sheet {
            continue;
        }
        if let CellObjectKind::Copy { to, .. } = &operation.kind {
            recorded.push((operation.id.clone(), to.clone(), operation.preceding));
        }
        recorded.push((operation.id, operation.range, operation.preceding));
    }
    for operation in parse_place_operations(values, sheets)? {
        if let (Some(from), Some(to)) = (operation.from, operation.to)
            && operation.sheet == sheet
        {
            recorded.push((operation.id, corners(from, to)?, operation.preceding));
        }
    }
    for operation in parse_image_operations(values, sheets)? {
        if operation.sheet != sheet {
            continue;
        }
        let range = corners(
            (operation.from.column, operation.from.row),
            (operation.to.column, operation.to.row),
        )?;
        recorded.push((operation.id, range, operation.preceding));
    }
    for operation in parse_shape_additions(values, sheets)? {
        if operation.sheet != sheet {
            continue;
        }
        let range = corners(
            (operation.from.column, operation.from.row),
            (operation.to.column, operation.to.row),
        )?;
        recorded.push((operation.id, range, operation.preceding));
    }
    let mut found = vec![];
    for (id, range, preceding) in recorded {
        let later: Vec<&StructuralOperation> = structural[preceding.min(structural.len())..]
            .iter()
            .filter(|later| later.sheet == sheet)
            .collect();
        let Some(mapped) = map_sqref(&range, &later, false)? else {
            continue;
        };
        for part in mapped.split_whitespace() {
            if Area::parse(part)?
                .rows
                .is_none_or(|(first, last)| first <= rows.1 && rows.0 <= last)
            {
                found.push((id, mapped));
                break;
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheets() -> Vec<Value> {
        vec![json!({"name":"S"}), json!({"name":"T"})]
    }

    /// An operation `kind` on the sheet `S` with the members `fields` adds
    /// or replaces.
    fn op(id: &str, kind: &str, fields: Value) -> Value {
        let mut value = json!({"id":id,"kind":kind,"sheet":"S","reason":"test"});
        for (key, field) in fields.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    }

    fn refusal<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => panic!("accepted"),
            Err(error) => format!("{error:#}"),
        }
    }

    fn rows(fields: Value) -> Result<Vec<StructuralOperation>> {
        parse_operations(&[op("a", "insert_rows", fields)], &sheets())
    }

    #[test]
    fn every_operation_needs_a_valid_unique_id_a_known_sheet_and_a_reason() {
        let insert = op("a", "insert_rows", json!({"at":1,"count":1}));
        for (key, field, problem) in [
            ("id", json!("bad id"), "invalid ID: bad id"),
            ("id", json!("con"), "reserved ID: con"),
            ("id", json!(7), "expected string"),
            ("sheet", json!("U"), "unknown operation sheet"),
            ("reason", json!("  "), "operation reason required"),
            ("reason", Value::Null, "expected string"),
        ] {
            let mut value = insert.clone();
            value[key] = field;
            let error = refusal(parse_operations(&[value], &sheets()));
            assert!(error.contains(problem), "{key}: {error}");
        }
        let error = refusal(parse_operations(&[insert.clone(), insert], &sheets()));
        assert!(error.contains("duplicate Excel operation ID"), "{error}");
    }

    /// Sheet operations are parsed on their own and need no reason here;
    /// the other kinds the writeback takes are left to their parsers but
    /// share the IDs.
    #[test]
    fn row_and_column_parsing_passes_over_other_kinds_but_checks_their_ids() {
        let values = [
            json!({"kind":"add_sheet","name":"New"}),
            op("f", "format_cells", json!({"range":"A1"})),
            op("a", "insert_rows", json!({"at":1,"count":1})),
            op("p", "place_drawing", json!({"drawing":"x#1"})),
            op("n", "set_note", json!({})),
        ];
        let parsed = parse_operations(&values, &sheets()).unwrap();
        assert_eq!(
            parsed.iter().map(|o| o.id.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
        let error = refusal(parse_operations(
            &[op("x", "sort_rows", json!({}))],
            &sheets(),
        ));
        assert!(
            error.contains("unsupported Excel operation: sort_rows"),
            "{error}"
        );
        let error = refusal(parse_operations(
            &[
                op("a", "format_cells", json!({"range":"A1"})),
                op("a", "insert_rows", json!({"at":1,"count":1})),
            ],
            &sheets(),
        ));
        assert!(error.contains("duplicate Excel operation ID"), "{error}");
    }

    #[test]
    fn row_and_column_operations_stay_within_the_sheet() {
        let parse = |kind: &str, at: u64, count: u64| {
            parse_operations(&[op("a", kind, json!({"at":at,"count":count}))], &sheets())
        };
        let parsed = parse("delete_rows", 3, 2).unwrap();
        assert_eq!(
            parsed[0],
            StructuralOperation {
                id: "a".into(),
                sheet: "S".into(),
                kind: OperationKind::DeleteRows,
                at: 3,
                count: 2,
                style_from: None,
                style_rows: 1,
                style_above: false,
                merges: false,
                vba_unchanged: false,
                band: None,
                unmerged: vec![],
            }
        );
        for (kind, at, count) in [
            ("insert_rows", 1_048_576, 1),
            ("delete_rows", 1, 1_048_576),
            ("insert_columns", 16_384, 1),
            ("delete_columns", 1, 16_384),
        ] {
            parse(kind, at, count).unwrap();
        }
        for (kind, at, count) in [
            ("insert_rows", 1_048_576, 2),
            ("insert_rows", 0, 1),
            ("insert_rows", 1, 0),
            ("insert_columns", 16_384, 2),
            ("delete_columns", 16_385, 1),
            ("delete_rows", 1, 4_294_967_297),
        ] {
            assert!(
                refusal(parse(kind, at, count)).contains("out of range")
                    || refusal(parse(kind, at, count)).contains("outside bounds"),
                "{kind} {at} {count}"
            );
        }
        let error = refusal(rows(json!({"at":"1","count":1})));
        assert!(error.contains("operation at must be integer"), "{error}");
        let error = refusal(rows(json!({"at":1})));
        assert!(error.contains("operation count must be integer"), "{error}");
    }

    #[test]
    fn columns_move_to_another_place_inside_the_sheet() {
        let parse = |fields: Value| parse_operations(&[op("a", "move_columns", fields)], &sheets());
        let parsed = parse(json!({"at":1,"count":2,"to":5})).unwrap();
        assert_eq!(parsed[0].kind, OperationKind::MoveColumns { to: 5 });
        parse(json!({"at":1,"count":2,"to":16_383})).unwrap();
        for (at, count, to) in [(3, 1, 3), (1, 2, 16_384), (2, 1, 0)] {
            let error = refusal(parse(json!({"at":at,"count":count,"to":to})));
            assert!(
                error.contains("invalid move_columns destination"),
                "{at} {count} {to}: {error}"
            );
        }
        let error = refusal(parse(json!({"at":1,"count":1})));
        assert!(error.contains("move to must be integer"), "{error}");
    }

    #[test]
    fn style_rows_belong_to_a_row_insertion_that_names_them() {
        let parsed =
            rows(json!({"at":5,"count":4,"style_from":2,"style_rows":2,"merges":true})).unwrap();
        assert_eq!(
            (parsed[0].style_from, parsed[0].style_rows, parsed[0].merges),
            (Some(2), 2, true)
        );
        for (fields, problem) in [
            (
                json!({"at":5,"count":3,"style_from":2,"style_rows":2}),
                "inserts a multiple of 2 rows",
            ),
            (
                json!({"at":5,"count":2,"style_rows":2}),
                "style_rows and merges need style_from",
            ),
            (
                json!({"at":5,"count":2,"merges":true}),
                "style_rows and merges need style_from",
            ),
            (
                json!({"at":5,"count":2,"style_from":0}),
                "style_from outside bounds",
            ),
            (
                json!({"at":5,"count":2,"style_from":1_048_576,"style_rows":2}),
                "style rows outside bounds",
            ),
            (
                json!({"at":5,"count":2,"style_from":2,"style_rows":0}),
                "style rows outside bounds",
            ),
        ] {
            let error = refusal(rows(fields.clone()));
            assert!(error.contains(problem), "{fields}: {error}");
        }
        let error = refusal(parse_operations(
            &[op(
                "a",
                "insert_columns",
                json!({"at":2,"count":1,"style_from":1}),
            )],
            &sheets(),
        ));
        assert!(
            error.contains("style_from applies to insert_rows only"),
            "{error}"
        );
    }

    /// Cells shifted down or up are rows inserted or deleted in the columns
    /// of the range; shifted right or left, columns in its rows.
    #[test]
    fn cells_shifted_are_a_row_or_column_operation_within_their_band() {
        let shift = |kind: &str, range: &str, shift: &str| {
            parse_operations(
                &[op("c", kind, json!({"range":range,"shift":shift}))],
                &sheets(),
            )
        };
        let summary = |parsed: Vec<StructuralOperation>| {
            let operation = &parsed[0];
            (
                operation.kind.clone(),
                operation.at,
                operation.count,
                operation.band,
            )
        };
        assert_eq!(
            summary(shift("insert_cells", "B3:D4", "down").unwrap()),
            (OperationKind::InsertRows, 3, 2, Some((2, 4)))
        );
        assert_eq!(
            summary(shift("delete_cells", "B3:D4", "up").unwrap()),
            (OperationKind::DeleteRows, 3, 2, Some((2, 4)))
        );
        assert_eq!(
            summary(shift("insert_cells", "B3:D4", "right").unwrap()),
            (OperationKind::InsertColumns, 2, 3, Some((3, 4)))
        );
        assert_eq!(
            summary(shift("delete_cells", "B3:D4", "left").unwrap()),
            (OperationKind::DeleteColumns, 2, 3, Some((3, 4)))
        );
        for (kind, range, direction, problem) in [
            (
                "insert_cells",
                "B3:D4",
                "up",
                "insert_cells shifts cells down or right",
            ),
            (
                "delete_cells",
                "B3:D4",
                "right",
                "delete_cells shifts cells up or left",
            ),
            ("insert_cells", "B:D", "down", "cell range without rows"),
            ("delete_cells", "3:4", "up", "cell range without columns"),
        ] {
            let error = refusal(shift(kind, range, direction));
            assert!(error.contains(problem), "{kind} {range}: {error}");
        }
    }

    fn image(id: &str, fields: Value) -> Value {
        let mut value = op(
            id,
            "add_image",
            json!({"asset":"assets/logo.png","anchor":{"from":{"cell":"B2"},"to":{"cell":"D4"}}}),
        );
        for (key, field) in fields.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    }

    /// An image counts the row and column operations recorded before it,
    /// which are not sheet, format or other drawing operations.
    #[test]
    fn an_image_counts_the_row_and_column_operations_recorded_before_it() {
        let values = [
            op("a", "insert_rows", json!({"at":1,"count":1})),
            op("f", "format_cells", json!({"range":"A1"})),
            json!({"kind":"rename_sheet","sheet":"S","name":"U"}),
            image(
                "i",
                json!({"anchor":{"from":{"cell":"B2","col_offset":5},"to":{"cell":"D4","row_offset":7}}}),
            ),
            op("c", "delete_cells", json!({"range":"A1:A2","shift":"up"})),
            op("p", "place_drawing", json!({"drawing":"x#1"})),
            image("j", json!({"name":"Logo","sheet":"T"})),
        ];
        let images = parse_image_operations(&values, &sheets()).unwrap();
        let summary: Vec<_> = images
            .iter()
            .map(|image| {
                (
                    image.id.as_str(),
                    image.sheet.as_str(),
                    image.name.as_deref(),
                    image.preceding,
                )
            })
            .collect();
        assert_eq!(summary, [("i", "S", None, 1), ("j", "T", Some("Logo"), 2)]);
        let first = &images[0];
        assert_eq!(
            (
                first.from.column,
                first.from.row,
                first.from.column_offset,
                first.from.row_offset
            ),
            (2, 2, 5, 0)
        );
        assert_eq!(
            (
                first.to.column,
                first.to.row,
                first.to.column_offset,
                first.to.row_offset
            ),
            (4, 4, 0, 7)
        );
    }

    /// Within one cell the offsets give an image its width and height.
    #[test]
    fn an_image_anchor_has_positive_width_and_height() {
        let parse = |anchor: Value| {
            parse_image_operations(&[image("i", json!({"anchor":anchor}))], &sheets())
        };
        parse(json!({"from":{"cell":"B2"},"to":{"cell":"B2","col_offset":1,"row_offset":1}}))
            .unwrap();
        for anchor in [
            json!({"from":{"cell":"B2"},"to":{"cell":"B2"}}),
            json!({"from":{"cell":"B2"},"to":{"cell":"A3"}}),
            json!({"from":{"cell":"B3"},"to":{"cell":"D2"}}),
            json!({"from":{"cell":"B2","col_offset":9},"to":{"cell":"B3","col_offset":9}}),
        ] {
            let error = refusal(parse(anchor.clone()));
            assert!(
                error.contains("image anchor must have positive width and height"),
                "{anchor}: {error}"
            );
        }
        for (anchor, problem) in [
            (Value::Null, "image anchor required"),
            (json!({"to":{"cell":"B2"}}), "image anchor from required"),
            (json!({"from":{"cell":"B2"}}), "image anchor to required"),
            (
                json!({"from":{"cell":"B0"},"to":{"cell":"C3"}}),
                "invalid anchor from cell",
            ),
            (
                json!({"from":{"cell":"B2"},"to":{"cell":"3"}}),
                "invalid anchor to cell",
            ),
        ] {
            let error = refusal(parse(anchor.clone()));
            assert!(error.contains(problem), "{anchor}: {error}");
        }
    }

    #[test]
    fn an_image_is_a_plain_path_under_the_assets_with_a_nonempty_name() {
        for asset in ["assets/logo.png", "assets/sub/logo.png"] {
            parse_image_operations(&[image("i", json!({"asset":asset}))], &sheets()).unwrap();
        }
        for asset in [
            "media/logo.png",
            "/assets/logo.png",
            "assets/../logo.png",
            "assets/./logo.png",
            "assets//logo.png",
            "assets\\logo.png",
            "assets/",
        ] {
            let error = refusal(parse_image_operations(
                &[image("i", json!({"asset":asset}))],
                &sheets(),
            ));
            assert!(
                error.contains("image asset must be a project assets path"),
                "{asset}: {error}"
            );
        }
        let error = refusal(parse_image_operations(
            &[image("i", json!({"name":" "}))],
            &sheets(),
        ));
        assert!(error.contains("image name must be nonempty"), "{error}");
        let error = refusal(parse_image_operations(
            &[image("i", json!({})), image("i", json!({}))],
            &sheets(),
        ));
        assert!(error.contains("duplicate Excel operation ID"), "{error}");
    }

    fn shape(fields: Value) -> Result<Vec<ShapeAddition>> {
        let mut value = op(
            "s",
            "add_drawing",
            json!({"geometry":"rect","anchor":{"from":{"cell":"A1"},"to":{"cell":"C3"}}}),
        );
        for (key, field) in fields.as_object().unwrap() {
            value[key] = field.clone();
        }
        parse_shape_additions(&[value], &sheets())
    }

    #[test]
    fn a_shape_takes_defaults_for_what_it_leaves_out() {
        let plain = &shape(json!({})).unwrap()[0];
        assert_eq!(plain.text, "");
        assert_eq!((plain.fill.as_deref(), plain.line.as_deref()), (None, None));
        assert_eq!(plain.font, ShapeFont::default());
        assert_eq!(
            (plain.horizontal.as_str(), plain.vertical.as_str()),
            ("left", "top")
        );
        let given = &shape(json!({
            "geometry":"textBox","name":"Note","text":"a\tb\nc","fill":"none","line":"00FF00",
            "font":{"name":"Meiryo","size":409,"color":"0000FF","bold":true,"underline":true},
            "horizontal":"center","vertical":"bottom"
        }))
        .unwrap()[0];
        assert_eq!(given.geometry, "textBox");
        assert_eq!(given.name.as_deref(), Some("Note"));
        assert_eq!(given.text, "a\tb\nc");
        assert_eq!(
            (given.fill.as_deref(), given.line.as_deref()),
            (None, Some("00FF00"))
        );
        assert_eq!(
            given.font,
            ShapeFont {
                name: Some("Meiryo".into()),
                size: Some(409.0),
                color: Some("0000FF".into()),
                bold: true,
                italic: false,
                underline: true,
                strike: false,
            }
        );
        assert_eq!(
            (given.horizontal.as_str(), given.vertical.as_str()),
            ("center", "bottom")
        );
        shape(json!({"font":{"size":1}})).unwrap();
    }

    #[test]
    fn a_shape_refuses_what_it_cannot_draw() {
        for (fields, problem) in [
            (
                json!({"geometry":"triangle"}),
                "geometry must be rect, roundRect, ellipse or textBox",
            ),
            (
                json!({"fill":"ff0000"}),
                "fill must be six uppercase hexadecimal digits (RRGGBB) or none",
            ),
            (json!({"fill":"GG0000"}), "fill must be six uppercase"),
            (json!({"line":"FF00"}), "line must be six uppercase"),
            (
                json!({"font":{"size":0.5}}),
                "font size must be 1 to 409 points",
            ),
            (
                json!({"font":{"size":409.5}}),
                "font size must be 1 to 409 points",
            ),
            (
                json!({"font":{"color":"red"}}),
                "font color must be six uppercase",
            ),
            (
                json!({"font":{"name":" "}}),
                "font name must be one nonempty font name",
            ),
            (
                json!({"font":{"name":"A\u{7}"}}),
                "font name must be one nonempty font name",
            ),
            (json!({"text":"a\rb"}), "must not hold control characters"),
            (
                json!({"horizontal":"justify"}),
                "horizontal must be left, center, right",
            ),
            (
                json!({"vertical":"center"}),
                "vertical must be top, middle, bottom",
            ),
            (json!({"name":""}), "shape name must be nonempty"),
            (
                json!({"anchor":{"from":{"cell":"C3"},"to":{"cell":"A1"}}}),
                "shape anchor must have positive width and height",
            ),
        ] {
            let error = refusal(shape(fields.clone()));
            assert!(error.contains(problem), "{fields}: {error}");
        }
    }

    #[test]
    fn a_picture_operation_names_its_drawing_with_its_part() {
        let values = [
            op(
                "r",
                "replace_image",
                json!({"drawing":"xl/drawings/drawing1.xml#2","asset":"assets/new.png"}),
            ),
            op("x", "insert_rows", json!({"at":1,"count":1})),
            op(
                "d",
                "delete_drawing",
                json!({"drawing":"xl/drawings/drawing1.xml#3","asset":"assets/unused.png"}),
            ),
        ];
        assert_eq!(
            parse_picture_operations(&values, &sheets()).unwrap(),
            [
                PictureOperation {
                    id: "r".into(),
                    sheet: "S".into(),
                    drawing: "xl/drawings/drawing1.xml#2".into(),
                    asset: Some("assets/new.png".into()),
                },
                PictureOperation {
                    id: "d".into(),
                    sheet: "S".into(),
                    drawing: "xl/drawings/drawing1.xml#3".into(),
                    asset: None,
                },
            ]
        );
        for (value, problem) in [
            (
                op("d", "delete_drawing", json!({"drawing":"2"})),
                "drawing ID without its part",
            ),
            (
                op("r", "replace_image", json!({"drawing":"d#2"})),
                "expected string",
            ),
            (
                op(
                    "r",
                    "replace_image",
                    json!({"drawing":"d#2","asset":"assets/../x.png"}),
                ),
                "image asset must be a project assets path",
            ),
        ] {
            let error = refusal(parse_picture_operations(&[value], &sheets()));
            assert!(error.contains(problem), "{error}");
        }
    }

    fn place(fields: Value) -> Result<Vec<PlaceOperation>> {
        let mut value = op(
            "p",
            "place_drawing",
            json!({"drawing":"xl/drawings/drawing1.xml#2"}),
        );
        for (key, field) in fields.as_object().unwrap() {
            value[key] = field.clone();
        }
        parse_place_operations(
            &[op("a", "insert_rows", json!({"at":1,"count":1})), value],
            &sheets(),
        )
    }

    #[test]
    fn a_drawing_is_placed_by_both_corners_or_sized_from_its_top_left() {
        let corners = place(json!({
            "from":"B2","to":"D4","from_offset":{"col":5,"row":6},"to_offset":{"col":7,"row":8},
            "placement":"oneCell"
        }))
        .unwrap();
        assert_eq!(
            corners,
            [PlaceOperation {
                id: "p".into(),
                sheet: "S".into(),
                drawing: "xl/drawings/drawing1.xml#2".into(),
                from: Some((2, 2)),
                to: Some((4, 4)),
                offsets: Some([(5, 6), (7, 8)]),
                placement: Some("oneCell".into()),
                size: None,
                preceding: 1,
            }]
        );
        let sized = place(json!({"size":{"width":10,"height":20_000}})).unwrap();
        assert_eq!(
            (sized[0].from, sized[0].size),
            (None, Some((10.0, 20_000.0)))
        );
        let sized = place(json!({"from":"C3","size":{"width":10,"height":20}})).unwrap();
        assert_eq!(sized[0].from, Some((3, 3)));
        let placement = place(json!({"placement":"absolute"})).unwrap();
        assert_eq!(
            (placement[0].from, placement[0].to, placement[0].size),
            (None, None, None)
        );
        // Within one column, the offsets decide.
        place(json!({
            "from":"B2","to":"B4","from_offset":{"col":0,"row":0},"to_offset":{"col":10,"row":0}
        }))
        .unwrap();
    }

    #[test]
    fn a_placement_refuses_corners_and_sizes_that_do_not_fit_together() {
        for (fields, problem) in [
            (json!({"from":"B2"}), "placed by both corners, from and to"),
            (
                json!({"from":"B2","to":"D4","size":{"width":10,"height":5}}),
                "placed by both corners, from and to",
            ),
            (
                json!({"placement":"oneCell","size":{"width":10,"height":5}}),
                "placed by both corners, from and to",
            ),
            (
                json!({"size":{"width":10}}),
                "sized by both its width and height",
            ),
            (
                json!({"size":{"width":0,"height":5}}),
                "width and height are points above 0",
            ),
            (
                json!({"size":{"width":20_000.5,"height":5}}),
                "width and height are points above 0",
            ),
            (
                json!({"from":"B2","to":"D4","from_offset":{"col":1,"row":1}}),
                "by both corners, from_offset and to_offset",
            ),
            (
                json!({"from":"D2","to":"B4"}),
                "to corner must lie right of and below the from corner",
            ),
            (
                json!({"from":"B2","to":"B4"}),
                "to corner must lie right of and below the from corner",
            ),
            (
                json!({"from":"B2","to":"D2"}),
                "to corner must lie right of and below the from corner",
            ),
            (json!({"drawing":"drawing1"}), "drawing ID without its part"),
            (json!({"from":"B0","to":"C3"}), "invalid Excel coordinate"),
        ] {
            let error = refusal(place(fields.clone()));
            assert!(error.contains(problem), "{fields}: {error}");
        }
    }

    #[test]
    fn a_format_operation_reads_its_heights_borders_and_copy_destination() {
        let values = [
            op(
                "f",
                "format_cells",
                json!({
                    "range":"A1:B2","row_height":"auto","bold":true,"fill":"FF0000","wrap":false,
                    "borders":[{"edges":"outline","style":"thin","color":"000000"},{"edges":"inside","style":"none"}],
                    "column_width":12.5,"merge":true
                }),
            ),
            op("a", "insert_rows", json!({"at":1,"count":1})),
            op(
                "c",
                "copy_cells",
                json!({"range":"A1:B2","to":"D5","row_height":15,"from":"C3"}),
            ),
        ];
        let parsed = parse_format_operations(&values, &sheets()).unwrap();
        let format = &parsed[0];
        assert_eq!(format.row_height, Some(None));
        assert_eq!(
            (format.look.bold, format.look.fill.as_deref()),
            (Some(true), Some("FF0000"))
        );
        assert_eq!(
            (format.alignment.wrap, format.alignment.shrink),
            (Some(false), None)
        );
        assert_eq!(
            format.borders,
            [
                BorderLine {
                    edges: "outline".into(),
                    style: "thin".into(),
                    color: Some("000000".into()),
                },
                BorderLine {
                    edges: "inside".into(),
                    style: "none".into(),
                    color: None,
                },
            ]
        );
        assert_eq!(
            (format.column_width, format.merge, format.copy_to.as_deref()),
            (Some(12.5), Some(true), None)
        );
        assert_eq!(format.preceding, 0);
        let copy = &parsed[1];
        assert_eq!(copy.row_height, Some(Some(15.0)));
        assert_eq!(
            (copy.copy_to.as_deref(), copy.from.as_deref()),
            (Some("D5"), Some("C3"))
        );
        assert_eq!(copy.preceding, 1);
    }

    #[test]
    fn a_format_operation_refuses_cells_it_cannot_read() {
        for (kind, fields, problem) in [
            (
                "format_cells",
                json!({"range":"A1","from":"11"}),
                "invalid format source cell",
            ),
            (
                "format_cells",
                json!({"range":"A1","row_height":"tall"}),
                "row height must be points",
            ),
            (
                "copy_cells",
                json!({"range":"A1","to":"Z"}),
                "invalid copy destination cell",
            ),
            ("copy_cells", json!({"range":"A1"}), "expected string"),
            (
                "format_cells",
                json!({"range":"A1","borders":[{"edges":"all"}]}),
                "expected string",
            ),
            ("format_cells", json!({}), "expected string"),
        ] {
            let error = refusal(parse_format_operations(
                &[op("f", kind, fields.clone())],
                &sheets(),
            ));
            assert!(error.contains(problem), "{fields}: {error}");
        }
        assert!(
            parse_format_operations(
                &[op("f", "format_cells", json!({"range":"not a range"}))],
                &sheets()
            )
            .is_err()
        );
    }

    /// What an operation recorded before rows inserted touched is found
    /// where those rows leave it; the sheet's other operations, and those
    /// of another sheet, elsewhere.
    #[test]
    fn operations_are_found_on_the_rows_later_operations_leave_them_on() {
        let values = [
            op("f", "format_cells", json!({"range":"A5:B5"})),
            op("a", "insert_rows", json!({"at":1,"count":2})),
            op("c", "copy_cells", json!({"range":"A1","to":"C7"})),
            op(
                "p",
                "place_drawing",
                json!({"drawing":"d#1","from":"B7","to":"C8"}),
            ),
            image(
                "i",
                json!({"anchor":{"from":{"cell":"A1"},"to":{"cell":"B2"}}}),
            ),
            op("t", "format_cells", json!({"range":"A7","sheet":"T"})),
        ];
        // A copy is read both as cells' formats and as what cells carry: the
        // pairs found are compared as a set.
        let found = |rows: (u32, u32)| -> BTreeSet<(String, String)> {
            recorded_on_rows(&values, &sheets(), "S", rows)
                .unwrap()
                .into_iter()
                .collect()
        };
        let pairs = |list: &[(&str, &str)]| -> BTreeSet<(String, String)> {
            list.iter()
                .map(|(id, range)| ((*id).to_owned(), (*range).to_owned()))
                .collect()
        };
        assert_eq!(
            found((7, 7)),
            pairs(&[("f", "A7:B7"), ("c", "C7"), ("p", "B7:C8")])
        );
        assert_eq!(found((1, 2)), pairs(&[("c", "A1"), ("i", "A1:B2")]));
        // A row deleted after takes what was recorded on it.
        let deleted = [
            op("f", "format_cells", json!({"range":"A3"})),
            op("d", "delete_rows", json!({"at":3,"count":1})),
        ];
        assert!(
            recorded_on_rows(&deleted, &sheets(), "S", (1, 1_048_575))
                .unwrap()
                .is_empty()
        );
    }
}
