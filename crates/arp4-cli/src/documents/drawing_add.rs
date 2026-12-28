//! A shape or text box added to an Excel worksheet over a cell range,
//! recorded as an `add_drawing` operation after a trial write of every
//! pending change. Its text is written in the font given; once the export
//! is applied it is a shape of the original like any other.
use super::format_edit::SheetOperation;
use super::*;

pub struct DrawingAddRequest {
    pub sheet: String,
    /// `rect`, `roundRect`, `ellipse` or `textBox`.
    pub geometry: String,
    /// The cells of its top left and bottom right corners, as the
    /// operations recorded before leave them.
    pub from: String,
    pub to: String,
    pub name: Option<String>,
    pub text: Option<String>,
    /// `RRGGBB` or `none`.
    pub fill: Option<String>,
    pub line: Option<String>,
    pub font_name: Option<String>,
    pub font_size: Option<f64>,
    pub font_color: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub horizontal: Option<String>,
    pub vertical: Option<String>,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
}

/// The first and last column and row (0-based) the extraction anchor
/// `anchor` reaches, none for one of no place. An anchor of one cell and an
/// extent, or of a point of the sheet, reaches as far as columns and rows of
/// the usual size take it, which is an estimate.
pub(super) fn reach(anchor: &Value) -> Option<[u64; 4]> {
    let from = &anchor["from"];
    if anchor.get("to").is_none() {
        let length = |of: &Value| -> f64 {
            match of {
                Value::Number(number) => number.as_f64().unwrap_or(0.0),
                Value::String(text) => text.parse().unwrap_or(0.0),
                _ => 0.0,
            }
        };
        // A column of 8.43 characters is 48 points wide and a row 15 high.
        let cells = |emu: f64, points: f64| emu / 12_700.0 / points;
        let (extent, at) = (&anchor["ext"], &anchor["pos"]);
        let (width, height) = (
            cells(length(&extent["cx"]), 48.0),
            cells(length(&extent["cy"]), 15.0),
        );
        if at.is_object() {
            let (left, top) = (cells(length(&at["x"]), 48.0), cells(length(&at["y"]), 15.0));
            let last =
                |first: f64, size: f64| ((first + size).ceil() as u64).max(first as u64 + 1) - 1;
            return Some([
                left as u64,
                top as u64,
                last(left, width),
                last(top, height),
            ]);
        }
        let (left, top) = (from["col"].as_u64()?, from["row"].as_u64()?);
        let last = |first: u64, size: f64| first + (size.ceil() as u64).max(1) - 1;
        return Some([left, top, last(left, width), last(top, height)]);
    }
    let to = anchor.get("to").unwrap_or(from);
    let last = |marker: &Value, name: &str, first: u64| {
        let index = marker[name].as_u64().unwrap_or(first);
        // A corner at a cell's edge does not reach into the cell.
        if marker[format!("{name}Off")].as_i64().unwrap_or(0) == 0 && index > first {
            index - 1
        } else {
            index
        }
    };
    let (left, top) = (from["col"].as_u64()?, from["row"].as_u64()?);
    Some([left, top, last(to, "col", left), last(to, "row", top)])
}

impl Store {
    /// Records a shape or text box added to a sheet of an adopted workbook,
    /// or of the proposal of `id`. The report names in `overlaps` the
    /// drawings of the original its cells reach, which it is drawn above;
    /// none when it lies over none.
    pub fn add_drawing(&self, id: &str, proposal: bool, edit: &DrawingAddRequest) -> Result<Value> {
        let header = SheetOperation {
            sheet: &edit.sheet,
            kind: "add_drawing",
            prefix: "add-drawing",
            id: edit.id.as_deref(),
            reason: &edit.reason,
            base: edit.base.as_deref(),
            dry_run: edit.dry_run,
        };
        let mut overlaps = vec![];
        let settings = |inspected: &Inspection, operation: &mut Value| -> Result<()> {
            operation["geometry"] = json!(edit.geometry);
            operation["anchor"] = json!({"from":{"cell":edit.from},"to":{"cell":edit.to}});
            // A line break of Windows is one line break.
            let text = edit.text.as_ref().map(|text| text.replace("\r\n", "\n"));
            for (key, value) in [
                ("name", &edit.name),
                ("text", &text),
                ("fill", &edit.fill),
                ("line", &edit.line),
                ("horizontal", &edit.horizontal),
                ("vertical", &edit.vertical),
            ] {
                if let Some(value) = value {
                    operation[key] = json!(value);
                }
            }
            // A shape is drawn by its outline unless one is given or left
            // out; a text box shows its text alone.
            if edit.line.is_none() && edit.geometry != "textBox" {
                operation["line"] = json!("000000");
            }
            let mut font = serde_json::Map::new();
            if let Some(name) = &edit.font_name {
                font.insert("name".into(), json!(name));
            }
            if let Some(size) = edit.font_size {
                font.insert("size".into(), json!(size));
            }
            if let Some(color) = &edit.font_color {
                font.insert("color".into(), json!(color));
            }
            for (key, set) in [
                ("bold", edit.bold),
                ("italic", edit.italic),
                ("underline", edit.underline),
                ("strike", edit.strike),
            ] {
                if set {
                    font.insert(key.into(), json!(true));
                }
            }
            if !font.is_empty() {
                operation["font"] = Value::Object(font);
            }
            // The drawings of the original under the new one, where the row
            // and column operations recorded leave them.
            let (Ok(from), Ok(to)) = (excel::coordinate(&edit.from), excel::coordinate(&edit.to))
            else {
                return Ok(());
            };
            let new = [
                u64::from(from.0) - 1,
                u64::from(from.1) - 1,
                u64::from(to.0.max(from.0 + 1)) - 2,
                u64::from(to.1.max(from.1 + 1)) - 2,
            ];
            let values = array(&inspected.mappings["operations"]).map_or(&[][..], Vec::as_slice);
            let sheets = &inspected.extraction.sheets;
            let Some(source) = sheets
                .iter()
                .find(|sheet| sheet["name"] == edit.sheet.as_str())
            else {
                return Ok(());
            };
            let operations: Vec<_> = excel::parse_operations(values, sheets)?
                .into_iter()
                .filter(|operation| operation.sheet == edit.sheet)
                .collect();
            let deleted = super::visual_elements::deleted_drawings(
                source,
                &operations,
                &excel::parse_place_operations(values, sheets)?,
                &excel::parse_picture_operations(values, sheets)?,
            )?;
            for drawing in source["drawings"].as_array().into_iter().flatten() {
                let Some(id) = drawing["id"].as_str() else {
                    continue;
                };
                if deleted.contains(id) || !drawing["group"].is_null() {
                    continue;
                }
                let anchor = excel::project_anchor(&drawing["anchor"], &operations)?;
                if let Some(old) = reach(&anchor)
                    && old[0] <= new[2]
                    && new[0] <= old[2]
                    && old[1] <= new[3]
                    && new[1] <= old[3]
                {
                    overlaps.push(id.to_owned());
                }
            }
            Ok(())
        };
        let mut report = self.record_sheet_operation(
            id,
            proposal,
            &header,
            settings,
            |values, inspected| {
                excel::parse_shape_additions(values, &inspected.extraction.sheets).map(|_| ())
            },
            format_edit::unchanged_content,
        )?;
        report["overlaps"] = json!(overlaps);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_anchor_reaches_the_cells_it_lies_over() {
        let emu = |points: u32| (points * 12_700).to_string();
        let ext = json!({"cx":emu(100),"cy":emu(30)});
        let corner = |col: u32, row: u32| json!({"col":col,"row":row});
        for (anchor, cells) in [
            (json!({"from":corner(1, 2),"to":corner(3, 5)}), [1, 2, 2, 4]),
            (json!({"from":corner(1, 2),"ext":ext}), [1, 2, 3, 3]),
            // At a point of the sheet: 48 points a column and 15 a row.
            (
                json!({"pos":{"x":emu(50),"y":emu(15)},"ext":ext}),
                [1, 1, 3, 2],
            ),
        ] {
            assert_eq!(reach(&anchor), Some(cells), "{anchor}");
        }
        assert_eq!(reach(&json!({})), None);
    }
}
