//! Workbooks a layout-only reader is likely to misjudge, one case per sheet.
//! Clear readings and unresolved limits are checked separately from cases
//! where the same visible layout supports more than one table boundary.
use std::{
    collections::BTreeMap,
    io::{Cursor, Write},
};
use zip::{ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const DIAGRAM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";

const PALE: &str = "FFDDEBF7";
const GRAY: &str = "FFD9D9D9";
const YELLOW: &str = "FFFFFF00";
const RED: &str = "FFFF7C80";

/// How a cell looks. Two cells with the same look share one cell format.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Look {
    bold: bool,
    border: bool,
    fill: Option<&'static str>,
    strike: bool,
    color: Option<&'static str>,
    format: Option<&'static str>,
    /// Sides drawn (left, right, top, bottom) instead of `border`; all false
    /// is a border format that draws nothing, as some writers save.
    sides: Option<[bool; 4]>,
    /// Indent level of the alignment.
    indent: u8,
    /// The attributes of the alignment, such as `horizontal="center"`.
    alignment: Option<&'static str>,
}

impl Look {
    /// The look with the number format `format`, such as `yyyy/mm/dd`.
    pub const fn formatted(self, format: &'static str) -> Look {
        Look {
            format: Some(format),
            ..self
        }
    }

    /// The look with the alignment of the attributes `alignment`, such as
    /// `horizontal="center"`.
    pub const fn aligned(self, alignment: &'static str) -> Look {
        Look {
            alignment: Some(alignment),
            ..self
        }
    }
}

/// A bordered cell of a table body.
pub const BODY: Look = Look {
    bold: false,
    border: true,
    fill: None,
    strike: false,
    color: None,
    format: None,
    sides: None,
    indent: 0,
    alignment: None,
};
/// A header cell: bold on a pale fill.
pub const HEAD: Look = Look {
    bold: true,
    fill: Some(PALE),
    ..BODY
};
/// Text outside a table: no border.
const BARE: Look = Look {
    border: false,
    ..BODY
};
const BOLD: Look = Look { bold: true, ..BODY };
pub const FILLED: Look = Look {
    fill: Some(PALE),
    ..BODY
};
/// A mark beside a table, such as the version a row was changed in: red
/// text without a border.
pub const MARK: Look = Look {
    border: false,
    color: Some("FFFF0000"),
    ..BODY
};

#[derive(Clone)]
enum Body {
    Text(String),
    /// Text whose only run is bold while the cell format is not.
    BoldRun(String),
    /// Text with a phonetic guide.
    Phonetic(String, String),
    Number(String),
    Error(String),
    /// A formula saved without its result, as written by tools other than Excel.
    Formula(String),
    Blank,
}

#[derive(Clone, Default)]
pub struct Sheet {
    cells: BTreeMap<(u32, u32), (Body, Look)>,
    merges: Vec<String>,
    hidden_rows: Vec<u32>,
    hidden_columns: Vec<u32>,
    /// Range of an Excel table (ListObject) with one header row.
    table: Option<&'static str>,
    /// Print metadata does not define logical table boundaries.
    print_area: Option<&'static str>,
    fit_one_page: bool,
    row_breaks: Vec<u32>,
    /// A note on a cell: (address, text).
    note: Option<(&'static str, &'static str)>,
    /// Anchors of the sheet's drawing.
    drawing: String,
    /// SmartArt node texts; the drawing refers to them as `dm`.
    diagram: Vec<&'static str>,
    /// Form control check boxes: (shape ID, checked, linked cell).
    check_boxes: Vec<(u32, bool, Option<&'static str>)>,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn column_name(mut n: u32) -> String {
    let mut name = String::new();
    while n > 0 {
        n -= 1;
        name.insert(0, (b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    name
}

/// (column, row) of an address such as `B3`, both one-based.
pub fn coordinate(address: &str) -> (u32, u32) {
    let split = address.find(|c: char| c.is_ascii_digit()).unwrap();
    let column = address[..split]
        .bytes()
        .fold(0, |n, b| n * 26 + u32::from(b - b'A' + 1));
    (column, address[split..].parse().unwrap())
}

/// (left, top, right, bottom) of a range such as `A3:D7` or a single address.
pub fn bounds(range: &str) -> (u32, u32, u32, u32) {
    let (a, b) = range.split_once(':').unwrap_or((range, range));
    let ((left, top), (right, bottom)) = (coordinate(a), coordinate(b));
    (left, top, right, bottom)
}

impl Sheet {
    /// Writes `value`; text that parses as a number becomes a number cell.
    /// Draws the anchors `drawing` on the sheet.
    pub fn set_drawing(&mut self, drawing: String) {
        self.drawing = drawing;
    }

    /// Makes the shape `shape` of the drawing a check box, saved `checked`
    /// and linked to the cell `linked` when given.
    pub fn check_box(&mut self, shape: u32, checked: bool, linked: Option<&'static str>) {
        self.check_boxes.push((shape, checked, linked));
    }

    pub fn hide_column(&mut self, column: u32) {
        self.hidden_columns.push(column);
    }

    pub fn put(&mut self, address: &str, value: &str, look: Look) {
        let body = if value.is_empty() {
            Body::Blank
        } else if value.parse::<f64>().is_ok() {
            Body::Number(value.into())
        } else {
            Body::Text(value.into())
        };
        self.set(address, body, look);
    }

    fn set(&mut self, address: &str, body: Body, look: Look) {
        let (column, row) = coordinate(address);
        self.cells.insert((row, column), (body, look));
    }

    /// Merges `range`, with `value` in its first cell and the look on every cell.
    pub fn merge(&mut self, range: &str, value: &str, look: Look) {
        let (left, top, right, bottom) = bounds(range);
        for row in top..=bottom {
            for column in left..=right {
                self.cells.insert((row, column), (Body::Blank, look));
            }
        }
        self.put(range.split(':').next().unwrap(), value, look);
        self.merges.push(range.into());
    }

    /// Rows of cells from `origin` rightwards and downwards. An empty string
    /// leaves the cell out of the file, as Excel does for a cell never touched.
    fn rows(&mut self, origin: &str, rows: &[&[&str]], look: Look) {
        let (left, top) = coordinate(origin);
        for (r, row) in rows.iter().enumerate() {
            for (c, value) in row.iter().enumerate() {
                if !value.is_empty() {
                    let address = format!("{}{}", column_name(left + c as u32), top + r as u32);
                    self.put(&address, value, look);
                }
            }
        }
    }

    /// A header row in the header look and the rows below it in the body look.
    fn grid(&mut self, origin: &str, header: &[&str], rows: &[&[&str]]) {
        let (left, top) = coordinate(origin);
        self.rows(origin, &[header], HEAD);
        self.rows(&format!("{}{}", column_name(left), top + 1), rows, BODY);
    }

    /// The sheet with a row inserted before row `at`, its cells and merges
    /// from there on moved one row down, or `None` when anything else on the
    /// sheet is placed by row.
    pub fn with_row(&self, at: u32) -> Option<Sheet> {
        let placed = self.table.is_some()
            || self.print_area.is_some()
            || self.note.is_some()
            || !self.hidden_rows.is_empty()
            || !self.row_breaks.is_empty()
            || !self.drawing.is_empty()
            || !self.diagram.is_empty()
            || !self.check_boxes.is_empty();
        if placed {
            return None;
        }
        let moved = |row: u32| if row >= at { row + 1 } else { row };
        let mut sheet = self.clone();
        sheet.cells = self
            .cells
            .iter()
            .map(|(&(row, column), cell)| ((moved(row), column), cell.clone()))
            .collect();
        sheet.merges = self
            .merges
            .iter()
            .map(|range| {
                let (left, top, right, bottom) = bounds(range);
                format!(
                    "{}{}:{}{}",
                    column_name(left),
                    moved(top),
                    column_name(right),
                    moved(bottom)
                )
            })
            .collect();
        Some(sheet)
    }

    /// Takes off the line on one side (left, right, top, bottom) of the cell
    /// at (`row`, `column`), as the cell draws it and as its neighbour across
    /// that side does.
    pub fn drop_line(&mut self, row: u32, column: u32, side: usize) {
        let neighbour = match side {
            0 => (row, column.wrapping_sub(1), 1),
            1 => (row, column + 1, 0),
            2 => (row.wrapping_sub(1), column, 3),
            _ => (row + 1, column, 2),
        };
        for (at, index) in [
            ((row, column), side),
            ((neighbour.0, neighbour.1), neighbour.2),
        ] {
            if let Some((_, look)) = self.cells.get_mut(&at) {
                let mut sides = look.sides.unwrap_or([look.border; 4]);
                sides[index] = false;
                look.sides = Some(sides);
            }
        }
    }

    /// Takes the bottom line off every cell of `row`, as a table whose last
    /// row is left open.
    pub fn open_bottom(&mut self, row: u32) {
        for ((y, _), (_, look)) in &mut self.cells {
            if *y == row {
                let [l, r, t, _] = look.sides.unwrap_or([look.border; 4]);
                look.sides = Some([l, r, t, false]);
            }
        }
    }

    /// Writes blank cells on row `to` from column `left` to `right` in the
    /// looks of the cells above them on row `from`, as a second line of a
    /// record drawn in the same box.
    pub fn blank_like(&mut self, from: u32, to: u32, (left, right): (u32, u32)) {
        for column in left..=right {
            if let Some((_, look)) = self.cells.get(&(from, column)) {
                let look = *look;
                self.cells.insert((to, column), (Body::Blank, look));
            }
        }
    }

    /// The sheet with a column inserted before column `at`, its cells and
    /// merges from there on moved one column right, or `None` when anything
    /// else on the sheet is placed by column.
    pub fn with_column(&self, at: u32) -> Option<Sheet> {
        let placed = self.table.is_some()
            || self.print_area.is_some()
            || self.note.is_some()
            || !self.hidden_columns.is_empty()
            || !self.drawing.is_empty()
            || !self.diagram.is_empty()
            || !self.check_boxes.is_empty();
        if placed {
            return None;
        }
        let moved = |column: u32| if column >= at { column + 1 } else { column };
        let mut sheet = self.clone();
        sheet.cells = self
            .cells
            .iter()
            .map(|(&(row, column), cell)| ((row, moved(column)), cell.clone()))
            .collect();
        sheet.merges = self
            .merges
            .iter()
            .map(|range| {
                let (left, top, right, bottom) = bounds(range);
                format!(
                    "{}{top}:{}{bottom}",
                    column_name(moved(left)),
                    column_name(moved(right))
                )
            })
            .collect();
        Some(sheet)
    }

    /// The first and last columns written on rows `top` to `bottom`, blank
    /// cells included.
    pub fn columns(&self, top: u32, bottom: u32) -> Option<(u32, u32)> {
        let columns = || {
            self.cells
                .keys()
                .filter(|(row, _)| (top..=bottom).contains(row))
                .map(|&(_, column)| column)
        };
        Some((columns().min()?, columns().max()?))
    }

    /// Writes a heading in the look of the heading at `like`, or a bordered
    /// body cell when `like` is `None`.
    pub fn label(&mut self, address: &str, text: &str, like: Option<&str>) {
        let look = like.map_or(BODY, |like| {
            let (column, row) = coordinate(like);
            self.cells
                .get(&(row, column))
                .map_or(HEAD, |(_, look)| Look {
                    sides: None,
                    border: true,
                    ..*look
                })
        });
        self.put(address, text, look);
    }

    fn look(&mut self, range: &str, change: impl Fn(Look) -> Look) {
        let (left, top, right, bottom) = bounds(range);
        for ((row, column), (_, look)) in &mut self.cells {
            if (top..=bottom).contains(row) && (left..=right).contains(column) {
                *look = change(*look);
            }
        }
    }
}

/// Fonts, fills and cell formats for the looks in use, and each look's format index.
fn styles(sheets: &[(String, Sheet)]) -> (String, BTreeMap<Look, usize>) {
    let mut looks = vec![BARE];
    for (_, sheet) in sheets {
        for (_, look) in sheet.cells.values() {
            if !looks.contains(look) {
                looks.push(*look);
            }
        }
    }
    let mut fonts = vec![(false, false, None)];
    let mut fills = vec![None, None];
    let mut borders = vec![[false; 4], [true; 4]];
    let mut formats = vec![];
    let mut xfs = String::new();
    for look in &looks {
        let font = (look.bold, look.strike, look.color);
        let font_id = fonts.iter().position(|f| *f == font).unwrap_or_else(|| {
            fonts.push(font);
            fonts.len() - 1
        });
        let fill_id = match look.fill {
            None => 0,
            Some(color) => fills
                .iter()
                .position(|f| *f == Some(color))
                .unwrap_or_else(|| {
                    fills.push(Some(color));
                    fills.len() - 1
                }),
        };
        let format_id = match look.format {
            None => 0,
            Some(code) => {
                164 + formats.iter().position(|f| *f == code).unwrap_or_else(|| {
                    formats.push(code);
                    formats.len() - 1
                })
            }
        };
        let border_id = match look.sides {
            None => usize::from(look.border),
            Some(sides) => borders
                .iter()
                .skip(2)
                .position(|b| *b == sides)
                .map_or_else(
                    || {
                        borders.push(sides);
                        borders.len() - 1
                    },
                    |k| k + 2,
                ),
        };
        let alignment = if look.indent > 0 {
            format!(
                r#" applyAlignment="1"><alignment horizontal="left" indent="{}"/></xf>"#,
                look.indent
            )
        } else if let Some(alignment) = look.alignment {
            format!(r#" applyAlignment="1"><alignment {alignment}/></xf>"#)
        } else {
            "/>".into()
        };
        xfs.push_str(&format!(
            r#"<xf numFmtId="{format_id}" fontId="{font_id}" fillId="{fill_id}" borderId="{border_id}" xfId="0"{alignment}"#
        ));
    }
    let mut x = format!(
        r#"<styleSheet xmlns="{MAIN}"><numFmts count="{}">"#,
        formats.len()
    );
    for (i, code) in formats.iter().enumerate() {
        x.push_str(&format!(
            r#"<numFmt numFmtId="{}" formatCode="{}"/>"#,
            164 + i,
            escape(code)
        ));
    }
    x.push_str(&format!(r#"</numFmts><fonts count="{}">"#, fonts.len()));
    for (bold, strike, color) in &fonts {
        x.push_str(&format!(
            r#"<font>{}{}{}<sz val="11"/><name val="Yu Gothic"/></font>"#,
            if *bold { "<b/>" } else { "" },
            if *strike { "<strike/>" } else { "" },
            color.map_or(String::new(), |c| format!(r#"<color rgb="{c}"/>"#))
        ));
    }
    x.push_str(&format!(r#"</fonts><fills count="{}">"#, fills.len()));
    for (i, fill) in fills.iter().enumerate() {
        x.push_str(&match fill {
            Some(color) => format!(
                r#"<fill><patternFill patternType="solid"><fgColor rgb="{color}"/><bgColor indexed="64"/></patternFill></fill>"#
            ),
            None if i == 1 => r#"<fill><patternFill patternType="gray125"/></fill>"#.into(),
            None => r#"<fill><patternFill patternType="none"/></fill>"#.into(),
        });
    }
    x.push_str(&format!(r#"</fills><borders count="{}">"#, borders.len()));
    for sides in &borders {
        let side = |name: &str, drawn: bool| {
            if drawn {
                format!(r#"<{name} style="thin"/>"#)
            } else {
                format!("<{name}/>")
            }
        };
        x.push_str(&format!(
            "<border>{}{}{}{}<diagonal/></border>",
            side("left", sides[0]),
            side("right", sides[1]),
            side("top", sides[2]),
            side("bottom", sides[3])
        ));
    }
    x.push_str(r#"</borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>"#);
    x.push_str(&format!(
        r#"<cellXfs count="{}">{xfs}</cellXfs></styleSheet>"#,
        looks.len()
    ));
    (
        x,
        looks.into_iter().enumerate().map(|(i, l)| (l, i)).collect(),
    )
}

fn worksheet(sheet: &Sheet, formats: &BTreeMap<Look, usize>) -> String {
    let mut x = format!(r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}">"#);
    if sheet.fit_one_page {
        x.push_str(r#"<sheetPr><pageSetUpPr fitToPage="1"/></sheetPr>"#);
    }
    if !sheet.hidden_columns.is_empty() {
        x.push_str("<cols>");
        for column in &sheet.hidden_columns {
            x.push_str(&format!(
                r#"<col min="{column}" max="{column}" width="9" hidden="1" customWidth="1"/>"#
            ));
        }
        x.push_str("</cols>");
    }
    x.push_str("<sheetData>");
    let mut current = 0;
    for ((row, column), (body, look)) in &sheet.cells {
        if *row != current {
            if current != 0 {
                x.push_str("</row>");
            }
            x.push_str(&format!(
                r#"<row r="{row}"{}>"#,
                if sheet.hidden_rows.contains(row) {
                    r#" hidden="1""#
                } else {
                    ""
                }
            ));
            current = *row;
        }
        let head = format!(
            r#"<c r="{}{row}" s="{}""#,
            column_name(*column),
            formats[look]
        );
        x.push_str(&match body {
            Body::Text(text) => format!(
                r#"{head} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                escape(text)
            ),
            Body::BoldRun(text) => format!(
                r#"{head} t="inlineStr"><is><r><rPr><b/></rPr><t>{}</t></r></is></c>"#,
                escape(text)
            ),
            Body::Phonetic(text, reading) => format!(
                r#"{head} t="inlineStr"><is><t>{}</t><rPh sb="0" eb="{}"><t>{}</t></rPh></is></c>"#,
                escape(text),
                text.chars().count(),
                escape(reading)
            ),
            Body::Number(value) => format!("{head}><v>{value}</v></c>"),
            Body::Error(value) => format!(r#"{head} t="e"><v>{value}</v></c>"#),
            Body::Formula(formula) => format!("{head}><f>{}</f></c>", escape(formula)),
            Body::Blank => format!("{head}/>"),
        });
    }
    if current != 0 {
        x.push_str("</row>");
    }
    x.push_str("</sheetData>");
    if !sheet.merges.is_empty() {
        x.push_str("<mergeCells>");
        for merge in &sheet.merges {
            x.push_str(&format!(r#"<mergeCell ref="{merge}"/>"#));
        }
        x.push_str("</mergeCells>");
    }
    if sheet.fit_one_page {
        x.push_str(
            r#"<pageSetup paperSize="9" orientation="landscape" fitToWidth="1" fitToHeight="1"/>"#,
        );
    }
    if !sheet.row_breaks.is_empty() {
        x.push_str(&format!(
            r#"<rowBreaks count="{}" manualBreakCount="{}">"#,
            sheet.row_breaks.len(),
            sheet.row_breaks.len()
        ));
        for row in &sheet.row_breaks {
            x.push_str(&format!(r#"<brk id="{row}" min="0" max="16383" man="1"/>"#));
        }
        x.push_str("</rowBreaks>");
    }
    if !sheet.drawing.is_empty() {
        x.push_str(r#"<drawing r:id="drawing"/>"#);
    }
    if !sheet.check_boxes.is_empty() {
        x.push_str("<controls>");
        for (i, (shape, ..)) in sheet.check_boxes.iter().enumerate() {
            x.push_str(&format!(
                r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice Requires="x14"><control shapeId="{shape}" r:id="control{i}" name="Check Box {i}"><controlPr defaultSize="0"/></control></mc:Choice></mc:AlternateContent>"#
            ));
        }
        x.push_str("</controls>");
    }
    if sheet.table.is_some() {
        x.push_str(r#"<tableParts count="1"><tablePart r:id="table"/></tableParts>"#);
    }
    x.push_str("</worksheet>");
    x
}

/// One workbook holding every case, each on the sheet named by its ID.
pub fn workbook(sheets: Vec<(String, Sheet)>) -> Vec<u8> {
    let (style, formats) = styles(&sheets);
    let mut parts = BTreeMap::new();
    let mut book = format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets>"#);
    let mut rels = format!(
        r#"<Relationships xmlns="{PKG}"><Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#
    );
    let mut defined_names = String::new();
    for (i, (name, sheet)) in sheets.iter().enumerate() {
        let n = i + 1;
        book.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{n}" r:id="s{n}"/>"#
        ));
        if let Some(area) = sheet.print_area {
            defined_names.push_str(&format!(
                r#"<definedName name="_xlnm.Print_Area" localSheetId="{i}">'{name}'!{area}</definedName>"#
            ));
        }
        rels.push_str(&format!(
            r#"<Relationship Id="s{n}" Type="{REL}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        ));
        parts.insert(
            format!("xl/worksheets/sheet{n}.xml"),
            worksheet(sheet, &formats),
        );
        let mut sheet_rels = String::new();
        if !sheet.drawing.is_empty() {
            sheet_rels.push_str(&format!(
                r#"<Relationship Id="drawing" Type="{REL}/drawing" Target="../drawings/drawing{n}.xml"/>"#
            ));
            parts.insert(
                format!("xl/drawings/drawing{n}.xml"),
                format!(
                    r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING}">{}</xdr:wsDr>"#,
                    sheet.drawing
                ),
            );
        }
        if !sheet.diagram.is_empty() {
            let mut points = String::new();
            for (k, text) in sheet.diagram.iter().enumerate() {
                points.push_str(&format!(
                    r#"<dgm:pt modelId="{k}"><dgm:prSet/><dgm:spPr/><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></dgm:t></dgm:pt><dgm:pt modelId="s{k}" type="sibTrans"><dgm:prSet/><dgm:spPr/><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr/></a:p></dgm:t></dgm:pt>"#
                ));
            }
            parts.insert(
                format!("xl/diagrams/data{n}.xml"),
                format!(
                    r#"<dgm:dataModel xmlns:dgm="{DIAGRAM}" xmlns:a="{DRAWING}"><dgm:ptLst><dgm:pt modelId="doc" type="doc"><dgm:prSet/><dgm:spPr/><dgm:t><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr/></a:p></dgm:t></dgm:pt>{points}</dgm:ptLst></dgm:dataModel>"#
                ),
            );
            parts.insert(
                format!("xl/drawings/_rels/drawing{n}.xml.rels"),
                format!(
                    r#"<Relationships xmlns="{PKG}"><Relationship Id="dm" Type="{REL}/diagramData" Target="../diagrams/data{n}.xml"/></Relationships>"#
                ),
            );
        }
        for (k, (_, checked, linked)) in sheet.check_boxes.iter().enumerate() {
            sheet_rels.push_str(&format!(
                r#"<Relationship Id="control{k}" Type="{REL}/ctrlProp" Target="../ctrlProps/ctrlProp{n}_{k}.xml"/>"#
            ));
            parts.insert(
                format!("xl/ctrlProps/ctrlProp{n}_{k}.xml"),
                format!(
                    r#"<formControlPr xmlns="{X14}" objectType="CheckBox"{}{} lockText="1"/>"#,
                    if *checked {
                        r#" checked="Checked""#
                    } else {
                        ""
                    },
                    linked.map_or(String::new(), |cell| format!(r#" fmlaLink="{cell}""#))
                ),
            );
        }
        if let Some(range) = sheet.table {
            sheet_rels.push_str(&format!(
                r#"<Relationship Id="table" Type="{REL}/table" Target="../tables/table{n}.xml"/>"#
            ));
            let (left, top, right, _) = bounds(range);
            let columns: String = (left..=right)
                .map(|column| {
                    let name = match &sheet.cells[&(top, column)].0 {
                        Body::Text(text) => text.as_str(),
                        _ => panic!("table header must be text"),
                    };
                    format!(r#"<tableColumn id="{column}" name="{}"/>"#, escape(name))
                })
                .collect();
            parts.insert(
                format!("xl/tables/table{n}.xml"),
                format!(
                    r#"<table xmlns="{MAIN}" id="{n}" name="T{n}" displayName="T{n}" ref="{range}"><tableColumns count="{}">{columns}</tableColumns></table>"#,
                    right - left + 1
                ),
            );
        }
        if let Some((address, text)) = sheet.note {
            sheet_rels.push_str(&format!(
                r#"<Relationship Id="note" Type="{REL}/comments" Target="../comments{n}.xml"/>"#
            ));
            parts.insert(
                format!("xl/comments{n}.xml"),
                format!(
                    r#"<comments xmlns="{MAIN}"><authors><author>担当者</author></authors><commentList><comment ref="{address}" authorId="0"><text><t>{text}</t></text></comment></commentList></comments>"#
                ),
            );
        }
        if !sheet_rels.is_empty() {
            parts.insert(
                format!("xl/worksheets/_rels/sheet{n}.xml.rels"),
                format!(r#"<Relationships xmlns="{PKG}">{sheet_rels}</Relationships>"#),
            );
        }
    }
    book.push_str("</sheets>");
    if !defined_names.is_empty() {
        book.push_str(&format!("<definedNames>{defined_names}</definedNames>"));
    }
    book.push_str("</workbook>");
    rels.push_str("</Relationships>");
    parts.insert("xl/workbook.xml".into(), book);
    parts.insert("xl/_rels/workbook.xml.rels".into(), rels);
    parts.insert("xl/styles.xml".into(), style);
    let mut content_types = String::from(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
    );
    for name in parts.keys() {
        let mime = if name == "xl/workbook.xml" {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
        } else if name == "xl/styles.xml" {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"
        } else if name.starts_with("xl/worksheets/") && name.ends_with(".xml") {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"
        } else if name.starts_with("xl/drawings/") && name.ends_with(".xml") {
            "application/vnd.openxmlformats-officedocument.drawing+xml"
        } else if name.starts_with("xl/diagrams/") && name.ends_with(".xml") {
            "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml"
        } else if name.starts_with("xl/tables/") && name.ends_with(".xml") {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"
        } else if name.starts_with("xl/ctrlProps/") && name.ends_with(".xml") {
            "application/vnd.ms-excel.controlproperties+xml"
        } else if name.starts_with("xl/comments") && name.ends_with(".xml") {
            "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"
        } else {
            continue;
        };
        content_types.push_str(&format!(
            r#"<Override PartName="/{name}" ContentType="{mime}"/>"#
        ));
    }
    content_types.push_str("</Types>");
    parts.insert("[Content_Types].xml".into(), content_types);
    parts.insert(
        "_rels/.rels".into(),
        format!(
            r#"<Relationships xmlns="{PKG}"><Relationship Id="r1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
        ),
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        roxmltree::Document::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// What a person reads from the sheet.
pub enum Check {
    /// The cells with a value in the range form exactly one table.
    Table(&'static str),
    /// The same, excluding prose cells deliberately placed inside its rectangle.
    TableExcept(&'static str, &'static [&'static str]),
    /// The cell belongs to no table.
    Outside(&'static str),
    /// The source cell survives regardless of its structural interpretation.
    Present(&'static str),
    /// The cell is a table title: `text` in the table, or outside every table
    /// in a text element that a table lists as a description. It is neither a
    /// header nor a record.
    Title(&'static str),
    /// The cell lies outside every table, in a text element that the table
    /// holding the second cell lists as a description: a note on it.
    Describes(&'static str, &'static str),
    Role(&'static str, &'static str),
    /// The cell's headers are exactly these cells.
    Headers(&'static str, &'static [&'static str]),
    /// These local headers are required; only the named earlier-section
    /// headers may additionally appear when the sections are joined.
    HeadersAllowed(
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    ),
    /// The cells with a value in the range form exactly one table, nested in
    /// the table holding the cell, with exactly these context cells.
    Nested(&'static str, &'static str, &'static [&'static str]),
    /// A fact of the extraction, judged by the named function in the test.
    Fact(&'static str),
}

pub enum Status {
    /// The import and the inference read the sheet as a person does.
    Reads,
    /// Known limit, with the reason the reading needs more than layout.
    Limit(&'static str),
    /// The table boundary has more than one defensible reading. Checks cover
    /// only facts common to those readings.
    Ambiguous(&'static str),
}

pub struct Case {
    pub id: &'static str,
    pub title: &'static str,
    pub status: Status,
    pub checks: Vec<Check>,
    pub sheet: Sheet,
}

/// Rows of cell values.
type Rows = &'static [&'static [&'static str]];

const ITEM_HEAD: [&str; 4] = ["品名", "単価", "数量", "金額"];
const ITEMS: [&[&str]; 4] = [
    &["りんご", "120", "30", "3600"],
    &["みかん", "80", "50", "4000"],
    &["ぶどう", "300", "12", "3600"],
    &["もも", "250", "8", "2000"],
];
const STEPS: [&[&str]; 3] = [
    &["設計", "佐藤", "9/10"],
    &["開発", "田中", "9/20"],
    &["試験", "鈴木", "9/30"],
];

pub fn anchor(range: &str, body: &str) -> String {
    let (left, top, right, bottom) = bounds(range);
    format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>{right}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{bottom}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>{body}<xdr:clientData/></xdr:twoCellAnchor>"#,
        left - 1,
        top - 1
    )
}

pub fn shape(id: u32, geometry: &str, text: &str) -> String {
    format!(
        r#"<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="Shape {id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom></xdr:spPr><xdr:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#
    )
}

/// A connector, attached to the shapes `ends` when given.
fn connector(id: u32, geometry: &str, ends: Option<(u32, u32)>) -> String {
    let ends = ends.map_or(String::new(), |(from, to)| {
        format!(r#"<a:stCxn id="{from}" idx="3"/><a:endCxn id="{to}" idx="1"/>"#)
    });
    format!(
        r#"<xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="{id}" name="Connector {id}"/><xdr:cNvCxnSpPr>{ends}</xdr:cNvCxnSpPr></xdr:nvCxnSpPr><xdr:spPr><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></xdr:spPr></xdr:cxnSp>"#
    )
}

/// Three boxes in a row joined by two arrows.
fn flow(attached: bool) -> String {
    let geometry = if attached {
        "straightConnector1"
    } else {
        "line"
    };
    [
        anchor("B3:C4", &shape(2, "roundRect", "受付")),
        anchor("E3:F4", &shape(3, "roundRect", "審査")),
        anchor("H3:I4", &shape(4, "roundRect", "承認")),
        anchor("D3:D3", &connector(5, geometry, attached.then_some((2, 3)))),
        anchor("G3:G3", &connector(6, geometry, attached.then_some((3, 4)))),
    ]
    .concat()
}

/// Move the screen-list grid while retaining every value, vertical merge, and look.
fn remap_screen_list(sheet: &mut Sheet, columns: impl Fn(u32, u32) -> (u32, u32)) {
    let mut moved = vec![];
    sheet.merges.retain(|range| {
        let (left, top, right, bottom) = bounds(range);
        if !(8..=24).contains(&top) {
            return true;
        }
        let (new_left, new_right) = columns(left, right);
        let (body, look) = &sheet.cells[&(top, left)];
        let value = match body {
            Body::Text(value) | Body::Number(value) => value.clone(),
            _ => panic!("screen list anchor must contain text or a number"),
        };
        moved.push((
            format!(
                "{}{top}:{}{bottom}",
                column_name(new_left),
                column_name(new_right)
            ),
            value,
            *look,
        ));
        false
    });
    sheet.cells.retain(|(row, _), _| !(8..=24).contains(row));
    for (range, value, look) in moved {
        sheet.merge(&range, &value, look);
    }
}

fn enclose_screen_tables(sheet: &mut Sheet) {
    for row in 5..=25 {
        for column in [1, 23] {
            sheet
                .cells
                .entry((row, column))
                .or_insert((Body::Blank, BODY));
        }
    }
    for column in 1..=23 {
        sheet
            .cells
            .entry((25, column))
            .or_insert((Body::Blank, BODY));
    }
}

/// Every case, in the order of the report.
pub fn cases() -> Vec<Case> {
    use Check::*;
    use Status::*;
    let mut cases = vec![];
    let mut add = |id, title, status, checks: Vec<Check>, build: &dyn Fn(&mut Sheet)| {
        let mut sheet = Sheet::default();
        sheet.put("A1", title, BOLD_BARE);
        build(&mut sheet);
        cases.push(Case {
            id,
            title,
            status,
            checks,
            sheet,
        });
    };

    // A. Where a table begins and ends.
    add(
        "A01",
        "上下に隣接する2表",
        Reads,
        vec![
            Table("A3:C6"),
            Table("A7:D10"),
            Role("A7", "column_header"),
            Headers("B9", &["B7", "A9"]),
        ],
        &|s| {
            s.grid("A3", &["工程", "担当", "期限"], &STEPS);
            s.grid("A7", &ITEM_HEAD, &ITEMS[..3]);
        },
    );
    add(
        "A02",
        "左右に隣接する2表",
        Reads,
        vec![Table("A3:C6"), Table("D3:F8"), Headers("E5", &["E3", "D5"])],
        &|s| {
            s.grid("A3", &["工程", "担当", "期限"], &STEPS);
            s.grid(
                "D3",
                &["品名", "単価", "数量"],
                &[
                    &["りんご", "120", "30"],
                    &["みかん", "80", "50"],
                    &["ぶどう", "300", "12"],
                    &["もも", "250", "8"],
                    &["なし", "200", "5"],
                ],
            );
        },
    );
    add(
        "A03",
        "表の直下の注記",
        Reads,
        vec![Table("A3:D7"), Outside("A8")],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.put("A8", "※1 金額は税抜。端数は切り捨て。", BARE);
        },
    );
    add(
        "A04",
        "太字でない表題",
        Reads,
        vec![
            Title("A3"),
            Role("B4", "column_header"),
            Headers("B5", &["B4", "A5"]),
        ],
        &|s| {
            s.merge("A3:D3", "月次売上（2026年8月）", BODY);
            s.grid("A4", &ITEM_HEAD, &ITEMS);
        },
    );
    add(
        "A05",
        "表より狭い表題",
        Reads,
        vec![
            Title("A3"),
            Role("B4", "column_header"),
            Headers("B5", &["B4", "A5"]),
        ],
        &|s| {
            s.put("A3", "在庫一覧", BOLD_BARE);
            s.grid("A4", &ITEM_HEAD, &ITEMS);
        },
    );
    add(
        "A06",
        "右上の単位注記",
        Reads,
        vec![
            Role("B4", "column_header"),
            Headers("B5", &["B4", "A5"]),
            Outside("D3"),
        ],
        &|s| {
            s.put("D3", "（単位：円）", BARE);
            s.grid("A4", &ITEM_HEAD, &ITEMS);
        },
    );
    add(
        "A07",
        "表題と単位が同じ行",
        Reads,
        vec![Title("A3"), Title("D3"), Headers("D5", &["D4", "A5"])],
        &|s| {
            s.put("A3", "部門別予算", BOLD_BARE);
            s.put("D3", "（単位：千円）", BOLD_BARE);
            s.grid(
                "A4",
                &["部門", "前年", "今年", "増減"],
                &[
                    &["営業", "1200", "1300", "100"],
                    &["開発", "2400", "2600", "200"],
                    &["管理", "800", "780", "-20"],
                ],
            );
        },
    );
    add(
        "A08",
        "表の途中の区切り列",
        Reads,
        vec![Table("A3:F7"), Headers("F5", &["F3", "A5"])],
        &|s| {
            s.grid(
                "A3",
                &ITEM_HEAD[..3],
                &[
                    &ITEMS[0][..3],
                    &ITEMS[1][..3],
                    &ITEMS[2][..3],
                    &ITEMS[3][..3],
                ],
            );
            s.grid(
                "E3",
                &["金額", "在庫"],
                &[
                    &["3600", "60"],
                    &["4000", "100"],
                    &["3600", "24"],
                    &["2000", "16"],
                ],
            );
        },
    );
    add(
        "A09",
        "塗りつぶしの区切り行",
        Reads,
        vec![Table("A3:C5"), Table("A7:D9"), Role("A7", "column_header")],
        &|s| {
            s.grid("A3", &["工程", "担当", "期限"], &STEPS[..2]);
            for column in ["A6", "B6", "C6", "D6"] {
                s.set(
                    column,
                    Body::Blank,
                    Look {
                        fill: Some(GRAY),
                        ..BARE
                    },
                );
            }
            s.grid("A7", &ITEM_HEAD, &ITEMS[..2]);
        },
    );
    add(
        "A10",
        "ラベルと値が2組並ぶ帳票",
        Reads,
        vec![
            Headers("B3", &["A3"]),
            Role("C3", "row_header"),
            Headers("D3", &["C3"]),
            Headers("D5", &["C5"]),
        ],
        &|s| {
            for (row, line) in [
                ["顧客名", "山田商事", "担当者", "佐藤"],
                ["受注日", "2026/9/1", "納期", "2026/9/30"],
                ["支払条件", "月末締め翌月払い", "備考", "分納可"],
            ]
            .iter()
            .enumerate()
            {
                for (column, value) in line.iter().enumerate() {
                    let address = format!("{}{}", column_name(column as u32 + 1), row + 3);
                    s.put(&address, value, if column % 2 == 0 { FILLED } else { BODY });
                }
            }
        },
    );
    add(
        "A11",
        "番号付きの手順（本文）",
        Reads,
        vec![Outside("A3"), Outside("B5")],
        &|s| {
            s.rows(
                "A3",
                &[
                    &["1.", "受注データを取り込む。"],
                    &["2.", "在庫を引き当てる。"],
                    &["3.", "引当結果を確認する。"],
                    &["4.", "出荷指示を作成する。"],
                    &["5.", "結果を通知する。"],
                ],
                BARE,
            );
        },
    );
    add(
        "A12",
        "1列だけの表",
        Reads,
        vec![
            Table("A3:A7"),
            Role("A3", "column_header"),
            Headers("A5", &["A3"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["対象システム"],
                &[&["受注管理"], &["在庫管理"], &["出荷管理"], &["請求管理"]],
            );
        },
    );
    add(
        "A13",
        "離れた備考列",
        Reads,
        vec![Table("A3:F7"), Headers("F5", &["F3", "A5"])],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.grid(
                "F3",
                &["備考"],
                &[&["青森産"], &["愛媛産"], &["山梨産"], &["岡山産"]],
            );
        },
    );
    add(
        "A14",
        "全面に罫線を引いた枠",
        Reads,
        vec![
            Table("B4:C6"),
            Table("E8:F10"),
            Headers("C5", &["C4", "B5"]),
        ],
        &|s| {
            for row in 3..12 {
                for column in 1..8 {
                    s.set(&format!("{}{row}", column_name(column)), Body::Blank, BODY);
                }
            }
            s.grid(
                "B4",
                &["工程", "担当"],
                &[&["設計", "佐藤"], &["開発", "田中"]],
            );
            s.grid(
                "E8",
                &["品名", "数量"],
                &[&["りんご", "30"], &["みかん", "50"]],
            );
        },
    );
    add(
        "A15",
        "見出しと明細の間の空行",
        Reads,
        vec![Table("A3:D8"), Headers("B6", &["B3", "A6"])],
        &|s| {
            s.rows("A3", &[&ITEM_HEAD[..]], HEAD);
            s.rows("A5", &ITEMS, BODY);
        },
    );
    add(
        "A16",
        "表の中の区分行",
        Reads,
        vec![
            Table("A3:C9"),
            Headers("B5", &["B3", "A4", "A5"]),
            Headers("B8", &["B3", "A7", "A8"]),
        ],
        &|s| {
            let band = Look {
                bold: true,
                fill: Some(GRAY),
                ..BODY
            };
            s.rows("A3", &[&["機能", "工数", "担当"]], HEAD);
            s.merge("A4:C4", "■ 基本機能", band);
            s.rows(
                "A5",
                &[&["受注登録", "20", "佐藤"], &["在庫引当", "15", "田中"]],
                BODY,
            );
            s.merge("A7:C7", "■ 拡張機能", band);
            s.rows(
                "A8",
                &[&["一括取込", "10", "鈴木"], &["帳票出力", "8", "高橋"]],
                BODY,
            );
        },
    );
    add(
        "A17",
        "共通表題の下で斜めに接する二つの表",
        Reads,
        vec![
            Title("A2"),
            Table("A4:C7"),
            Table("D8:F11"),
            Headers("B6", &["B4", "A6"]),
            Headers("E10", &["E8", "D10"]),
        ],
        &|s| {
            s.merge("A2:F2", "部門別の進捗と費用", BOLD_BARE);
            s.grid("A4", &["工程", "担当", "期限"], &STEPS);
            s.grid(
                "D8",
                &["費目", "単価", "数量"],
                &[
                    &["設計", "120", "3"],
                    &["開発", "80", "5"],
                    &["試験", "300", "2"],
                ],
            );
        },
    );
    add(
        "A18",
        "多段見出しと明細中の再掲見出し",
        Reads,
        vec![
            Table("A3:E11"),
            Role("C8", "column_header"),
            HeadersAllowed("C10", &["C8", "A10"], &["B3"]),
            HeadersAllowed("E10", &["E8", "A10"], &["D3"]),
        ],
        &|s| {
            s.merge("B3:C3", "前半", HEAD);
            s.merge("D3:E3", "後半", HEAD);
            s.rows("A4", &[&["品目", "4月", "5月", "6月", "7月"]], HEAD);
            s.rows(
                "A5",
                &[
                    &["りんご", "10", "11", "12", "13"],
                    &["みかん", "20", "21", "22", "23"],
                ],
                BODY,
            );
            s.rows("A8", &[&["品目", "4月", "5月", "6月", "7月"]], HEAD);
            s.rows(
                "A9",
                &[
                    &["ぶどう", "30", "31", "32", "33"],
                    &["もも", "40", "41", "42", "43"],
                    &["なし", "50", "51", "52", "53"],
                ],
                BODY,
            );
        },
    );
    add(
        "A19",
        "表の右辺に接する二つの注記",
        Reads,
        vec![
            Table("A3:D7"),
            Outside("E4"),
            Outside("E6"),
            Describes("E4", "A4"),
            Describes("E6", "A4"),
            Headers("D5", &["D3", "A5"]),
        ],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.put("E4", "※価格は参考値", BARE);
            s.put("E6", "※数量は見込み", BARE);
        },
    );
    add(
        "A20",
        "共通表題の下の三表と接触する注記",
        Reads,
        vec![
            Title("A2"),
            Table("A4:D8"),
            Table("F4:I7"),
            Table("C10:F13"),
            Outside("E5"),
            Describes("E5", "A5"),
            Describes("E7", "A5"),
            Headers("B6", &["B4", "A6"]),
            Headers("G6", &["G4", "F6"]),
            Headers("D12", &["D10", "C12"]),
        ],
        &|s| {
            s.merge("A2:I2", "製品別の在庫・出荷・費用", BOLD_BARE);
            s.grid("A4", &ITEM_HEAD, &ITEMS);
            s.grid(
                "F4",
                &["品目", "予定", "実績", "差分"],
                &[
                    &["りんご", "30", "28", "-2"],
                    &["みかん", "50", "52", "2"],
                    &["ぶどう", "12", "11", "-1"],
                ],
            );
            s.grid(
                "C10",
                &["費目", "単価", "数量", "金額"],
                &[
                    &["輸送", "100", "3", "300"],
                    &["保管", "80", "5", "400"],
                    &["検品", "60", "2", "120"],
                ],
            );
            s.put("E5", "※左表は税抜", BARE);
            s.put("E7", "※数量は暫定", BARE);
        },
    );
    add(
        "A21",
        "疎な備考列にも見出しがある表",
        Reads,
        vec![
            Table("A3:E7"),
            Role("E4", "data"),
            Headers("E6", &["E3", "A6"]),
        ],
        &|s| {
            s.rows("A3", &[&["品名", "単価", "数量", "金額", "備考"]], HEAD);
            s.rows(
                "A4",
                &[
                    &["りんご", "120", "30", "3600", "※青森産"],
                    &["みかん", "80", "50", "4000", ""],
                    &["ぶどう", "300", "12", "3600", "※山梨産"],
                    &["もも", "250", "8", "2000", ""],
                ],
                BODY,
            );
            s.look("E4", |_| BARE);
            s.look("E6", |_| BARE);
        },
    );

    // B. Which cells are headers, and which header a value belongs to.
    add(
        "B01",
        "見出しが色だけ",
        Reads,
        vec![Role("B3", "column_header"), Headers("B5", &["B3", "A5"])],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.look("A3:D3", |l| Look { bold: false, ..l });
        },
    );
    add(
        "B02",
        "見出しの1セルだけ太字でない",
        Reads,
        vec![
            Role("C3", "column_header"),
            Role("B3", "column_header"),
            Headers("B5", &["B3", "A5"]),
        ],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.look("C3", |l| Look { bold: false, ..l });
        },
    );
    add(
        "B03",
        "表全体が太字",
        Reads,
        vec![
            Role("B5", "data"),
            Role("A5", "row_header"),
            Headers("B5", &["B3", "A5"]),
        ],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.look("A4:D7", |l| Look { bold: true, ..l });
        },
    );
    add(
        "B04",
        "見出し直下の太字の合計行",
        Reads,
        vec![
            Role("C4", "data"),
            Role("A4", "row_header"),
            Headers("C5", &["C3", "A5"]),
        ],
        &|s| {
            s.rows("A3", &[&ITEM_HEAD[..]], HEAD);
            s.rows("A4", &[&["合計", "", "100", "13200"]], BOLD);
            s.rows("A5", &ITEMS, BODY);
        },
    );
    add(
        "B05",
        "文字単位の太字（リッチテキスト）",
        Reads,
        vec![Role("B3", "column_header"), Headers("B5", &["B3", "A5"])],
        &|s| {
            for (column, text) in ["A3", "B3", "C3", "D3"].iter().zip(ITEM_HEAD) {
                s.set(column, Body::BoldRun(text.into()), BODY);
            }
            s.rows("A4", &ITEMS, BODY);
        },
    );
    add(
        "B06",
        "上段が一部の列だけの2段見出し",
        Reads,
        vec![
            Role("C4", "column_header"),
            Role("C3", "column_header"),
            Headers("D5", &["C3", "D4", "A5"]),
        ],
        &|s| {
            s.merge("C3:E3", "第1四半期", HEAD);
            s.grid(
                "A4",
                &["品名", "単位", "4月", "5月", "6月"],
                &[
                    &["りんご", "箱", "30", "28", "35"],
                    &["みかん", "箱", "50", "44", "61"],
                    &["ぶどう", "房", "12", "15", "9"],
                ],
            );
        },
    );
    add(
        "B07",
        "見出しの下の単位行",
        Reads,
        vec![
            Role("B4", "column_header"),
            Headers("B5", &["B3", "B4", "A5"]),
        ],
        &|s| {
            s.rows("A3", &[&ITEM_HEAD[..]], HEAD);
            s.set("A4", Body::Blank, FILLED);
            s.rows("B4", &[&["(円)", "(個)", "(円)"]], FILLED);
            s.rows("A5", &ITEMS, BODY);
        },
    );
    add(
        "B08",
        "見出し2列にまたがるデータ",
        Reads,
        vec![
            Headers("B4", &["B3", "A4"]),
            Headers("B5", &["B3", "C3", "A5"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["作業", "開始", "終了", "場所"],
                &[&["朝会", "9:00", "9:15", "会議室A"]],
            );
            s.put("A5", "棚卸", BODY);
            s.merge("B5:C5", "終日", BODY);
            s.put("D5", "倉庫", BODY);
            s.rows("A6", &[&["夕会", "17:00", "17:15", "会議室A"]], BODY);
        },
    );
    add(
        "B09",
        "見出しと明細で結合幅が違う",
        Reads,
        vec![Headers("B4", &["B3", "A4"]), Headers("E4", &["D3", "A4"])],
        &|s| {
            s.put("A3", "番号", HEAD);
            s.merge("B3:C3", "品名", HEAD);
            s.merge("D3:E3", "備考", HEAD);
            for (row, (number, name, note)) in [
                ("A-1", "りんご（贈答用・特選）", "要冷蔵"),
                ("A-2", "みかん（家庭用）", "常温"),
            ]
            .into_iter()
            .enumerate()
            {
                let row = row + 4;
                s.put(&format!("A{row}"), number, BODY);
                s.merge(&format!("B{row}:D{row}"), name, BODY);
                s.put(&format!("E{row}"), note, BODY);
            }
        },
    );
    add(
        "B10",
        "分類を先頭行だけに書く",
        Reads,
        vec![
            Headers("C4", &["C3", "A4"]),
            Headers("C5", &["C3", "A4"]),
            Headers("C8", &["C3", "A7"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["分類", "項目", "金額"],
                &[
                    &["人件費", "設計", "300"],
                    &["", "開発", "900"],
                    &["", "試験", "400"],
                    &["経費", "旅費", "50"],
                    &["", "通信費", "20"],
                ],
            );
        },
    );
    add(
        "B11",
        "数値の行見出し",
        Reads,
        vec![Role("A5", "row_header"), Headers("B5", &["B3", "A5"])],
        &|s| {
            s.grid(
                "A3",
                &["年度", "売上", "利益"],
                &[
                    &["2023", "1200", "100"],
                    &["2024", "1350", "140"],
                    &["2025", "1500", "180"],
                ],
            );
        },
    );
    add(
        "B12",
        "行見出しが中央の列",
        Reads,
        vec![
            Role("B5", "row_header"),
            Headers("A4", &["A3", "B4"]),
            Headers("C5", &["C3", "B5"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["借方金額", "科目", "貸方金額"],
                &[
                    &["5000", "現金", ""],
                    &["", "売上", "5000"],
                    &["1200", "仕入", ""],
                    &["", "買掛金", "1200"],
                ],
            );
        },
    );
    add(
        "B13",
        "横持ちの表（見出しが左列）",
        Reads,
        vec![Headers("C4", &["A4", "C3"]), Headers("D5", &["A5", "D3"])],
        &|s| {
            for (row, line) in [
                ["品名", "りんご", "みかん", "ぶどう"],
                ["単価", "120", "80", "300"],
                ["在庫", "30", "50", "12"],
                ["産地", "青森", "愛媛", "山梨"],
            ]
            .iter()
            .enumerate()
            {
                s.put(&format!("A{}", row + 3), line[0], HEAD);
                s.rows(&format!("B{}", row + 3), &[&line[1..]], BODY);
            }
        },
    );
    add(
        "B14",
        "左右に折り返した一覧",
        Reads,
        vec![Headers("B5", &["B3", "A5"]), Headers("D5", &["D3", "C5"])],
        &|s| {
            s.grid(
                "A3",
                &["コード", "名称", "コード", "名称"],
                &[
                    &["A01", "東京", "B01", "大阪"],
                    &["A02", "横浜", "B02", "神戸"],
                    &["A03", "千葉", "B03", "京都"],
                ],
            );
        },
    );
    add(
        "B15",
        "Excelテーブルの上のグループ見出し",
        Reads,
        vec![
            Headers("C5", &["B3", "C4", "A5"]),
            Headers("E6", &["D3", "E4", "A6"]),
        ],
        &|s| {
            s.merge("B3:C3", "上期", HEAD);
            s.merge("D3:E3", "下期", HEAD);
            s.rows(
                "A4",
                &[
                    &["品名", "Q1", "Q2", "Q3", "Q4"],
                    &["りんご", "30", "28", "35", "40"],
                    &["みかん", "50", "44", "61", "70"],
                    &["ぶどう", "12", "15", "9", "11"],
                ],
                BODY,
            );
            s.table = Some("A4:E7");
        },
    );
    add(
        "B16",
        "縦結合した行見出しと小計",
        Reads,
        vec![
            Table("A3:D10"),
            Headers("C5", &["C3", "A4", "B5"]),
            Headers("C7", &["C3", "A7", "B7"]),
            Role("C8", "data"),
            Headers("C10", &["C3", "A10"]),
        ],
        &|s| {
            s.rows("A3", &[&["部門", "工程", "工数", "担当"]], HEAD);
            s.merge("A4:A6", "開発", BODY);
            s.rows(
                "B4",
                &[
                    &["設計", "20", "佐藤"],
                    &["実装", "35", "田中"],
                    &["試験", "12", "鈴木"],
                ],
                BODY,
            );
            s.merge("A7:A9", "運用", BODY);
            s.rows(
                "B7",
                &[
                    &["監視", "8", "山田"],
                    &["保守", "15", "高橋"],
                    &["改善", "10", "伊藤"],
                ],
                BODY,
            );
            s.rows("A10", &[&["合計", "", "100", ""]], BOLD);
        },
    );
    add(
        "B17",
        "文字のコードと数値が混在する行見出し",
        Reads,
        vec![
            Table("A3:D7"),
            Role("A5", "row_header"),
            // The name beside the code names the record with it.
            Headers("C5", &["C3", "A5", "B5"]),
            Fact("先頭ゼロを含むコードを区別できる"),
        ],
        &|s| {
            s.grid(
                "A3",
                &["コード", "名称", "数量", "金額"],
                &[
                    &["", "部品A", "3", "1200"],
                    &["", "部品B", "4", "800"],
                    &["", "部品C", "5", "750"],
                    &["", "部品D", "6", "900"],
                ],
            );
            for (row, code) in ["0012", "0013", "12", "13"].into_iter().enumerate() {
                s.set(&format!("A{}", row + 4), Body::Text(code.into()), BODY);
            }
        },
    );
    add(
        "B18",
        "多段見出しと縦結合した部門を空行越しに再掲",
        Reads,
        vec![
            Table("A3:F13"),
            Role("D10", "column_header"),
            Headers("D6", &["C3", "D4", "A5", "B6"]),
            HeadersAllowed("F12", &["F10", "A11", "B12"], &["E3"]),
            Role("D8", "data"),
            // The subtotal's label starts its own row: 試験 above it is not
            // continued into it.
            Headers("C8", &["C3", "C4", "A8"]),
        ],
        &|s| {
            s.merge("C3:D3", "費用", HEAD);
            s.merge("E3:F3", "進捗", HEAD);
            s.rows(
                "A4",
                &[&["部門", "工程", "予定", "実績", "予定", "実績"]],
                HEAD,
            );
            s.merge("A5:A7", "開発", BODY);
            s.rows(
                "B5",
                &[
                    &["設計", "20", "18", "100", "90"],
                    &["実装", "35", "40", "100", "80"],
                    &["試験", "12", "14", "100", "70"],
                ],
                BODY,
            );
            s.rows("A8", &[&["開発小計", "", "67", "72", "", ""]], BOLD);
            s.rows(
                "A10",
                &[&["部門", "工程", "予定", "実績", "予定", "実績"]],
                HEAD,
            );
            s.merge("A11:A13", "運用", BODY);
            s.rows(
                "B11",
                &[
                    &["監視", "8", "7", "100", "95"],
                    &["保守", "15", "18", "100", "85"],
                    &["改善", "10", "9", "100", "90"],
                ],
                BODY,
            );
        },
    );
    add(
        "B19",
        "Excelテーブルの境界に接する注記と集計",
        Reads,
        vec![
            Table("A4:D8"),
            Outside("E6"),
            Outside("A9"),
            Headers("D6", &["D4", "A6"]),
        ],
        &|s| {
            s.put("A3", "品目別の売上", BOLD_BARE);
            s.grid("A4", &ITEM_HEAD, &ITEMS);
            s.table = Some("A4:D8");
            s.put("E5", "※速報値", BARE);
            s.put("E6", "※税抜", BARE);
            s.put("A9", "合計", BOLD);
            s.put("D9", "13200", BOLD);
        },
    );
    add(
        "B20",
        "明細の縞模様が見出しと同じ色",
        Reads,
        vec![
            Table("A3:C7"),
            Role("B3", "column_header"),
            Headers("B6", &["B3", "A6"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["品名", "単価", "数量"],
                &[
                    &["りんご", "120", "30"],
                    &["みかん", "80", "50"],
                    &["ぶどう", "300", "12"],
                    &["もも", "250", "8"],
                ],
            );
            s.look("A6:C6", |l| Look {
                fill: Some(PALE),
                ..l
            });
        },
    );
    add(
        "B21",
        "空白帯を挟む連番の続表",
        Reads,
        vec![Table("A3:C9"), Headers("B9", &["B3", "A9"])],
        &|s| {
            s.rows("A3", &[&["項番", "条件", "結果"]], HEAD);
            s.rows(
                "A4",
                &[
                    &["TC-510", "在庫あり", "成功"],
                    &["TC-511", "在庫なし", "保留"],
                ],
                BODY,
            );
            s.rows(
                "A8",
                &[&["TC-512", "取消済み", "維持"], &["TC-513", "再送", "拒否"]],
                BODY,
            );
        },
    );
    add(
        "B22",
        "空行を挟み見出しを再掲して番号が再開始する表",
        Reads,
        vec![
            Table("A3:C10"),
            Role("A8", "column_header"),
            Headers("B9", &["B8", "A9"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["項番", "条件", "結果"],
                &[
                    &["TC-510", "在庫あり", "成功"],
                    &["TC-511", "在庫なし", "保留"],
                ],
            );
            s.grid(
                "A8",
                &["項番", "条件", "結果"],
                &[&["TC-510", "取消済み", "維持"], &["TC-511", "再送", "拒否"]],
            );
        },
    );
    add(
        "B23",
        "連番だが表題と列の意味が異なる二表",
        Reads,
        vec![Table("A3:C6"), Table("A9:C12")],
        &|s| {
            s.merge("A3:C3", "事前確認", BOLD_BARE);
            s.grid(
                "A4",
                &["項番", "条件", "判定"],
                &[
                    &["TC-510", "在庫あり", "可"],
                    &["TC-511", "在庫なし", "不可"],
                ],
            );
            s.merge("A9:C9", "事後記録", BOLD_BARE);
            s.grid(
                "A10",
                &["項番", "担当", "実施日"],
                &[&["TC-512", "佐藤", "10/1"], &["TC-513", "田中", "10/2"]],
            );
        },
    );
    add(
        "B24",
        "見出しがない連番の明細",
        Reads,
        vec![
            Table("A3:C5"),
            Role("A3", "row_header"),
            Role("B3", "data"),
            Headers("B3", &["A3"]),
        ],
        &|s| {
            s.rows(
                "A3",
                &[
                    &["TC-510", "在庫あり", "成功"],
                    &["TC-511", "在庫なし", "保留"],
                    &["TC-512", "取消済み", "維持"],
                ],
                BODY,
            );
        },
    );
    add(
        "B25",
        "連番と列名が同じでも表題が異なる二表",
        Reads,
        vec![Table("A3:C6"), Table("A9:C12")],
        &|s| {
            s.merge("A3:C3", "受入試験", BOLD_BARE);
            s.grid(
                "A4",
                &["項番", "条件", "判定"],
                &[
                    &["TC-510", "在庫あり", "可"],
                    &["TC-511", "在庫なし", "不可"],
                ],
            );
            s.merge("A9:C9", "出荷試験", BOLD_BARE);
            s.grid(
                "A10",
                &["項番", "条件", "判定"],
                &[&["TC-512", "取消済み", "可"], &["TC-513", "再送", "不可"]],
            );
        },
    );
    add(
        "B26",
        "桁あふれする番号でも表を読める",
        Reads,
        vec![Table("A3:C5"), Role("A3", "row_header")],
        &|s| {
            s.rows(
                "A3",
                &[
                    &["TC-18446744073709551615", "在庫あり", "成功"],
                    &["TC-00000000000000000000", "在庫なし", "保留"],
                    &["TC-00000000000000000001", "取消済み", "維持"],
                ],
                BODY,
            );
        },
    );

    add(
        "B27",
        "罫線を引いた空欄が多い定義表",
        Reads,
        vec![
            Table("A3:G8"),
            Headers("D6", &["D3", "A6"]),
            Headers("F5", &["F3", "A5"]),
        ],
        &|s| {
            s.rows(
                "A3",
                &[&[
                    "論理名",
                    "データ型",
                    "PK",
                    "参照テーブル",
                    "参照カラム",
                    "初期値",
                    "備考",
                ]],
                HEAD,
            );
            let rows: [[&str; 7]; 5] = [
                ["受注番号", "VARCHAR2", "1", "", "", "", "採番する"],
                ["受注日", "DATE", "", "", "", "SYSDATE", ""],
                ["顧客コード", "CHAR", "", "M_KOKYAKU", "KOKYAKU_CD", "", ""],
                ["受注区分", "CHAR", "", "M_KUBUN", "KUBUN_CD", "'1'", ""],
                ["備考", "NVARCHAR2", "", "", "", "", ""],
            ];
            for (r, row) in rows.iter().enumerate() {
                for (c, value) in row.iter().enumerate() {
                    let address = format!("{}{}", column_name(c as u32 + 1), r + 4);
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.put(&address, value, BODY);
                    }
                }
            }
        },
    );
    add(
        "B28",
        "空の押印枠を挟む押印欄",
        Reads,
        vec![
            Table("A3:C8"),
            HeadersAllowed("B7", &["B3"], &["A7"]),
            HeadersAllowed("C8", &["C3"], &["A8"]),
        ],
        &|s| {
            s.rows("A3", &[&["承認", "審査", "作成"]], HEAD);
            for column in ["A", "B", "C"] {
                s.merge(&format!("{column}4:{column}6"), "", BODY);
            }
            s.rows(
                "A7",
                &[&["鈴木", "佐藤", "山田"], &["10/01", "09/30", "09/28"]],
                BODY,
            );
        },
    );

    // C. What a value means beyond its text.
    add(
        "C01",
        "取り消し線で消した行",
        Reads,
        vec![Table("A3:D7"), Fact("A5 に取り消し線がある")],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.look("A5:D5", |l| Look { strike: true, ..l });
        },
    );
    add(
        "C02",
        "セルの色で意味を示す",
        Limit("塗りつぶしは書式の番号で区別できるが、色そのものは抽出しない"),
        vec![
            Fact("C5 と C6 の塗りつぶしを区別できる"),
            Fact("C5 の色が黄色と分かる"),
        ],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.look("C5", |l| Look {
                fill: Some(YELLOW),
                ..l
            });
            s.look("C6", |l| Look {
                fill: Some(RED),
                ..l
            });
        },
    );
    add(
        "C03",
        "表示形式で見た目が変わる値",
        Limit("値と表示形式を別々に抽出し、表示どおりの文字列は作らない"),
        vec![Fact("B3 が「令和8年9月1日」と表示されると分かる")],
        &|s| {
            for (row, (label, value, code)) in [
                ("発行日", "46266", r#"[$-ja-JP]ggge"年"m"月"d"日""#),
                ("達成率", "0.125", "0.0%"),
                ("顧客コード", "42", "00000"),
                ("工数", "3.5", r#"0.0"人日""#),
                ("差額", "-1200", r##"#,##0;"▲"#,##0"##),
            ]
            .into_iter()
            .enumerate()
            {
                s.put(&format!("A{}", row + 3), label, FILLED);
                s.put(
                    &format!("B{}", row + 3),
                    value,
                    Look {
                        format: Some(code),
                        ..BODY
                    },
                );
            }
        },
    );
    add(
        "C04",
        "非表示の行・列",
        Reads,
        vec![Fact("5 行目と D 列が非表示と分かる")],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.hidden_rows.push(5);
            s.hidden_columns.push(4);
        },
    );
    add(
        "C05",
        "見えない文字",
        Reads,
        vec![Fact("B7 が白文字で見えないと分かる")],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.look("B7", |l| Look {
                color: Some("FFFFFFFF"),
                ..l
            });
            s.look("C7", |l| Look {
                format: Some(";;;"),
                ..l
            });
        },
    );
    add(
        "C06",
        "セル内に書いた表",
        Limit("1 つのセルの中の文字の並びは、表として分解しない"),
        vec![Fact("表の候補がある")],
        &|s| {
            s.merge(
                "A3:D6",
                "品名　　　単価　　数量\nりんご　　120　　 30\nみかん　　 80　　 50",
                BODY,
            );
        },
    );
    add(
        "C07",
        "メモ（コメント）の補足",
        Reads,
        vec![Fact("メモの文字を取得")],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.note = Some(("D5", "この金額は暫定。9/15に確定する。"));
        },
    );
    add(
        "C08",
        "エラー値",
        Reads,
        vec![Fact("B4 がエラーと分かる")],
        &|s| {
            s.grid("A3", &["品名", "単価"], &[&["りんご", ""], &["みかん", ""]]);
            s.set("B4", Body::Error("#N/A".into()), BODY);
            s.set("B5", Body::Error("#DIV/0!".into()), BODY);
        },
    );
    add(
        "C09",
        "1桁ずつのマス目",
        Limit("1 セル 1 桁のマス目を 1 つの値にまとめるには、帳票の意味を読む必要がある"),
        vec![Fact("金額 123450 が 1 つの値として得られる")],
        &|s| {
            for (row, (label, digits)) in [("金額", "123450"), ("口座番号", "004712")]
                .into_iter()
                .enumerate()
            {
                s.put(&format!("A{}", row + 3), label, FILLED);
                for (column, digit) in digits.chars().enumerate() {
                    let address = format!("{}{}", column_name(column as u32 + 2), row + 3);
                    s.put(&address, &digit.to_string(), BODY);
                }
            }
        },
    );
    add(
        "C10",
        "字下げで示す階層",
        Reads,
        vec![
            Headers("B4", &["B3", "A4"]),
            Headers("B5", &["B3", "A4", "A5"]),
            Headers("B8", &["B3", "A7", "A8"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["科目", "金額"],
                &[
                    &["売上高", "5000"],
                    &["　製品売上", "3800"],
                    &["　サービス売上", "1200"],
                    &["売上原価", "3100"],
                    &["　材料費", "1900"],
                    &["　労務費", "1200"],
                ],
            );
        },
    );
    add(
        "C11",
        "ふりがな付きの文字",
        Reads,
        vec![Fact("B3 の値が「東京都」")],
        &|s| {
            s.put("A3", "所在地", FILLED);
            s.set(
                "B3",
                Body::Phonetic("東京都".into(), "トウキョウト".into()),
                BODY,
            );
        },
    );
    add(
        "C12",
        "計算結果が保存されていない数式",
        Limit("数式を再計算しないので、保存された計算結果がないと値を得られない"),
        vec![Fact("B6 の値が 100")],
        &|s| {
            s.grid(
                "A3",
                &["品名", "数量"],
                &[&["りんご", "30"], &["みかん", "70"]],
            );
            s.put("A6", "合計", BOLD);
            s.set("B6", Body::Formula("SUM(B4:B5)".into()), BOLD);
        },
    );

    // D. Shapes and controls.
    add(
        "D01",
        "コネクタでつないだフロー",
        Reads,
        vec![Fact("接続先が分かるコネクタが 2 本")],
        &|s| s.drawing = flow(true),
    );
    add(
        "D02",
        "つないでいない矢印線",
        Limit(
            "抽出結果の接続は原本が記録したものだけで、つないでいない線の行き先は本文の diagram が位置から推定して注記する",
        ),
        vec![Fact("接続先が分かるコネクタが 2 本")],
        &|s| s.drawing = flow(false),
    );
    add(
        "D03",
        "丸で囲んだ選択肢",
        Limit("楕円がセルの文字のどの部分を囲むかは、描画した見た目でしか分からない"),
        vec![Fact("選ばれた選択肢が分かる")],
        &|s| {
            s.put("A3", "事故歴", FILLED);
            s.put("B3", "有　・　無", BODY);
            s.drawing = anchor("B3:B3", &shape(2, "ellipse", ""));
        },
    );
    add(
        "D04",
        "テキストボックスで作った表",
        Limit("図形の並びを表として解釈しない"),
        vec![Fact("図形の文字「りんご」を取得"), Fact("表の候補がある")],
        &|s| {
            s.drawing = [["品名", "単価"], ["りんご", "120"]]
                .iter()
                .enumerate()
                .flat_map(|(r, row)| {
                    row.iter().enumerate().map(move |(c, text)| {
                        let cell = format!("{}{}", column_name(c as u32 + 2), r * 2 + 3);
                        anchor(&cell, &shape((r * 2 + c + 2) as u32, "rect", text))
                    })
                })
                .collect();
        },
    );
    add(
        "D05",
        "SmartArt",
        Reads,
        vec![Fact("SmartArt の文字「企画」「設計」「開発」を取得")],
        &|s| {
            s.diagram = vec!["企画", "設計", "開発"];
            s.drawing = anchor(
                "B3:G12",
                &format!(
                    r#"<xdr:graphicFrame macro=""><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="図表 1"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></xdr:xfrm><a:graphic><a:graphicData uri="{DIAGRAM}"><dgm:relIds xmlns:dgm="{DIAGRAM}" xmlns:r="{REL}" r:dm="dm"/></a:graphicData></a:graphic></xdr:graphicFrame>"#
                ),
            );
        },
    );
    add(
        "D06",
        "グループ化した図形",
        Reads,
        vec![Fact("グループ内のコネクタの接続先が分かる")],
        &|s| {
            s.drawing = anchor(
                "B3:F4",
                &format!(
                    r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="9" name="Group 9"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr/>{}{}{}</xdr:grpSp>"#,
                    shape(2, "roundRect", "申請"),
                    shape(3, "roundRect", "承認"),
                    connector(4, "straightConnector1", Some((2, 3)))
                ),
            );
        },
    );
    add(
        "D07",
        "線の図形で消した行",
        Limit("表の上に引いた線が取り消しを意味するかは、位置から推測しない"),
        vec![Table("A3:D7"), Fact("5 行目の取り消しが分かる")],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.drawing = anchor("A5:D5", &connector(2, "line", None));
        },
    );
    add(
        "D08",
        "チェックボックス",
        Reads,
        vec![Fact("チェックボックスのオン・オフが分かる")],
        &|s| {
            s.check_box(1025, true, None);
            s.check_box(1026, false, None);
            s.drawing = [
                anchor("B3:C3", &shape(1025, "rect", "承認済み")),
                anchor("B4:C4", &shape(1026, "rect", "要再確認")),
            ]
            .concat();
        },
    );
    add(
        "D09",
        "分岐する明示的コネクタと交差する未接続線",
        Reads,
        vec![Fact("分岐の接続先を区別できる")],
        &|s| {
            s.drawing = [
                anchor("B3:C4", &shape(2, "diamond", "審査")),
                anchor("F2:G3", &shape(3, "roundRect", "承認")),
                anchor("F5:G6", &shape(4, "roundRect", "差戻し")),
                anchor("D3:E3", &connector(5, "straightConnector1", Some((2, 3)))),
                anchor("D5:E5", &connector(6, "straightConnector1", Some((2, 4)))),
                anchor("C2:F6", &connector(7, "line", None)),
            ]
            .concat();
        },
    );

    // E. Size.
    add(
        "E01",
        "大きな表",
        Reads,
        vec![
            Table("A3:BH403"),
            Role("B3", "column_header"),
            Headers("C200", &["C3", "A200"]),
        ],
        &|s| {
            for column in 1..=60 {
                let name = column_name(column);
                s.put(&format!("{name}3"), &format!("項目{column:02}"), BOLD);
                for row in 4..=403 {
                    let value = if column == 1 {
                        format!("K{row:04}")
                    } else {
                        (row * 60 + column).to_string()
                    };
                    s.put(&format!("{name}{row}"), &value, BODY);
                }
            }
        },
    );

    // F. Layouts for which more than one human table boundary is defensible.
    add(
        "F01",
        "空白を挟み同じ見出しと連番が続く二領域",
        Ambiguous("1つの続表とも、同形式の独立した二表とも読める"),
        vec![
            Present("A3"),
            Present("C10"),
            Role("A3", "column_header"),
            Role("A8", "column_header"),
            HeadersAllowed("B9", &["B8", "A9"], &["B3"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["項番", "条件", "判定"],
                &[
                    &["TC-510", "在庫あり", "可"],
                    &["TC-511", "在庫なし", "不可"],
                ],
            );
            s.grid(
                "A8",
                &["項番", "条件", "判定"],
                &[&["TC-512", "取消済み", "可"], &["TC-513", "再送", "不可"]],
            );
        },
    );
    add(
        "F02",
        "同じ見出しだが番号が再開始する二領域",
        // The repeated header goes on with the same table, numbered anew.
        Reads,
        vec![
            Table("A3:C9"),
            Role("A3", "column_header"),
            Role("A7", "column_header"),
            Headers("B8", &["B7", "A8"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["項番", "条件", "判定"],
                &[
                    &["TC-510", "在庫あり", "可"],
                    &["TC-511", "在庫なし", "不可"],
                ],
            );
            s.grid(
                "A7",
                &["項番", "条件", "判定"],
                &[&["TC-510", "取消済み", "可"], &["TC-511", "再送", "不可"]],
            );
        },
    );
    add(
        "F03",
        "番号付きの本文か二列表か",
        Ambiguous("手順の箇条書きとも、番号と操作の表とも読める"),
        vec![Present("A3"), Present("B5")],
        &|s| {
            s.rows(
                "A3",
                &[
                    &["1.", "入力値を確認してから登録する"],
                    &["2.", "結果を照合して担当者へ連絡する"],
                    &["3.", "履歴を保存して処理を完了する"],
                ],
                BARE,
            );
        },
    );
    add(
        "F04",
        "申請欄は表かフォームか",
        Ambiguous("枠内のラベルと値を表とも入力フォームとも読める"),
        vec![Present("A3"), Present("B5")],
        &|s| {
            for (row, label, value) in [
                (3, "申請者", "佐藤"),
                (4, "承認者", "田中"),
                (5, "日付", "10/1"),
            ] {
                s.put(&format!("A{row}"), label, FILLED);
                s.put(&format!("B{row}"), value, BODY);
            }
        },
    );
    add(
        "F05",
        "片側だけ下に伸びる隣接領域",
        Ambiguous("一つの疎な四列表とも、二つの隣接表とも読める"),
        vec![Present("A3"), Present("D8"), Role("A3", "column_header")],
        &|s| {
            s.grid(
                "A3",
                &["分類", "値"],
                &[&["東", "10"], &["西", "20"], &["南", "30"]],
            );
            s.grid(
                "C3",
                &["項目", "値"],
                &[
                    &["りんご", "1"],
                    &["みかん", "2"],
                    &["ぶどう", "3"],
                    &["もも", "4"],
                    &["なし", "5"],
                ],
            );
        },
    );
    add(
        "F06",
        "外側の表の明細欄に小表がある",
        Reads,
        vec![
            Table("B5:D7"),
            Nested("B5:D7", "A3", &["A5"]),
            Present("A3"),
            Present("A5"),
            Present("B5"),
            Present("D7"),
            Present("A9"),
            Present("B9"),
        ],
        &|s| {
            s.merge("A3:D3", "発注条件", HEAD);
            s.put("A4", "発注先", FILLED);
            s.merge("B4:D4", "東都商事", BODY);
            s.merge("A5:A7", "価格内訳", FILLED);
            s.grid(
                "B5",
                &["品目", "単価", "数量"],
                &[&["部品A", "120", "2"], &["部品B", "80", "3"]],
            );
            s.put("A9", "合計", FILLED);
            s.merge("B9:D9", "480", BODY);
        },
    );
    // N. Tables written inside the records of another table.
    add(
        "N01",
        "明細欄に項目ごとの子表がある項目定義",
        Reads,
        vec![
            Nested("D4:F7", "A3", &["D3", "A4", "B4", "C4"]),
            Nested("D8:F10", "A3", &["D3", "A8", "B8", "C8"]),
            Headers("F5", &["F4", "D5"]),
            Role("D11", "data"),
            HeadersAllowed("D11", &["D3"], &["A11", "B11"]),
        ],
        &|s| {
            s.rows("A3", &[&["No", "項目名", "型"]], HEAD);
            s.merge("D3:F3", "入力チェック", HEAD);
            // First row, No, name, type and the item's checks.
            type Item = (u32, &'static str, &'static str, &'static str, Rows);
            let checks: [Item; 2] = [
                (
                    4,
                    "1",
                    "顧客コード",
                    "文字列(8)",
                    &[
                        &["必須", "未入力", "E001 顧客コードを入力してください"],
                        &["桁数", "8桁以外", "E002 顧客コードは8桁で入力してください"],
                        &["存在", "顧客マスタに無い", "E003 顧客が登録されていません"],
                    ],
                ),
                (
                    8,
                    "2",
                    "受注日",
                    "日付",
                    &[
                        &["必須", "未入力", "E011 受注日を入力してください"],
                        &["範囲", "当日より前", "E012 受注日に過去日は指定できません"],
                    ],
                ),
            ];
            for (top, no, name, kind, rows) in checks {
                let bottom = top + rows.len() as u32;
                s.merge(&format!("A{top}:A{bottom}"), no, BODY);
                s.merge(&format!("B{top}:B{bottom}"), name, BODY);
                s.merge(&format!("C{top}:C{bottom}"), kind, BODY);
                s.grid(
                    &format!("D{top}"),
                    &["チェック種別", "条件", "エラーメッセージ"],
                    rows,
                );
            }
            s.rows("A11", &[&["3", "備考", "文字列(200)"]], BODY);
            s.merge("D11:F11", "チェックなし", BODY);
        },
    );
    add(
        "N02",
        "子表の明細欄にさらに孫表がある3階層の定義",
        Reads,
        vec![
            Nested("D4:H13", "A3", &["D3", "A4", "B4", "C4"]),
            Nested("F7:H10", "D4", &["F4", "D6", "E6"]),
            Nested("F11:H13", "D4", &["F4", "D11", "E11"]),
            Role("F6", "data"),
            Headers("D14", &["D3", "A14"]),
        ],
        &|s| {
            s.rows("A3", &[&["パラメータ", "型", "必須"]], HEAD);
            s.merge("D3:H3", "内容", HEAD);
            s.merge("A4:A13", "order", BODY);
            s.merge("B4:B13", "object", BODY);
            s.merge("C4:C13", "○", BODY);
            s.rows("D4", &[&["子項目", "型"]], HEAD);
            s.merge("F4:H4", "内容", HEAD);
            s.rows("D5", &[&["customer_id", "string"]], BODY);
            s.merge("F5:H5", "顧客ID", BODY);
            s.merge("D6:D10", "lines", BODY);
            s.merge("E6:E10", "array", BODY);
            s.merge("F6:H6", "受注明細の配列。要素は次の通り。", BODY);
            s.grid(
                "F7",
                &["孫項目", "型", "内容"],
                &[
                    &["item_code", "string", "商品コード（英数10桁）"],
                    &["quantity", "integer", "数量 1〜999"],
                    &["unit_price", "decimal", "単価（税抜）"],
                ],
            );
            s.merge("D11:D13", "delivery", BODY);
            s.merge("E11:E13", "object", BODY);
            s.grid(
                "F11",
                &["孫項目", "型", "内容"],
                &[
                    &["zip", "string", "郵便番号（ハイフンなし7桁）"],
                    &["address", "string", "配送先住所"],
                ],
            );
            s.rows("A14", &[&["mode", "string", "○"]], BODY);
            s.merge("D14:H14", "処理モード。register または validate", BODY);
            s.rows("A15", &[&["trace_id", "string", "－"]], BODY);
            s.merge("D15:H15", "呼び出し元の追跡ID", BODY);
        },
    );
    add(
        "N03",
        "外側と子表の両方に結合した見出しがある定義",
        Reads,
        vec![
            Nested("C5:E10", "A4", &["C4", "A5", "B5"]),
            Nested("C11:E15", "A4", &["C4", "A5", "B11"]),
            Role("C6", "column_header"),
            Role("E7", "data"),
            HeadersAllowed("E7", &["E5"], &["C7", "D7"]),
            HeadersAllowed("C16", &["C4"], &["A16", "B16"]),
        ],
        &|s| {
            s.merge("A3:E3", "ステータス定義", HEAD);
            s.rows("A4", &[&["区分", "項目"]], HEAD);
            s.merge("C4:E4", "定義", HEAD);
            let statuses: [(u32, &str, &[&[&str]]); 2] = [
                (
                    5,
                    "受注ステータス",
                    &[
                        &["10", "受付", "20 引当済, 90 取消"],
                        &["20", "引当済", "30 出荷済, 90 取消"],
                        &["30", "出荷済", "なし"],
                        &["90", "取消", "なし"],
                    ],
                ),
                (
                    11,
                    "出荷ステータス",
                    &[
                        &["S1", "出荷指示", "S2 ピッキング中"],
                        &["S2", "ピッキング中", "S3 出荷完了"],
                        &["S3", "出荷完了", "なし"],
                    ],
                ),
            ];
            for (top, name, rows) in statuses {
                let bottom = top + 1 + rows.len() as u32;
                s.merge(&format!("B{top}:B{bottom}"), name, BODY);
                s.merge(&format!("C{top}:D{top}"), "コード値", HEAD);
                s.merge(
                    &format!("E{top}:E{}", top + 1),
                    "遷移可能な次ステータス",
                    HEAD,
                );
                s.rows(&format!("C{}", top + 1), &[&["コード", "名称"]], HEAD);
                s.rows(&format!("C{}", top + 2), rows, BODY);
            }
            s.merge("A5:A15", "受注系", BODY);
            s.rows("A16", &[&["共通", "削除フラグ"]], BODY);
            s.merge("C16:E16", "0 有効 / 1 削除", BODY);
        },
    );
    add(
        "N04",
        "1つの明細欄に説明文と子表が交互に並ぶ",
        Reads,
        vec![
            Nested("B5:D8", "A3", &["B3", "A4"]),
            Nested("B10:D12", "A3", &["B3", "A4"]),
            Role("B9", "data"),
            HeadersAllowed("B9", &["B3"], &["A4"]),
            HeadersAllowed("B14", &["B3"], &["A14"]),
        ],
        &|s| {
            s.put("A3", "帳票項目", HEAD);
            s.merge("B3:D3", "編集仕様", HEAD);
            s.merge("A4:A13", "合計金額", BODY);
            s.merge("B4:D4", "金額は符号に応じて次の形式で編集する。", BODY);
            s.put("B5", "条件", HEAD);
            s.merge("C5:D5", "編集形式", HEAD);
            for (row, (condition, format)) in
                [("正の値", "#,##0"), ("負の値", "▲#,##0"), ("ゼロ", "空欄")]
                    .into_iter()
                    .enumerate()
            {
                s.put(&format!("B{}", row + 6), condition, BODY);
                s.merge(&format!("C{0}:D{0}", row + 6), format, BODY);
            }
            s.merge("B9:D9", "端数処理は通貨ごとに次の通りとする。", BODY);
            s.put("B10", "通貨", HEAD);
            s.merge("C10:D10", "端数処理", HEAD);
            for (row, (currency, rounding)) in [("JPY", "切り捨て"), ("USD", "四捨五入（小数2桁）")]
                .into_iter()
                .enumerate()
            {
                s.put(&format!("B{}", row + 11), currency, BODY);
                s.merge(&format!("C{0}:D{0}", row + 11), rounding, BODY);
            }
            s.merge("B13:D13", "※ 外貨は円換算後の金額を編集する。", BODY);
            s.put("A14", "発行日", BODY);
            s.merge("B14:D14", "YYYY年MM月DD日（和暦は使用しない）", BODY);
        },
    );
    add(
        "N05",
        "左の子表を行の揃わない2つの親レコードが共有する",
        Reads,
        vec![
            Nested("A4:B6", "C3", &["A3", "C4", "D4", "C6", "D6"]),
            Nested("A7:B10", "C3", &["A3", "C7", "D7"]),
            Role("C4", "row_header"),
            Headers("D4", &["D3", "C4"]),
        ],
        &|s| {
            s.merge("A3:B3", "承認ルート", HEAD);
            s.rows("C3", &[&["条件", "承認期限"]], HEAD);
            s.grid("A4", &["段階", "承認者"], &[&["1", "課長"], &["2", "部長"]]);
            s.merge("C4:C5", "100万円未満", BODY);
            s.merge("D4:D5", "3営業日", BODY);
            s.rows("C6", &[&["100万円以上 1,000万円未満", "5営業日"]], BODY);
            s.grid(
                "A7",
                &["段階", "承認者"],
                &[&["1", "課長"], &["2", "部長"], &["3", "担当役員"]],
            );
            s.merge("C7:C10", "1,000万円以上", BODY);
            s.merge("D7:D10", "10営業日", BODY);
        },
    );
    // L. Layouts of old Japanese design documents.
    add(
        "L01",
        "線を引かない罫線書式の見出しの直下にある2段見出しの定義表",
        Reads,
        vec![
            Title("A3"),
            Table("A4:E8"),
            Role("C5", "column_header"),
            Headers("C7", &["C4", "C5", "B7"]),
        ],
        &|s| {
            s.put(
                "A3",
                "■カラム定義",
                Look {
                    sides: Some([false; 4]),
                    ..BOLD_BARE
                },
            );
            s.merge("A4:A5", "No", HEAD);
            s.merge("B4:B5", "項目名", HEAD);
            s.merge("C4:D4", "桁数", HEAD);
            s.rows("C5", &[&["全体", "小数"]], HEAD);
            s.merge("E4:E5", "備考", HEAD);
            let rows = [
                ["1", "受注番号", "10", "", "採番する"],
                ["2", "単価", "9", "2", "税抜"],
                ["3", "数量", "5", "0", "整数"],
            ];
            for (r, row) in rows.iter().enumerate() {
                for (c, value) in row.iter().enumerate() {
                    let address = format!("{}{}", column_name(c as u32 + 1), r + 6);
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.put(&address, value, BODY);
                    }
                }
            }
        },
    );
    add(
        "L02",
        "縦結合した見出しの属性列は行見出しにせず空欄も上を継がない",
        Reads,
        vec![
            Table("A3:G7"),
            Role("C5", "data"),
            Role("E4", "column_header"),
            Headers("E6", &["D3", "E4", "B6"]),
            Headers("G7", &["G3", "B7"]),
        ],
        &|s| {
            s.merge("A3:A4", "No", HEAD);
            s.merge("B3:B4", "インデックス名", HEAD);
            s.merge("C3:C4", "一意", HEAD);
            s.merge("D3:F3", "構成カラム", HEAD);
            s.rows("D4", &[&["1", "2", "3"]], HEAD);
            s.merge("G3:G4", "備考", HEAD);
            let rows = [
                ["1", "PK_ORDER", "○", "ORDER_NO", "", "", "主キー"],
                [
                    "2",
                    "IX_ORDER_01",
                    "",
                    "CUST_CD",
                    "ORDER_DATE",
                    "",
                    "照会用",
                ],
                [
                    "3",
                    "IX_ORDER_02",
                    "",
                    "STATUS",
                    "ORDER_DATE",
                    "CUST_CD",
                    "抽出用",
                ],
            ];
            for (r, row) in rows.iter().enumerate() {
                for (c, value) in row.iter().enumerate() {
                    let address = format!("{}{}", column_name(c as u32 + 1), r + 5);
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.put(&address, value, BODY);
                    }
                }
            }
        },
    );
    add(
        "L03",
        "改ページの後に2段見出しを再掲した定義表",
        Reads,
        vec![
            Table("A3:E10"),
            Role("B7", "column_header"),
            Role("C8", "column_header"),
            Headers("C5", &["C3", "C4", "B5"]),
            Headers("C9", &["C7", "C8", "B9"]),
        ],
        &|s| {
            for top in [3, 7] {
                s.merge(&format!("A{top}:A{}", top + 1), "No", HEAD);
                s.merge(&format!("B{top}:B{}", top + 1), "項目名", HEAD);
                s.merge(&format!("C{top}:D{top}"), "桁数", HEAD);
                s.rows(&format!("C{}", top + 1), &[&["全体", "小数"]], HEAD);
                s.merge(&format!("E{top}:E{}", top + 1), "備考", HEAD);
            }
            s.rows(
                "A5",
                &[
                    &["1", "受注番号", "10", "0", "採番する"],
                    &["2", "受注日", "8", "0", "YYYYMMDD"],
                ],
                BODY,
            );
            s.rows(
                "A9",
                &[
                    &["3", "単価", "9", "2", "税抜"],
                    &["4", "数量", "5", "0", "整数"],
                ],
                BODY,
            );
            s.row_breaks.push(6);
        },
    );
    add(
        "L04",
        "行ごとに区切りが違うラベルと値の帳票",
        Reads,
        vec![
            Role("B4", "row_header"),
            Headers("C4", &["B4", "A4"]),
            Headers("E4", &["D4", "A4"]),
            Headers("E3", &["D3"]),
            Headers("B5", &["A5"]),
        ],
        &|s| {
            s.put("A3", "表領域", FILLED);
            s.merge("B3:C3", "TS_DATA", BODY);
            s.put("D3", "RDBMS", FILLED);
            s.merge("E3:F3", "Oracle", BODY);
            s.put("A4", "想定件数", FILLED);
            s.put("B4", "初期", FILLED);
            s.put("C4", "12000", BODY);
            s.put("D4", "最大", FILLED);
            s.merge("E4:F4", "300000", BODY);
            s.put("A5", "保存期間", FILLED);
            s.merge("B5:C5", "7年", BODY);
            s.put("D5", "削除方式", FILLED);
            s.merge("E5:F5", "論理削除", BODY);
        },
    );
    add(
        "L05",
        "結合せずに右へはみ出す名前で階層を表すフォルダ構成",
        Reads,
        vec![
            Table("A3:I8"),
            Role("D6", "row_header"),
            Headers("I6", &["I3", "D6", "C5", "B4"]),
            Headers("I7", &["I3", "C7", "B4"]),
        ],
        &|s| {
            s.put("A3", "No", HEAD);
            s.merge("B3:G3", "フォルダ構成", HEAD);
            s.rows("H3", &[&["種別", "説明"]], HEAD);
            let tree = [
                (4, 2, "/opt/app", "DIR", "業務アプリ"),
                (5, 3, "bin", "DIR", "実行ファイル"),
                (6, 4, "run.sh", "FILE", "起動シェル"),
                (7, 3, "conf", "DIR", "設定"),
                (8, 4, "app.conf", "FILE", "接続先"),
            ];
            for (k, (row, column, name, kind, note)) in tree.into_iter().enumerate() {
                s.put(&format!("A{row}"), &(k + 1).to_string(), BODY);
                // Lines along the field and at its ends only; the name spills over.
                for c in 2..=7 {
                    let look = Look {
                        sides: Some([c == 2, c == 7, true, true]),
                        ..BODY
                    };
                    let address = format!("{}{row}", column_name(c));
                    if c == column {
                        s.put(&address, name, look);
                    } else {
                        s.set(&address, Body::Blank, look);
                    }
                }
                s.rows(&format!("H{row}"), &[&[kind, note]], BODY);
            }
        },
    );
    add(
        "L06",
        "表の左の欄外に書いた改版マーク",
        Reads,
        vec![
            Table("C3:F7"),
            Outside("A5"),
            Outside("A7"),
            HeadersAllowed("F5", &["F3"], &["D5"]),
        ],
        &|s| {
            s.grid(
                "C3",
                &["No", "項目", "桁", "説明"],
                &[
                    &["1", "受注番号", "10", "採番する"],
                    &["2", "受注日", "8", "西暦"],
                    &["3", "単価", "9", "税抜"],
                    &["4", "数量", "5", "1以上"],
                ],
            );
            s.merge("A5:B5", "△1.2", BARE);
            s.merge("A7:B7", "▲1.3", BARE);
        },
    );
    add(
        "L07",
        "見出し行と行見出しの列が同じ塗りの横持ちの表",
        Reads,
        vec![
            Role("C3", "column_header"),
            Role("B5", "row_header"),
            Headers("D5", &["D3", "B5", "A4"]),
            Headers("C6", &["C3", "B6", "A6"]),
        ],
        &|s| {
            s.merge("A3:B3", "項目", FILLED);
            s.rows("C3", &[&["R001", "R002"]], FILLED);
            s.merge("A4:A5", "用紙", FILLED);
            s.put("B4", "サイズ", FILLED);
            s.rows("C4", &[&["A4", "A3"]], BODY);
            s.put("B5", "向き", FILLED);
            s.rows("C5", &[&["縦", "横"]], BODY);
            s.put("A6", "出力", FILLED);
            s.put("B6", "部数", FILLED);
            s.rows("C6", &[&["1", "2"]], BODY);
        },
    );
    const NET: Look = Look {
        bold: true,
        fill: Some("FF333399"),
        color: Some("FFFFFFFF"),
        ..BODY
    };
    const JOB: Look = Look {
        bold: true,
        fill: Some("FFCCCCFF"),
        ..BODY
    };
    add(
        "L08",
        "2段の区分行の下に明細がある一覧",
        Reads,
        vec![
            Table("A3:C13"),
            Role("A5", "row_header"),
            Headers("A5", &["A4"]),
            Headers("C7", &["C3", "A5", "A4"]),
            Headers("C10", &["C3", "A8", "A4"]),
            Headers("C13", &["C3", "A12", "A11"]),
        ],
        &|s| {
            s.rows("A3", &[&["No", "ステップ", "プログラム"]], HEAD);
            s.merge("A4:C4", "JN_DAILY　日次", NET);
            s.merge("A5:C5", "J010　受注締め", JOB);
            s.rows(
                "A6",
                &[&["1", "S010", "PGM010"], &["2", "S020", "PGM020"]],
                BODY,
            );
            s.merge("A8:C8", "J020　出荷指示", JOB);
            s.rows(
                "A9",
                &[&["3", "S010", "PGM110"], &["4", "S020", "PGM120"]],
                BODY,
            );
            s.merge("A11:C11", "JN_MONTHLY　月次", NET);
            s.merge("A12:C12", "J110　月次締め", JOB);
            s.rows("A13", &[&["5", "S010", "PGM510"]], BODY);
        },
    );
    add(
        "L09",
        "セルの字下げ書式で示す階層",
        Reads,
        vec![
            Role("B6", "row_header"),
            HeadersAllowed("C6", &["C3", "B6", "B5", "B4"], &["A6"]),
            HeadersAllowed("C8", &["C3", "B8", "B7"], &["A8"]),
        ],
        &|s| {
            s.rows("A3", &[&["項番", "納品物名", "部数"]], HEAD);
            let items = [
                ("1", 0, "設計書", "－"),
                ("1.1", 1, "基本設計書", "1"),
                ("1.1.1", 2, "画面設計書", "1"),
                ("2", 0, "プログラム", "－"),
                ("2.1", 1, "ソースコード", "2"),
            ];
            for (k, (number, indent, name, count)) in items.into_iter().enumerate() {
                let row = k + 4;
                s.set(&format!("A{row}"), Body::Text(number.into()), BODY);
                s.put(&format!("B{row}"), name, Look { indent, ..BODY });
                s.put(&format!("C{row}"), count, BODY);
            }
        },
    );
    add(
        "L10",
        "表の上の1行の帳票枠",
        Reads,
        vec![
            Headers("B3", &["A3"]),
            Headers("D3", &["C3"]),
            Headers("F3", &["E3"]),
            Table("A5:C8"),
        ],
        &|s| {
            for (k, value) in [
                "システム",
                "販売管理",
                "作成者",
                "山田",
                "作成日",
                "2026/10/01",
            ]
            .into_iter()
            .enumerate()
            {
                let address = format!("{}3", column_name(k as u32 + 1));
                let look = if k % 2 == 0 { FILLED } else { BODY };
                s.set(&address, Body::Text(value.into()), look);
            }
            s.grid(
                "A5",
                &["品名", "単価", "数量"],
                &[
                    &["りんご", "120", "30"],
                    &["みかん", "80", "50"],
                    &["ぶどう", "300", "12"],
                ],
            );
        },
    );
    add(
        "L11",
        "レベル番号と段違いの項目名で示すレコードレイアウト",
        Reads,
        vec![
            Role("B7", "data"),
            Role("E7", "row_header"),
            Headers("H7", &["G3", "H4", "E7", "D6", "C5"]),
            Headers("H8", &["G3", "H4", "D8", "C5"]),
        ],
        &|s| {
            s.merge("A3:A4", "No", HEAD);
            s.merge("B3:B4", "レベル", HEAD);
            s.merge("C3:F4", "項目名", HEAD);
            s.merge("G3:H3", "位置", HEAD);
            s.rows("G4", &[&["開始", "桁数"]], HEAD);
            let items = [
                ("01", 3, "CUST-REC", "1", "30"),
                ("05", 4, "CUST-KEY", "1", "10"),
                ("10", 5, "CUST-NO", "1", "10"),
                ("05", 4, "CUST-NAME", "11", "20"),
                ("10", 5, "NAME-KANA", "11", "20"),
            ];
            for (k, (level, column, name, start, length)) in items.into_iter().enumerate() {
                let row = k + 5;
                s.put(&format!("A{row}"), &(k + 1).to_string(), BODY);
                s.set(&format!("B{row}"), Body::Text(level.into()), BODY);
                for c in 3..column {
                    let look = Look {
                        sides: Some([c == 3, false, true, true]),
                        ..BODY
                    };
                    s.set(&format!("{}{row}", column_name(c)), Body::Blank, look);
                }
                s.merge(&format!("{}{row}:F{row}", column_name(column)), name, BODY);
                s.rows(&format!("G{row}"), &[&[start, length]], BODY);
            }
        },
    );
    add(
        "L12",
        "列のまとまりごとに色を変えた2段見出しの対応表",
        Reads,
        vec![
            Table("A3:E7"),
            Role("D3", "column_header"),
            Role("E4", "column_header"),
            Headers("E6", &["D3", "E4"]),
        ],
        &|s| {
            // Headings shaded without bold, each group of columns in its own color.
            let head = Look {
                bold: false,
                ..HEAD
            };
            s.merge("A3:A4", "No", head);
            s.merge(
                "B3:C3",
                "移行元",
                Look {
                    fill: Some(RED),
                    ..head
                },
            );
            s.merge(
                "D3:E3",
                "移行先",
                Look {
                    fill: Some(YELLOW),
                    ..head
                },
            );
            s.rows("B4", &[&["項目名", "桁", "カラム", "桁"]], head);
            s.rows(
                "A5",
                &[
                    &["1", "品目CD", "10", "HINMOKU_CD", "20"],
                    &["2", "品目名", "40", "HINMOKU_NM", "40"],
                    &["3", "単価", "9", "TANKA", "11"],
                ],
                BODY,
            );
        },
    );
    add(
        "L13",
        "1行のテーブル情報の直下に密着した2段見出しの定義表",
        Reads,
        vec![
            Table("A3:D3"),
            Table("A4:D8"),
            Headers("D3", &["C3"]),
            Role("C5", "column_header"),
            Headers("C7", &["C4", "C5", "B7"]),
        ],
        &|s| {
            s.put("A3", "テーブル名", FILLED);
            s.put("B3", "品目マスタ", BODY);
            s.put("C3", "物理名", FILLED);
            s.put("D3", "M_HINMOKU", BODY);
            s.merge("A4:A5", "No", HEAD);
            s.merge("B4:B5", "論理名", HEAD);
            s.merge("C4:D4", "桁数", HEAD);
            s.rows("C5", &[&["全体", "小数"]], HEAD);
            s.rows(
                "A6",
                &[
                    &["1", "品目コード", "20", "0"],
                    &["2", "標準単価", "11", "2"],
                    &["3", "歩留率", "5", "2"],
                ],
                BODY,
            );
        },
    );
    add(
        "L14",
        "IDと名前で区別できる行の、値が重ならない説明の列は属性",
        Reads,
        vec![
            Table("A3:F7"),
            Role("C5", "row_header"),
            Role("D5", "data"),
            Headers("E6", &["E3", "E4", "B6", "C6"]),
            Headers("D7", &["D3", "B7", "C7"]),
        ],
        &|s| {
            s.merge("A3:A4", "No", HEAD);
            s.merge("B3:B4", "機能ID", HEAD);
            s.merge("C3:C4", "機能名", HEAD);
            s.merge("D3:D4", "説明", HEAD);
            s.merge("E3:F3", "利用", HEAD);
            s.rows("E4", &[&["画面", "帳票"]], HEAD);
            let rows = [
                ["1", "JU001", "受注登録", "受注を入力する", "○", ""],
                ["2", "JU002", "受注照会", "受注を検索する", "○", "○"],
                ["3", "SH001", "出荷指示", "出荷を指示する", "", "○"],
            ];
            for (r, row) in rows.iter().enumerate() {
                for (c, value) in row.iter().enumerate() {
                    let address = format!("{}{}", column_name(c as u32 + 1), r + 5);
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.put(&address, value, BODY);
                    }
                }
            }
        },
    );
    add(
        "L15",
        "階層ごとの1段見出しの列に親を縦結合で描いたフォルダ構成",
        Reads,
        vec![
            Table("A3:E9"),
            Role("C6", "row_header"),
            Headers("E6", &["E3", "C6", "B5", "A4"]),
            Headers("E5", &["E3", "B5", "A4"]),
            Headers("E9", &["E3", "A9"]),
            // A name merged across the deeper levels it has none of is named
            // by the level it starts in.
            Headers("B8", &["B3", "A4"]),
        ],
        &|s| {
            s.rows(
                "A3",
                &[&["第1階層", "第2階層", "第3階層", "種別", "説明"]],
                HEAD,
            );
            s.merge("A4:A8", "app/", BODY);
            s.merge("B5:B7", "conf/", BODY);
            s.merge("B8:C8", "readme.txt", BODY);
            s.merge("A9:C9", "data/", BODY);
            for address in ["B4", "C4", "C5"] {
                s.set(address, Body::Blank, BODY);
            }
            s.rows("C6", &[&["app.xml"], &["log.xml"]], BODY);
            s.rows(
                "D4",
                &[
                    &["DIR", "ルート"],
                    &["DIR", "設定"],
                    &["FILE", "本体の設定"],
                    &["FILE", "ログの設定"],
                    &["FILE", "説明書"],
                    &["DIR", "連携データ"],
                ],
                BODY,
            );
        },
    );
    add(
        "L16",
        "区分の縦結合と条件の間に番号の列を挟むデシジョンテーブル",
        Reads,
        vec![
            Role("A7", "row_header"),
            Headers("E5", &["A5", "C5", "D3", "E4"]),
            Headers("F8", &["A7", "C8", "D3", "F4"]),
        ],
        &|s| {
            s.merge("A3:A4", "区分", HEAD);
            s.merge("B3:B4", "No", HEAD);
            s.merge("C3:C4", "条件・動作", HEAD);
            s.merge("D3:F3", "ルール", HEAD);
            s.rows("D4", &[&["1", "2", "3"]], HEAD);
            s.merge("A5:A6", "条件", BODY);
            s.merge("A7:A8", "動作", BODY);
            let rows = [
                ["1", "数量が1以上", "Y", "N", "Y"],
                ["2", "納期が本日以降", "Y", "Y", "N"],
                ["1", "登録する", "X", "", ""],
                ["2", "エラーを表示する", "", "X", "X"],
            ];
            for (r, row) in rows.iter().enumerate() {
                for (c, value) in row.iter().enumerate() {
                    let address = format!("{}{}", column_name(c as u32 + 2), r + 5);
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.put(&address, value, BODY);
                    }
                }
            }
        },
    );
    add(
        "L17",
        "画面イメージの丸数字で番号を振った項目一覧",
        Reads,
        vec![
            Table("A3:D6"),
            Role("B5", "row_header"),
            Headers("D5", &["D3", "A5", "B5"]),
            Headers("C6", &["C3", "A6", "B6"]),
        ],
        &|s| {
            s.rows("A3", &[&["No", "項目名", "必須", "備考"]], HEAD);
            s.rows(
                "A4",
                &[
                    &["①", "指示番号", "", "登録時に採番"],
                    &["②", "品目コード", "○", "検索ボタンあり"],
                    &["③", "指示数量", "○", "1以上"],
                ],
                BODY,
            );
            s.set("C4", Body::Blank, BODY);
        },
    );
    add(
        "L18",
        "2行のテーブル情報の直下に密着した2段見出しの定義表",
        Reads,
        vec![
            Table("A3:D4"),
            Table("A5:D9"),
            Headers("B4", &["A4"]),
            Headers("D4", &["C4"]),
            Role("D6", "column_header"),
            Headers("D8", &["C5", "D6", "B8"]),
        ],
        &|s| {
            s.put("A3", "テーブル名", FILLED);
            s.put("B3", "社員マスタ", BODY);
            s.put("C3", "物理名", FILLED);
            s.put("D3", "M_SHAIN", BODY);
            s.put("A4", "概要", FILLED);
            s.put("B4", "全社員", BODY);
            s.put("C4", "保存", FILLED);
            s.put("D4", "退職後10年", BODY);
            s.merge("A5:A6", "No", HEAD);
            s.merge("B5:B6", "論理名", HEAD);
            s.merge("C5:D5", "制約", HEAD);
            s.rows("C6", &[&["PK", "NN"]], HEAD);
            let rows = [
                ["1", "社員番号", "○", "○"],
                ["2", "氏名", "", "○"],
                ["3", "所属コード", "", "○"],
            ];
            for (r, row) in rows.iter().enumerate() {
                for (c, value) in row.iter().enumerate() {
                    let address = format!("{}{}", column_name(c as u32 + 1), r + 7);
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.put(&address, value, BODY);
                    }
                }
            }
        },
    );
    add(
        "L19",
        "階層ごとに縦結合した見出しの下に右へはみ出す名前で描いたメニュー構成",
        Reads,
        vec![
            Table("A3:E9"),
            Role("B6", "row_header"),
            Headers("C7", &["C3", "B7", "A5"]),
            Headers("E9", &["D3", "E4", "B9", "A8"]),
        ],
        &|s| {
            s.merge("A3:A4", "大メニュー", HEAD);
            s.merge("B3:B4", "小メニュー", HEAD);
            s.merge("C3:C4", "画面ID", HEAD);
            s.merge("D3:E3", "利用者", HEAD);
            s.rows("D4", &[&["一般", "管理者"]], HEAD);
            let rows = [
                ["勤怠", "", "", "", ""],
                ["", "打刻", "KN01", "○", "○"],
                ["", "休暇申請", "KN02", "○", ""],
                ["給与", "", "", "", ""],
                ["", "明細照会", "KY01", "○", "○"],
            ];
            for (r, row) in rows.iter().enumerate() {
                for (c, value) in row.iter().enumerate() {
                    let address = format!("{}{}", column_name(c as u32 + 1), r + 5);
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.put(&address, value, BODY);
                    }
                }
            }
        },
    );
    add(
        "L20",
        "値が空欄の組を含む2行のテーブル情報の直下に密着したカラム定義",
        Reads,
        vec![
            Table("A3:F4"),
            Table("A5:F8"),
            Headers("B4", &["A4"]),
            Headers("F4", &["E4"]),
            Headers("F7", &["F5", "B7"]),
        ],
        &|s| {
            s.rows(
                "A3",
                &[
                    &["テーブル名", "", "物理名", "", "表領域", ""],
                    &["作成者", "", "更新者", "", "更新日", ""],
                ],
                FILLED,
            );
            s.put("B3", "仕訳明細", BODY);
            s.put("D3", "T_SHIWAKE", BODY);
            s.put("F3", "TS_GL01", BODY);
            s.put("B4", "山田", BODY);
            s.set("D4", Body::Blank, BODY);
            s.put("F4", "2012/01/10", BODY);
            s.rows(
                "A5",
                &[&["No", "項目名", "項目ID", "型", "桁", "備考"]],
                HEAD,
            );
            s.rows(
                "A6",
                &[
                    &["1", "伝票番号", "DENPYO_NO", "CHAR", "10", "主キー"],
                    &["2", "科目コード", "KAMOKU_CD", "CHAR", "5", "M_KAMOKU"],
                    &["3", "金額", "KINGAKU", "NUMBER", "15", "円単位"],
                ],
                BODY,
            );
        },
    );
    add(
        "L21",
        "レコードの区分を縦結合し区分ごとに番号を振り直したファイルレイアウト",
        Reads,
        vec![
            Table("A3:E8"),
            Role("C7", "row_header"),
            Headers("E5", &["E3", "A4", "C5"]),
            Headers("D8", &["D3", "A7", "C8"]),
        ],
        &|s| {
            s.rows("A3", &[&["区分", "No", "項目名", "桁", "内容"]], HEAD);
            s.merge("A4:A6", "ヘッダ", BODY);
            s.merge("A7:A8", "データ", BODY);
            s.rows(
                "B4",
                &[
                    &["1", "データ区分", "1", "1 固定"],
                    &["2", "種別コード", "2", "11"],
                    &["3", "委託者名", "40", "半角カナ"],
                    &["1", "データ区分", "1", "2 固定"],
                    &["2", "振込金額", "10", "差引支給額"],
                ],
                BODY,
            );
        },
    );
    add(
        "L22",
        "サブシステムを縦結合し番号・テーブルID・テーブル名を並べた一覧",
        Reads,
        vec![
            Table("A3:F7"),
            // The table ID after the numbers names the record; the name
            // after it is a value of it.
            Role("C5", "row_header"),
            Role("D5", "data"),
            Headers("E5", &["E3", "A4", "C5"]),
            Headers("F7", &["F3", "A6", "C7"]),
        ],
        &|s| {
            s.rows(
                "A3",
                &[&[
                    "サブシステム",
                    "No",
                    "テーブルID",
                    "テーブル名",
                    "種別",
                    "備考",
                ]],
                HEAD,
            );
            s.merge("A4:A5", "一般会計", BODY);
            s.merge("A6:A7", "債務", BODY);
            s.rows(
                "B4",
                &[
                    &["1", "M_KAMOKU", "勘定科目マスタ", "マスタ", "永年"],
                    &["2", "T_SHIWAKE", "仕訳明細", "トラン", "月次で分割"],
                    &["3", "M_TORIHIKI", "取引先マスタ", "マスタ", "債権と共用"],
                    &["4", "T_SHIHARAI", "支払予定", "トラン", "10年"],
                ],
                BODY,
            );
        },
    );
    add(
        "L23",
        "大分類・中分類を入れ子に縦結合し、機能名の右の担当部署も縦結合した一覧",
        Reads,
        vec![
            Table("A3:E10"),
            Role("B7", "row_header"),
            Role("C5", "row_header"),
            Headers("C5", &["C3", "A4", "B4"]),
            Headers("E5", &["E3", "A4", "B4", "C5"]),
            Headers("E10", &["E3", "A9", "B9", "C10"]),
        ],
        &|s| {
            s.rows(
                "A3",
                &[&["大分類", "中分類", "機能名", "担当部署", "種別"]],
                HEAD,
            );
            s.merge("A4:A8", "販売管理", BODY);
            s.merge("A9:A10", "会計", BODY);
            s.merge("B4:B6", "受注", BODY);
            s.merge("B7:B8", "出荷", BODY);
            s.merge("B9:B10", "仕訳", BODY);
            s.merge("D4:D5", "営業部", BODY);
            s.put("D6", "情報システム部", BODY);
            s.merge("D7:D8", "物流部", BODY);
            s.merge("D9:D10", "経理部", BODY);
            for (k, (name, kind)) in [
                ("受注登録", "画面"),
                ("受注照会", "画面"),
                ("受注取消", "画面"),
                ("出荷指示", "バッチ"),
                ("出荷実績", "帳票"),
                ("仕訳入力", "画面"),
                ("月次締め", "バッチ"),
            ]
            .into_iter()
            .enumerate()
            {
                let row = k + 4;
                s.put(&format!("C{row}"), name, BODY);
                s.put(&format!("E{row}"), kind, BODY);
            }
        },
    );

    // H. Hierarchies drawn on the grid, mostly without record fields.
    let tree_checks = || {
        vec![
            Table("B3:J11"),
            Role("D6", "row_header"),
            Role("E7", "data"),
            HeadersAllowed("C9", &["B4"], &["B3"]),
            HeadersAllowed("E7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("E11", &["B4", "C9", "D10"], &["B3"]),
        ]
    };
    add(
        "H01",
        "展開記号と塗りの帯を添えて列をずらしたフォルダ構成",
        Reads,
        vec![
            Table("B3:J13"),
            Role("C5", "row_header"),
            Role("E7", "data"),
            HeadersAllowed("D10", &["B4", "C5"], &["B3"]),
            HeadersAllowed("E7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("E12", &["B4", "C5", "D10"], &["B3"]),
        ],
        &|s| {
            band(s, 3, &[(2, "フォルダ構成")], Some((2, GRAY)));
            band(s, 4, &[(2, "/")], Some((2, BLUE)));
            band(s, 5, &[(2, "+"), (3, "xxx")], Some((3, BLUE)));
            band(s, 6, &[(3, "+"), (4, "yyy1")], Some((4, BLUE)));
            band(s, 7, &[(4, "+"), (5, "zzz1")], None);
            band(s, 8, &[(5, "zzz2")], None);
            band(s, 9, &[(5, "zzz3")], None);
            band(s, 10, &[(4, "yyy2")], Some((4, BLUE)));
            band(s, 11, &[(4, "+")], None);
            band(s, 12, &[(5, "zzz")], None);
            band(s, 13, &[(5, "…")], None);
        },
    );
    add(
        "H02",
        "列をずらすだけのフォルダ構成",
        Reads,
        tree_checks(),
        &|s| {
            band(s, 3, &[(2, "フォルダ構成")], Some((2, GRAY)));
            for (k, &(depth, name)) in TREE.iter().enumerate() {
                band(s, k as u32 + 4, &[(depth + 2, name)], None);
            }
        },
    );
    add(
        "H03",
        "フォルダの行だけ名前から右端まで塗ったフォルダ構成",
        Reads,
        tree_checks(),
        &|s| {
            band(s, 3, &[(2, "フォルダ構成")], Some((2, GRAY)));
            for (k, &(depth, name)) in TREE.iter().enumerate() {
                let folder = TREE.get(k + 1).is_some_and(|&(next, _)| next > depth);
                let fill = folder.then_some((depth + 2, BLUE));
                band(s, k as u32 + 4, &[(depth + 2, name)], fill);
            }
        },
    );
    add(
        "H04",
        "名前の左にフォルダとファイルの記号を置いたフォルダ構成",
        Reads,
        vec![
            Table("B3:J11"),
            Role("E6", "row_header"),
            Role("F7", "data"),
            HeadersAllowed("D9", &["C4"], &["B3"]),
            HeadersAllowed("F7", &["C4", "D5", "E6"], &["B3"]),
            HeadersAllowed("F11", &["C4", "D9", "E10"], &["B3"]),
        ],
        &|s| {
            band(s, 3, &[(2, "フォルダ構成")], Some((2, GRAY)));
            for (k, &(depth, name)) in TREE.iter().enumerate() {
                let folder = TREE.get(k + 1).is_some_and(|&(next, _)| next > depth);
                let mark = if folder { "■" } else { "－" };
                band(
                    s,
                    k as u32 + 4,
                    &[(depth + 2, mark), (depth + 3, name)],
                    None,
                );
            }
        },
    );
    add(
        "H05",
        "罫線文字の枝で親子をつないだフォルダ構成",
        Reads,
        tree_checks(),
        &|s| {
            band(s, 3, &[(2, "フォルダ構成")], Some((2, GRAY)));
            let rows: [Texts; 8] = [
                &[(2, "/")],
                &[(2, "├"), (3, "opt")],
                &[(2, "│"), (3, "└"), (4, "app")],
                &[(2, "│"), (4, "├"), (5, "run.sh")],
                &[(2, "│"), (4, "└"), (5, "app.conf")],
                &[(2, "└"), (3, "var")],
                &[(3, "└"), (4, "log")],
                &[(4, "└"), (5, "app.log")],
            ];
            for (k, texts) in rows.into_iter().enumerate() {
                band(s, k as u32 + 4, texts, None);
            }
        },
    );
    add(
        "H06",
        "名前を右端まで結合して列をずらしたフォルダ構成",
        Reads,
        tree_checks(),
        &|s| {
            band(s, 3, &[], None);
            s.merge("B3:J3", "フォルダ構成", HEAD);
            for (k, &(depth, name)) in TREE.iter().enumerate() {
                let row = k as u32 + 4;
                band(s, row, &[], None);
                let left = column_name(depth + 2);
                s.merge(&format!("{left}{row}:J{row}"), name, BODY);
            }
        },
    );
    add(
        "H07",
        "1列の字下げ書式で示すフォルダ構成",
        // Names down one column are an outline of text, not a table.
        Reads,
        vec![Outside("B3"), Outside("B4"), Outside("B7"), Outside("B11")],
        &|s| {
            s.put("B3", "フォルダ構成", HEAD);
            for (k, &(depth, name)) in TREE.iter().enumerate() {
                let look = Look {
                    indent: depth as u8,
                    ..BODY
                };
                s.put(&format!("B{}", k + 4), name, look);
            }
        },
    );
    add(
        "H08",
        "1列の先頭の全角空白で示すフォルダ構成",
        // Names down one column are an outline of text, not a table.
        Reads,
        vec![Outside("B3"), Outside("B4"), Outside("B7"), Outside("B11")],
        &|s| {
            s.put("B3", "フォルダ構成", HEAD);
            for (k, &(depth, name)) in TREE.iter().enumerate() {
                let text = format!("{}{name}", "\u{3000}".repeat(depth as usize));
                s.put(&format!("B{}", k + 4), &text, BODY);
            }
        },
    );
    add(
        "H09",
        "項番の段で階層を示す目次",
        Reads,
        vec![
            Table("B3:C11"),
            Role("C3", "column_header"),
            HeadersAllowed("C6", &["C3", "C4"], &["B3", "B4", "B6"]),
            HeadersAllowed("C9", &["C3", "C7", "C8"], &["B3", "B7", "B8", "B9"]),
            HeadersAllowed("C11", &["C3", "C7"], &["B3", "B7", "B11"]),
        ],
        &|s| {
            s.rows("B3", &[&["項番", "項目"]], HEAD);
            let items = [
                ("1", "総則"),
                ("1.1", "目的"),
                ("1.2", "適用範囲"),
                ("2", "機能"),
                ("2.1", "受注"),
                ("2.1.1", "受注登録"),
                ("2.1.2", "受注照会"),
                ("2.2", "出荷"),
            ];
            for (k, (number, name)) in items.into_iter().enumerate() {
                let row = k + 4;
                s.set(&format!("B{row}"), Body::Text(number.into()), BODY);
                s.put(&format!("C{row}"), name, BODY);
            }
        },
    );
    add(
        "H10",
        "親を子の行まで縦結合し1行に1つのパスを描いたフォルダ構成",
        Reads,
        vec![
            Table("B3:E6"),
            Role("D4", "row_header"),
            Role("E4", "data"),
            HeadersAllowed("E5", &["B4", "C4", "D4"], &["B3"]),
            HeadersAllowed("E6", &["B4", "C6", "D6"], &["B3"]),
        ],
        &|s| {
            s.merge("B3:E3", "フォルダ構成", HEAD);
            s.merge("B4:B6", "/", BODY);
            s.merge("C4:C5", "opt", BODY);
            s.merge("D4:D5", "app", BODY);
            s.rows("C6", &[&["var", "log", "app.log"]], BODY);
            s.rows("E4", &[&["run.sh"], &["app.conf"]], BODY);
        },
    );
    add(
        "H11",
        "展開記号を添えて列をずらしたフォルダ構成の右に種別の列がある",
        Reads,
        vec![
            Table("B3:J13"),
            Role("E7", "row_header"),
            Headers("J7", &["J3", "B4", "C5", "D6", "E7"]),
            Headers("J10", &["J3", "B4", "C5", "D10"]),
            Headers("J12", &["J3", "B4", "C5", "D10", "E12"]),
        ],
        &|s| {
            let rows: [(Texts, Option<u32>, &str); 10] = [
                (&[(2, "/")], Some(2), "DIR"),
                (&[(2, "+"), (3, "xxx")], Some(3), "DIR"),
                (&[(3, "+"), (4, "yyy1")], Some(4), "DIR"),
                (&[(4, "+"), (5, "zzz1")], None, "FILE"),
                (&[(5, "zzz2")], None, "FILE"),
                (&[(5, "zzz3")], None, "FILE"),
                (&[(4, "yyy2")], Some(4), "DIR"),
                (&[(4, "+")], None, ""),
                (&[(5, "zzz")], None, "FILE"),
                (&[(5, "…")], None, ""),
            ];
            band(s, 3, &[], None);
            s.merge(
                "B3:I3",
                "フォルダ構成",
                Look {
                    fill: Some(GRAY),
                    ..BODY
                },
            );
            s.put(
                "J3",
                "種別",
                Look {
                    fill: Some(GRAY),
                    ..BODY
                },
            );
            for (k, (texts, fill, kind)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                band(s, row, texts, fill.map(|column| (column, BLUE)));
                s.put(&format!("J{row}"), kind, BODY);
            }
        },
    );
    add(
        "H15",
        "種別の列と、一部の行だけに書いた備考の列を持つフォルダ構成",
        Reads,
        vec![
            Table("B3:K13"),
            // Every file has a kind, so the files name records, and a note
            // beside one of them is about it.
            Role("E8", "row_header"),
            Headers("K8", &["K3", "B4", "C5", "D6", "E8"]),
            Headers("K10", &["K3", "B4", "C5", "D10"]),
        ],
        &|s| {
            let rows: [(Texts, Option<u32>, &str, &str); 10] = [
                (&[(2, "/")], Some(2), "DIR", ""),
                (&[(2, "+"), (3, "xxx")], Some(3), "DIR", ""),
                (&[(3, "+"), (4, "yyy1")], Some(4), "DIR", ""),
                (&[(4, "+"), (5, "zzz1")], None, "FILE", ""),
                (&[(5, "zzz2")], None, "FILE", "読み取り専用"),
                (&[(5, "zzz3")], None, "FILE", ""),
                (&[(4, "yyy2")], Some(4), "DIR", "日次で削除"),
                (&[(4, "+")], None, "", ""),
                (&[(5, "zzz")], None, "FILE", ""),
                (&[(5, "…")], None, "", ""),
            ];
            band(s, 3, &[], None);
            let head = Look {
                fill: Some(GRAY),
                ..BODY
            };
            s.merge("B3:I3", "フォルダ構成", head);
            s.put("J3", "種別", head);
            s.put("K3", "備考", head);
            for (k, (texts, fill, kind, note)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                band(s, row, texts, fill.map(|column| (column, BLUE)));
                s.put(&format!("J{row}"), kind, BODY);
                s.put(&format!("K{row}"), note, BODY);
            }
        },
    );
    add(
        "H12",
        "工程ごとに月の印が階段状に並ぶ工程表",
        Reads,
        vec![
            Table("B3:H9"),
            Role("D3", "column_header"),
            Role("B6", "row_header"),
            Headers("E6", &["E3", "B6"]),
            Headers("H9", &["H3", "B9"]),
        ],
        &|s| {
            s.rows(
                "B3",
                &[&["工程", "4月", "5月", "6月", "7月", "8月", "9月"]],
                HEAD,
            );
            for (k, step) in ["要件定義", "基本設計", "詳細設計", "製造", "試験", "移行"]
                .into_iter()
                .enumerate()
            {
                let row = k as u32 + 4;
                for column in 2..=8 {
                    let address = format!("{}{row}", column_name(column));
                    let text = match column {
                        2 => step,
                        c if c == k as u32 + 3 => "●",
                        _ => "",
                    };
                    s.put(&address, text, BODY);
                }
            }
        },
    );
    add(
        "H13",
        "罫線のない字下げの箇条書き",
        Reads,
        vec![
            Outside("B3"),
            Outside("C4"),
            Outside("D5"),
            Outside("D6"),
            Outside("C7"),
        ],
        &|s| {
            s.put("B3", "■対象範囲", BARE);
            s.put("C4", "・販売管理", BARE);
            s.put("D5", "－受注", BARE);
            s.put("D6", "－出荷", BARE);
            s.put("C7", "・在庫管理", BARE);
        },
    );
    add(
        "H14",
        "名前を右端まで結合し、記号だけの行を挟むフォルダ構成",
        Reads,
        vec![
            Table("B3:J13"),
            Role("C5", "row_header"),
            Role("E7", "data"),
            HeadersAllowed("D10", &["B4", "C5"], &["B3"]),
            HeadersAllowed("E7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("E12", &["B4", "C5", "D10"], &["B3"]),
        ],
        &|s| {
            band(s, 3, &[], None);
            s.merge("B3:J3", "フォルダ構成", HEAD);
            let rows: [(Texts, Option<(u32, &str)>); 10] = [
                (&[], Some((2, "/"))),
                (&[(2, "+")], Some((3, "xxx"))),
                (&[(3, "+")], Some((4, "yyy1"))),
                (&[(4, "+")], Some((5, "zzz1"))),
                (&[], Some((5, "zzz2"))),
                (&[], Some((5, "zzz3"))),
                (&[], Some((4, "yyy2"))),
                (&[(4, "+")], None),
                (&[], Some((5, "zzz"))),
                (&[], Some((5, "…"))),
            ];
            for (k, (marks, name)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                band(s, row, marks, None);
                if let Some((column, name)) = name {
                    s.merge(&format!("{}{row}:J{row}", column_name(column)), name, BODY);
                }
            }
        },
    );
    // T. Corners of reading hierarchies: what a person reads at a glance
    // that one rule or another of a hierarchy reader may miss or overreach.
    add(
        "T01",
        "8段の深いフォルダ構成",
        Reads,
        vec![
            Table("B3:J12"),
            Role("H10", "row_header"),
            Role("C12", "data"),
            HeadersAllowed("I11", &["B4", "C5", "D6", "E7", "F8", "G9", "H10"], &["B3"]),
            HeadersAllowed("C12", &["B4"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/"),
                    (3, "a"),
                    (4, "b"),
                    (5, "c"),
                    (6, "d"),
                    (7, "e"),
                    (8, "f"),
                    (9, "g.txt"),
                    (3, "z.txt"),
                ],
            );
        },
    );
    add(
        "T02",
        "別の親の下に同じ名前のフォルダとファイルがある",
        Reads,
        vec![
            Role("D9", "row_header"),
            HeadersAllowed("E7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("E10", &["B4", "C8", "D9"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/"),
                    (3, "app1"),
                    (4, "src"),
                    (5, "main.c"),
                    (3, "app2"),
                    (4, "src"),
                    (5, "main.c"),
                ],
            );
        },
    );
    add(
        "T03",
        "各フォルダに「.」と「..」の項目がある一覧",
        Reads,
        vec![
            Role("C7", "row_header"),
            Role("C5", "data"),
            HeadersAllowed("C5", &["B4"], &["B3"]),
            HeadersAllowed("D9", &["B4", "C7"], &["B3"]),
            HeadersAllowed("D10", &["B4", "C7"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "home"),
                    (3, "."),
                    (3, ".."),
                    (3, "user"),
                    (4, "."),
                    (4, ".."),
                    (4, ".profile"),
                ],
            );
        },
    );
    add(
        "T04",
        "フォルダ1つとその中のファイルだけの構成",
        Reads,
        vec![
            Table("B3:J7"),
            Role("B4", "row_header"),
            Role("C6", "data"),
            HeadersAllowed("C6", &["B4"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[(2, "docs"), (3, "a.md"), (3, "b.md"), (3, "c.md")],
            );
        },
    );
    add(
        "T05",
        "上位は列をずらし下位は同じ列の中で字下げする",
        Reads,
        vec![
            Role("D7", "row_header"),
            HeadersAllowed("D8", &["B4", "C5", "D6", "D7"], &["B3"]),
            HeadersAllowed("D10", &["B4", "C9"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/"),
                    (3, "opt"),
                    (4, "app"),
                    (4, "bin"),
                    (4, "run.sh"),
                    (3, "var"),
                    (4, "log"),
                ],
            );
            s.look("D7", |l| Look { indent: 1, ..l });
            s.look("D8", |l| Look { indent: 2, ..l });
        },
    );
    add(
        "T06",
        "半角2文字と全角2文字の字下げが混在する1列",
        // Names down one column are an outline of text, not a table.
        Reads,
        vec![Outside("B3"), Outside("B6"), Outside("B9")],
        &|s| {
            s.put("B3", "フォルダ構成", HEAD);
            for (k, name) in [
                "/",
                "  opt",
                "\u{3000}\u{3000}app",
                "      run.sh",
                "  var",
                "\u{3000}\u{3000}log",
            ]
            .into_iter()
            .enumerate()
            {
                s.set(&format!("B{}", k + 4), Body::Text(name.into()), BODY);
            }
        },
    );
    add(
        "T07",
        "ハイフンで区切った項番の段で示す目次",
        Reads,
        vec![
            HeadersAllowed("C6", &["C3", "C4", "C5"], &["B3", "B4", "B5", "B6"]),
            HeadersAllowed("C7", &["C3", "C4"], &["B3", "B4", "B7"]),
            HeadersAllowed("C9", &["C3", "C8"], &["B3", "B8", "B9"]),
        ],
        &|s| {
            s.rows("B3", &[&["項番", "項目"]], HEAD);
            for (k, (number, name)) in [
                ("1", "総則"),
                ("1-1", "目的"),
                ("1-1-1", "背景"),
                ("1-2", "範囲"),
                ("2", "機能"),
                ("2-1", "受注"),
            ]
            .into_iter()
            .enumerate()
            {
                let row = k + 4;
                s.set(&format!("B{row}"), Body::Text(number.into()), BODY);
                s.put(&format!("C{row}"), name, BODY);
            }
        },
    );
    add(
        "T08",
        "1・(1)・①の書式の違いで段を示す目次",
        Reads,
        vec![
            HeadersAllowed("C6", &["C3", "C4", "C5"], &["B3", "B4", "B5", "B6"]),
            HeadersAllowed("C7", &["C3", "C4", "C5"], &["B3", "B4", "B5", "B7"]),
            HeadersAllowed("C8", &["C3", "C4"], &["B3", "B4", "B8"]),
            HeadersAllowed("C10", &["C3", "C9"], &["B3", "B9", "B10"]),
        ],
        &|s| {
            s.rows("B3", &[&["項番", "項目"]], HEAD);
            for (k, (number, name)) in [
                ("1", "総則"),
                ("(1)", "目的"),
                ("①", "背景"),
                ("②", "前提"),
                ("(2)", "範囲"),
                ("2", "機能"),
                ("(1)", "受注"),
            ]
            .into_iter()
            .enumerate()
            {
                let row = k + 4;
                s.set(&format!("B{row}"), Body::Text(number.into()), BODY);
                s.put(&format!("C{row}"), name, BODY);
            }
        },
    );
    add(
        "T09",
        "最上位が複数ある森",
        Reads,
        vec![
            Role("B7", "row_header"),
            HeadersAllowed("C5", &["B4"], &["B3"]),
            HeadersAllowed("D9", &["B7", "C8"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/opt"),
                    (3, "app"),
                    (4, "bin"),
                    (2, "/var"),
                    (3, "log"),
                    (4, "app.log"),
                ],
            );
        },
    );
    add(
        "T10",
        "ファイル名だけ深さによらず右の列にそろえる",
        Reads,
        vec![
            Role("F10", "data"),
            HeadersAllowed("F7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("F10", &["B4", "C9"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/"),
                    (3, "opt"),
                    (4, "app"),
                    (6, "run.sh"),
                    (6, "app.conf"),
                    (3, "var"),
                    (6, "app.log"),
                ],
            );
        },
    );
    add(
        "T11",
        "パスの長さが行ごとに違い親を縦結合した構成",
        Reads,
        vec![
            Role("D4", "data"),
            Role("D6", "row_header"),
            HeadersAllowed("D4", &["B4", "C4"], &["B3"]),
            HeadersAllowed("E5", &["B4", "C4", "D5"], &["B3"]),
            HeadersAllowed("E7", &["B4", "C6", "D6"], &["B3"]),
        ],
        &|s| {
            s.merge("B3:E3", "フォルダ構成", HEAD);
            s.merge("B4:B7", "/", BODY);
            s.merge("C4:C5", "etc", BODY);
            s.put("D4", "hosts", BODY);
            s.put("E4", "", BODY);
            s.put("D5", "ssh", BODY);
            s.put("E5", "sshd_config", BODY);
            s.merge("C6:C7", "usr", BODY);
            s.merge("D6:D7", "bin", BODY);
            s.put("E6", "ls", BODY);
            s.put("E7", "cat", BODY);
        },
    );
    add(
        "T12",
        "見出しがなく罫線の帯だけで描いた構成",
        Reads,
        vec![
            Table("B3:J9"),
            Role("D5", "row_header"),
            Headers("E6", &["B3", "C4", "D5"]),
            Headers("E9", &["B3", "C7", "D8"]),
        ],
        &|s| {
            for (k, &(column, name)) in [
                (2, "/"),
                (3, "opt"),
                (4, "app"),
                (5, "run.sh"),
                (3, "var"),
                (4, "log"),
                (5, "app.log"),
            ]
            .iter()
            .enumerate()
            {
                band(s, k as u32 + 3, &[(column, name)], None);
            }
        },
    );
    add(
        "T13",
        "「フォルダ構成」の下に階層ごとの小見出しがある2段見出し",
        Reads,
        vec![
            Role("D7", "row_header"),
            HeadersAllowed("E8", &["B5", "C6", "D7"], &["B3", "B4", "C4", "D4", "E4"]),
            HeadersAllowed("E11", &["B5", "C9", "D10"], &["B3", "B4", "C4", "D4", "E4"]),
        ],
        &|s| {
            s.merge("B3:E3", "フォルダ構成", HEAD);
            s.rows("B4", &[&["第1階層", "第2階層", "第3階層", "第4階層"]], HEAD);
            for (k, &(column, name)) in [
                (2, "/"),
                (3, "opt"),
                (4, "app"),
                (5, "run.sh"),
                (3, "var"),
                (4, "log"),
                (5, "app.log"),
            ]
            .iter()
            .enumerate()
            {
                band_in(s, k as u32 + 5, (2, 5), &[(column, name)], None);
            }
        },
    );
    add(
        "T14",
        "No の列と種別の列の間に展開記号付きの構成がある",
        Reads,
        vec![
            Role("F7", "row_header"),
            HeadersAllowed("J7", &["J3", "C4", "D5", "E6", "F7"], &["B7"]),
            HeadersAllowed("J10", &["J3", "C4", "D8", "E9", "F10"], &["B10"]),
        ],
        &|s| {
            s.put(
                "B3",
                "No",
                Look {
                    fill: Some(GRAY),
                    ..BODY
                },
            );
            band_in(s, 3, (3, 9), &[], None);
            s.merge(
                "C3:I3",
                "フォルダ構成",
                Look {
                    fill: Some(GRAY),
                    ..BODY
                },
            );
            s.put(
                "J3",
                "種別",
                Look {
                    fill: Some(GRAY),
                    ..BODY
                },
            );
            let rows: [(Texts, &str); 7] = [
                (&[(3, "/")], "DIR"),
                (&[(3, "+"), (4, "opt")], "DIR"),
                (&[(4, "+"), (5, "app")], "DIR"),
                (&[(6, "run.sh")], "FILE"),
                (&[(3, "+"), (4, "var")], "DIR"),
                (&[(4, "+"), (5, "log")], "DIR"),
                (&[(6, "app.log")], "FILE"),
            ];
            for (k, (texts, kind)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                s.put(&format!("B{row}"), &(k + 1).to_string(), BODY);
                band_in(s, row, (3, 9), texts, None);
                s.put(&format!("J{row}"), kind, BODY);
            }
        },
    );
    add(
        "T15",
        "右の属性の列に空欄が多いフォルダ構成",
        Reads,
        vec![
            Role("E7", "row_header"),
            Headers("H7", &["H3", "B4", "C5", "D6", "E7"]),
            Headers("I10", &["I3", "B4", "C8", "D9", "E10"]),
        ],
        &|s| {
            s.merge("B3:G3", "フォルダ構成", HEAD);
            s.rows("H3", &[&["サイズ", "更新日", "備考"]], HEAD);
            let rows: [(u32, &str, [&str; 3]); 7] = [
                (2, "/", ["", "", ""]),
                (3, "opt", ["", "", "製品"]),
                (4, "app", ["", "", ""]),
                (5, "run.sh", ["2KB", "", ""]),
                (3, "var", ["", "", ""]),
                (4, "log", ["", "", ""]),
                (5, "app.log", ["", "10/01", "日次で切替"]),
            ];
            for (k, (column, name, fields)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                band_in(s, row, (2, 7), &[(column, name)], None);
                for (f, value) in fields.into_iter().enumerate() {
                    let address = format!("{}{row}", column_name(8 + f as u32));
                    if value.is_empty() {
                        s.set(&address, Body::Blank, BODY);
                    } else {
                        s.set(&address, Body::Text(value.into()), BODY);
                    }
                }
            }
        },
    );
    add(
        "T16",
        "年と月の数字をフォルダ名にした構成",
        Reads,
        vec![
            Role("D8", "row_header"),
            HeadersAllowed("E9", &["B4", "C5", "D8"], &["B3"]),
            HeadersAllowed("D11", &["B4", "C10"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "logs"),
                    (3, ""),
                    (4, ""),
                    (5, "app.log"),
                    (4, ""),
                    (5, "app.log"),
                    (3, ""),
                    (4, ""),
                ],
            );
            for (address, text) in [
                ("C5", "2025"),
                ("D6", "01"),
                ("D8", "02"),
                ("C10", "2026"),
                ("D11", "01"),
            ] {
                text_at(s, address, text);
            }
        },
    );
    add(
        "T17",
        "版番号（1.0・1.1・2.0）をフォルダ名にした構成",
        Reads,
        vec![
            Role("C7", "row_header"),
            HeadersAllowed("D8", &["B4", "C7"], &["B3"]),
            HeadersAllowed("D11", &["B4", "C9"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "releases"),
                    (3, ""),
                    (4, "setup.exe"),
                    (3, ""),
                    (4, "setup.exe"),
                    (3, ""),
                    (4, "setup.exe"),
                    (4, "notes.txt"),
                ],
            );
            for (address, text) in [("C5", "1.0"), ("C7", "1.1"), ("C9", "2.0")] {
                text_at(s, address, text);
            }
        },
    );
    add(
        "T18",
        "途中に空の罫線の行を挟むフォルダ構成",
        Reads,
        vec![
            Table("B3:J12"),
            HeadersAllowed("E8", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("E12", &["B4", "C10", "D11"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/"),
                    (3, "opt"),
                    (4, "app"),
                    (5, "run.sh"),
                    (5, "app.conf"),
                    (2, ""),
                    (3, "var"),
                    (4, "log"),
                    (5, "app.log"),
                ],
            );
        },
    );
    add(
        "T19",
        "1列空けて左右に並ぶ2つのフォルダ構成",
        Reads,
        vec![
            Table("B3:E9"),
            Table("G3:J9"),
            HeadersAllowed("E7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("J7", &["G4", "H5", "I6"], &["G3"]),
            HeadersAllowed("I9", &["G4", "H8"], &["G3"]),
        ],
        &|s| {
            for (left, heading) in [(2, "本番環境"), (7, "検証環境")] {
                band_in(
                    s,
                    3,
                    (left, left + 3),
                    &[(left, heading)],
                    Some((left, GRAY)),
                );
                for (k, &(depth, name)) in [
                    (0, "/"),
                    (1, "opt"),
                    (2, "app"),
                    (3, "run.sh"),
                    (1, "var"),
                    (2, "log"),
                ]
                .iter()
                .enumerate()
                {
                    band_in(
                        s,
                        k as u32 + 4,
                        (left, left + 3),
                        &[(left + depth, name)],
                        None,
                    );
                }
            }
        },
    );
    add(
        "T20",
        "空行を挟んで上下に並ぶ2つのフォルダ構成",
        Reads,
        vec![
            Table("B3:J7"),
            Table("B9:J13"),
            HeadersAllowed("D6", &["B4", "C5"], &["B3"]),
            HeadersAllowed("D13", &["B10", "C12"], &["B9"]),
        ],
        &|s| {
            band(s, 3, &[(2, "本番環境")], Some((2, GRAY)));
            for (k, &(column, name)) in [(2, "/"), (3, "opt"), (4, "app"), (3, "var")]
                .iter()
                .enumerate()
            {
                band(s, k as u32 + 4, &[(column, name)], None);
            }
            band(s, 9, &[(2, "検証環境")], Some((2, GRAY)));
            for (k, &(column, name)) in [(2, "/"), (3, "opt"), (3, "var"), (4, "log")]
                .iter()
                .enumerate()
            {
                band(s, k as u32 + 10, &[(column, name)], None);
            }
        },
    );
    add(
        "T21",
        "名前の右の同じ帯に注記を書いたフォルダ構成",
        Reads,
        vec![
            Table("B3:J10"),
            HeadersAllowed("E7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("E10", &["B4", "C8", "D9"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/"),
                    (3, "opt"),
                    (4, "app"),
                    (5, "run.sh"),
                    (3, "var"),
                    (4, "log"),
                    (5, "app.log"),
                ],
            );
            band(s, 7, &[(5, "run.sh"), (8, "※旧版")], None);
            band(s, 10, &[(5, "app.log"), (8, "※日次で切替")], None);
        },
    );
    add(
        "T22",
        "名前の左に[D]・[F]の文字の記号を置いたフォルダ構成",
        Reads,
        vec![
            Table("B3:J10"),
            Role("E6", "row_header"),
            Role("F7", "data"),
            HeadersAllowed("F7", &["C4", "D5", "E6"], &["B3"]),
            HeadersAllowed("F10", &["C4", "D8", "E9"], &["B3"]),
        ],
        &|s| {
            band(s, 3, &[(2, "フォルダ構成")], Some((2, GRAY)));
            for (k, &(depth, folder, name)) in [
                (0, true, "/"),
                (1, true, "opt"),
                (2, true, "app"),
                (3, false, "run.sh"),
                (1, true, "var"),
                (2, true, "log"),
                (3, false, "app.log"),
            ]
            .iter()
            .enumerate()
            {
                let mark = if folder { "[D]" } else { "[F]" };
                band(
                    s,
                    k as u32 + 4,
                    &[(depth + 2, mark), (depth + 3, name)],
                    None,
                );
            }
        },
    );
    add(
        "T23",
        "展開の「+」と「▼」が1回ずつしか現れないフォルダ構成",
        Reads,
        vec![
            HeadersAllowed("E7", &["B4", "C5", "D6"], &["B3"]),
            HeadersAllowed("E10", &["B4", "C8", "D9"], &["B3"]),
        ],
        &|s| {
            band(s, 3, &[(2, "フォルダ構成")], Some((2, GRAY)));
            let rows: [Texts; 7] = [
                &[(2, "/")],
                &[(2, "+"), (3, "opt")],
                &[(4, "app")],
                &[(5, "run.sh")],
                &[(2, "▼"), (3, "var")],
                &[(4, "log")],
                &[(5, "app.log")],
            ];
            for (k, texts) in rows.into_iter().enumerate() {
                band(s, k as u32 + 4, texts, None);
            }
        },
    );
    add(
        "T24",
        "枝の罫線文字と名前を1つのセルに書いた1列",
        // Names down one column are an outline of text, not a table.
        Reads,
        vec![Outside("B3"), Outside("B6"), Outside("B10")],
        &|s| {
            s.put("B3", "フォルダ構成", HEAD);
            for (k, name) in [
                "/",
                "├─opt",
                "│\u{3000}└─app",
                "│\u{3000}\u{3000}\u{3000}├─run.sh",
                "│\u{3000}\u{3000}\u{3000}└─app.conf",
                "└─var",
                "\u{3000}\u{3000}└─log",
            ]
            .into_iter()
            .enumerate()
            {
                s.put(&format!("B{}", k + 4), name, BODY);
            }
        },
    );
    add(
        "T25",
        "1段ごとに2列ずつずらしたフォルダ構成",
        Reads,
        vec![
            Role("F6", "row_header"),
            HeadersAllowed("H7", &["B4", "D5", "F6"], &["B3"]),
            HeadersAllowed("F9", &["B4", "D8"], &["B3"]),
        ],
        &|s| {
            stepped(
                s,
                "フォルダ構成",
                &[
                    (2, "/"),
                    (4, "opt"),
                    (6, "app"),
                    (8, "run.sh"),
                    (4, "var"),
                    (6, "log"),
                ],
            );
        },
    );
    add(
        "T26",
        "作業の階層の右に開始・終了・担当の列があるWBS",
        Reads,
        vec![
            Role("C5", "row_header"),
            Headers("I6", &["I3", "B4", "C5", "D6"]),
            Headers("H10", &["H3", "B8", "C9", "D10"]),
        ],
        &|s| {
            band_in(s, 3, (2, 6), &[], None);
            s.merge(
                "B3:F3",
                "作業",
                Look {
                    fill: Some(GRAY),
                    ..BODY
                },
            );
            for (k, heading) in ["開始", "終了", "担当"].into_iter().enumerate() {
                s.put(
                    &format!("{}3", column_name(7 + k as u32)),
                    heading,
                    Look {
                        fill: Some(GRAY),
                        ..BODY
                    },
                );
            }
            let rows: [(u32, &str, [&str; 3]); 7] = [
                (2, "要件定義", ["4/1", "4/30", "山田"]),
                (3, "業務分析", ["4/1", "4/15", "山田"]),
                (4, "現行調査", ["4/1", "4/8", "佐藤"]),
                (3, "要件整理", ["4/16", "4/30", "山田"]),
                (2, "設計", ["5/1", "6/30", "鈴木"]),
                (3, "基本設計", ["5/1", "5/31", "鈴木"]),
                (4, "画面設計", ["5/1", "5/15", "高橋"]),
            ];
            for (k, (column, name, fields)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                band_in(s, row, (2, 6), &[(column, name)], None);
                for (f, value) in fields.into_iter().enumerate() {
                    let address = format!("{}{row}", column_name(7 + f as u32));
                    s.set(&address, Body::Text(value.into()), BODY);
                }
            }
        },
    );
    add(
        "T27",
        "（対照）親の地域を先頭行だけに書いた月別の数値表",
        Reads,
        vec![
            Table("B3:F8"),
            Role("D3", "column_header"),
            Role("C5", "row_header"),
            Headers("E5", &["E3", "B4", "C5"]),
            Headers("F8", &["F3", "B7", "C8"]),
        ],
        &|s| {
            s.grid(
                "B3",
                &["地域", "都市", "4月", "5月", "6月"],
                &[
                    &["関東", "東京", "120", "130", "125"],
                    &["", "横浜", "80", "85", "90"],
                    &["", "千葉", "40", "42", "45"],
                    &["関西", "大阪", "100", "98", "105"],
                    &["", "神戸", "50", "52", "48"],
                ],
            );
        },
    );
    add(
        "T28",
        "（対照）版数が 1.0・1.1・2.0 の改訂履歴",
        Reads,
        vec![
            Table("B3:D6"),
            Role("B5", "row_header"),
            Headers("D5", &["D3", "B5"]),
            Headers("C6", &["C3", "B6"]),
        ],
        &|s| {
            s.rows("B3", &[&["版数", "改訂日", "改訂内容"]], HEAD);
            for (k, (version, date, change)) in [
                ("1.0", "2026/04/01", "初版"),
                ("1.1", "2026/05/10", "画面項目を追加"),
                ("2.0", "2026/07/01", "全面改訂"),
            ]
            .into_iter()
            .enumerate()
            {
                let row = k + 4;
                s.set(&format!("B{row}"), Body::Text(version.into()), BODY);
                s.set(&format!("C{row}"), Body::Text(date.into()), BODY);
                s.put(&format!("D{row}"), change, BODY);
            }
        },
    );
    add(
        "T29",
        "（対照）説明の続きの行を字下げした2列の定義表",
        Reads,
        vec![
            Table("B3:C8"),
            Role("B4", "row_header"),
            Role("C5", "data"),
            HeadersAllowed("C5", &["C3"], &["B4"]),
            Headers("C8", &["C3", "B8"]),
        ],
        &|s| {
            s.rows("B3", &[&["項目", "説明"]], HEAD);
            for (k, (item, text)) in [
                ("受注番号", "採番する"),
                ("", "\u{3000}※枝番は付けない"),
                ("受注日", "システム日付"),
                ("", "\u{3000}※手入力は不可"),
                ("得意先", "マスタから選択"),
            ]
            .into_iter()
            .enumerate()
            {
                let row = k + 4;
                if item.is_empty() {
                    s.set(&format!("B{row}"), Body::Blank, BODY);
                } else {
                    s.put(&format!("B{row}"), item, BODY);
                }
                s.put(&format!("C{row}"), text, BODY);
            }
        },
    );
    add(
        "T30",
        "（対照）罫線のない番号付きの章立ての本文",
        Reads,
        vec![
            Outside("B3"),
            Outside("C4"),
            Outside("C5"),
            Outside("B6"),
            Outside("C7"),
        ],
        &|s| {
            s.put("B3", "1. 目的", BARE);
            s.put("C4", "1.1 本書は受注業務の要件を定める。", BARE);
            s.put("C5", "1.2 対象は国内の受注に限る。", BARE);
            s.put("B6", "2. 用語", BARE);
            s.put("C7", "2.1 受注とは得意先からの注文をいう。", BARE);
        },
    );
    add(
        "T31",
        "（対照）■見出しの1列右から始まる項目一覧",
        Reads,
        vec![Title("B3"), Table("C4:D7"), Headers("D6", &["D4", "C6"])],
        &|s| {
            s.put("B3", "■ファイル一覧", BOLD_BARE);
            s.grid(
                "C4",
                &["ファイル名", "説明"],
                &[
                    &["order.csv", "受注データ"],
                    &["item.csv", "商品マスタ"],
                    &["ship.csv", "出荷実績"],
                ],
            );
        },
    );
    add(
        "T32",
        "全行に同じマシン名を書いた列と疎な備考列に挟まれたフォルダ構成",
        Reads,
        vec![
            Table("B3:L13"),
            Role("B7", "row_header"),
            Headers("B7", &["B3"]),
            Role("D6", "text"),
            Headers("C4", &["C3", "B4"]),
            Role("E6", "row_header"),
            Headers("E6", &["C3", "B6", "C4", "D5"]),
            Headers("F7", &["C3", "B7", "C4", "D5", "E6"]),
            Headers("F13", &["C3", "B13", "C4", "D5", "E10"]),
            Headers("L6", &["L3", "B6", "C4", "D5", "E6"]),
            // A folder at the bottom of the list is one of its row's values,
            // the note beside it standing under the folders above.
            Role("F12", "data"),
            Headers("L12", &["L3", "B12", "C4", "D5", "E10"]),
        ],
        &|s| machine_tree(s, MachineLabel::EveryRow),
    );
    add(
        "T33",
        "先頭行だけにマシン名を書いて下を空けたフォルダ構成",
        Reads,
        vec![
            Table("B3:L13"),
            Role("B4", "row_header"),
            Headers("C4", &["C3", "B4"]),
            Headers("F7", &["C3", "B4", "C4", "D5", "E6"]),
            Headers("L12", &["L3", "B4", "C4", "D5", "E10"]),
        ],
        &|s| machine_tree(s, MachineLabel::FirstRow),
    );
    add(
        "T34",
        "マシン名を縦に結合したフォルダ構成",
        Reads,
        vec![
            Table("B3:L13"),
            Role("B4", "row_header"),
            Headers("F7", &["C3", "B4", "C4", "D5", "E6"]),
            Headers("F13", &["C3", "B4", "C4", "D5", "E10"]),
        ],
        &|s| machine_tree(s, MachineLabel::Merged),
    );
    add(
        "T35",
        "マシンごとにフォルダ構成を並べた表",
        Reads,
        vec![
            Table("B3:L11"),
            Headers("C8", &["C3", "B8"]),
            Headers("F7", &["C3", "B7", "C4", "D5", "E6"]),
            Headers("F11", &["C3", "B11", "C8", "D9", "E10"]),
            Headers("L10", &["L3", "B10", "C8", "D9", "E10"]),
        ],
        &|s| {
            s.put("B3", "マシン名", HEAD);
            s.merge("C3:K3", "フォルダ構成", HEAD);
            s.put("L3", "備考", HEAD);
            let rows: [(&str, Texts, &str); 8] = [
                ("X", &[(3, "/")], ""),
                ("X", &[(3, "+"), (4, "opt")], ""),
                ("X", &[(4, "+"), (5, "app")], ""),
                ("X", &[(5, "+"), (6, "run.sh")], ""),
                ("Y", &[(3, "/")], ""),
                ("Y", &[(3, "+"), (4, "var")], ""),
                ("Y", &[(4, "+"), (5, "log")], "日次で切替"),
                ("Y", &[(5, "+"), (6, "app.log")], ""),
            ];
            for (k, (machine, texts, note)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                s.put(&format!("B{row}"), machine, BODY);
                band_in(s, row, (3, 11), texts, None);
                if note.is_empty() {
                    s.set(&format!("L{row}"), Body::Blank, BODY);
                } else {
                    s.put(&format!("L{row}"), note, BODY);
                }
            }
        },
    );
    add(
        "T36",
        "名前ごとの種別を左の列に書いたフォルダ構成",
        Reads,
        vec![
            Table("B3:K10"),
            Role("D5", "row_header"),
            Headers("F7", &["C3", "C4", "D5", "E6"]),
            Role("B7", "data"),
            Headers("B7", &["B3", "C4", "D5", "E6", "F7"]),
            Headers("D10", &["C3", "C4"]),
            Headers("F9", &["C3", "C4", "D5", "E8"]),
        ],
        &|s| {
            s.put("B3", "種別", HEAD);
            s.merge("C3:K3", "フォルダ構成", HEAD);
            let rows: [(&str, Texts); 7] = [
                ("DIR", &[(3, "/")]),
                ("DIR", &[(3, "+"), (4, "opt")]),
                ("DIR", &[(4, "+"), (5, "app")]),
                ("FILE", &[(6, "run.sh")]),
                ("DIR", &[(4, "+"), (5, "log")]),
                ("FILE", &[(6, "app.log")]),
                ("FILE", &[(4, "README")]),
            ];
            for (k, (kind, texts)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                s.put(&format!("B{row}"), kind, BODY);
                band_in(s, row, (3, 11), texts, None);
            }
        },
    );
    add(
        "T37",
        "展開記号付きの構成の右の全行に種別の列がある",
        Reads,
        vec![
            Table("B3:J10"),
            Role("J4", "data"),
            Headers("J7", &["J3", "B4", "C5", "D6", "E7"]),
            Headers("J10", &["J3", "B4", "C8", "D9", "E10"]),
        ],
        &|s| {
            s.merge("B3:I3", "フォルダ構成", HEAD);
            s.put("J3", "種別", HEAD);
            let rows: [(Texts, &str); 7] = [
                (&[(2, "/")], "DIR"),
                (&[(2, "+"), (3, "opt")], "DIR"),
                (&[(3, "+"), (4, "app")], "DIR"),
                (&[(5, "run.sh")], "FILE"),
                (&[(2, "+"), (3, "var")], "DIR"),
                (&[(3, "+"), (4, "log")], "DIR"),
                (&[(5, "app.log")], "FILE"),
            ];
            for (k, (texts, kind)) in rows.into_iter().enumerate() {
                let row = k as u32 + 4;
                band_in(s, row, (2, 9), texts, None);
                s.put(&format!("J{row}"), kind, BODY);
            }
        },
    );
    add(
        "T38",
        "フォルダの記録を2行で描き2行目に項目の値だけを書いたフォルダ構成",
        Reads,
        vec![
            Table("B3:M14"),
            Role("C5", "text"),
            Headers("M6", &["M3", "B6", "C4", "D5"]),
            Headers("E7", &["C3", "B7", "C4", "D5"]),
            Headers("E11", &["C3", "B11", "C4", "D5"]),
        ],
        &|s| machine_tree_two_lines(s, &[]),
    );
    add(
        "T39",
        "2行で描いたフォルダの名前を縦に結合したフォルダ構成",
        Reads,
        vec![
            Headers("M6", &["M3", "B6", "C4", "D5"]),
            Headers("E7", &["C3", "B7", "C4", "D5"]),
        ],
        &|s| machine_tree_two_lines(s, &["D5:D6"]),
    );
    add(
        "T40",
        "2行で描いたフォルダの展開記号と名前の欄を縦に結合したフォルダ構成",
        Reads,
        vec![
            Role("C5", "text"),
            Headers("D5", &["C3", "B5", "C4"]),
            Headers("M6", &["M3", "B6", "C4", "D5"]),
            Headers("E7", &["C3", "B7", "C4", "D5"]),
            Headers("E11", &["C3", "B11", "C4", "D5"]),
        ],
        &|s| machine_tree_two_lines(s, &["C5:C6", "D5:K6"]),
    );
    add(
        "T41",
        "最終行の下だけ罫線がない2行の記録を含むフォルダ構成",
        Reads,
        vec![
            Table("B3:M14"),
            Role("F13", "data"),
            Headers("L13", &["L3", "B13", "C4", "D5", "E11"]),
            Headers("M13", &["M3", "B13", "C4", "D5", "E11"]),
            Headers("M6", &["M3", "B6", "C4", "D5"]),
        ],
        &|s| {
            machine_tree_two_lines(s, &[]);
            s.open_bottom(14);
        },
    );
    add(
        "T42",
        "最後のフォルダの右の列に唯一の子を同じ行で書いたフォルダ構成",
        Reads,
        vec![
            Table("B3:M14"),
            Role("C5", "text"),
            Role("F14", "row_header"),
            Headers("F14", &["C3", "B14", "C4", "D5", "E11"]),
            Role("G14", "data"),
            Headers("G14", &["C3", "B14", "C4", "D5", "E11", "F14"]),
            Headers("L13", &["L3", "B13", "C4", "D5", "E11"]),
            Headers("M6", &["M3", "B6", "C4", "D5"]),
        ],
        &|s| {
            machine_tree_two_lines(s, &[]);
            text_at(s, "G14", "zzz");
        },
    );
    // R. Layouts an independent review found misread.
    add(
        "R01",
        "1列に論理名と物理名の2段の見出しを積み、記録を2行で書いた項目定義",
        Reads,
        vec![
            Table("B3:G12"),
            HeadersAllowed("C5", &["C3"], &["B5"]),
            HeadersAllowed("C6", &["C4"], &["B5"]),
            HeadersAllowed("D5", &["D3"], &["B5", "C5"]),
            HeadersAllowed("C10", &["C4"], &["B9"]),
        ],
        &|s| {
            s.merge("B3:B4", "No", HEAD);
            s.put("C3", "論理名", HEAD);
            s.put("C4", "物理名", HEAD);
            for (column, heading) in [("D", "型"), ("E", "桁"), ("F", "必須"), ("G", "備考")]
            {
                s.merge(&format!("{column}3:{column}4"), heading, HEAD);
            }
            let records: [[&str; 8]; 4] = [
                [
                    "1",
                    "受注番号",
                    "ORDER_NO",
                    "CHAR",
                    "10",
                    "○",
                    "採番テーブルから取得",
                    "",
                ],
                ["2", "受注日", "ORDER_DATE", "DATE", "", "○", "", ""],
                [
                    "3",
                    "得意先コード",
                    "CUSTOMER_CD",
                    "CHAR",
                    "6",
                    "○",
                    "M_CUSTOMER参照",
                    "削除済みは不可",
                ],
                ["4", "摘要", "REMARKS", "VARCHAR2", "200", "", "", ""],
            ];
            for (k, [no, logical, physical, kind, digits, required, note, more]) in
                records.into_iter().enumerate()
            {
                let first = k as u32 * 2 + 5;
                let second = first + 1;
                let upper = Look {
                    sides: Some([true, true, true, false]),
                    ..BODY
                };
                let lower = Look {
                    sides: Some([true, true, false, true]),
                    ..BODY
                };
                for (column, value) in [
                    ("B", no),
                    ("D", kind),
                    ("E", digits),
                    ("F", required),
                    ("G", note),
                ] {
                    s.put(&format!("{column}{first}"), value, upper);
                    s.set(&format!("{column}{second}"), Body::Blank, lower);
                }
                s.put(&format!("G{second}"), more, lower);
                s.put(&format!("C{first}"), logical, BODY);
                s.put(&format!("C{second}"), physical, BODY);
            }
        },
    );
    add(
        "R02",
        "予備の行の項目欄を横に結合した画面項目定義",
        Reads,
        vec![
            Table("B3:G8"),
            HeadersAllowed("G7", &["G3"], &["B7", "C7"]),
            HeadersAllowed("E7", &["E3"], &["B7", "C7"]),
            HeadersAllowed("D4", &["D3"], &["B4", "C4"]),
            Role("D4", "data"),
        ],
        &|s| {
            s.rows(
                "B3",
                &[&["No", "項目名", "種別", "桁", "必須", "備考"]],
                HEAD,
            );
            s.rows(
                "B4",
                &[
                    &["1", "顧客コード", "テキスト", "8", "○", ""],
                    &["2", "顧客名", "テキスト", "40", "○", ""],
                ],
                BODY,
            );
            s.put("B6", "3", BODY);
            s.merge("C6:F6", "（予備）", BODY);
            s.set("G6", Body::Blank, BODY);
            s.rows(
                "B7",
                &[
                    &["4", "電話番号", "テキスト", "13", "", "ハイフン付き"],
                    &["5", "備考欄", "テキストエリア", "400", "", ""],
                ],
                BODY,
            );
            for address in ["G4", "G5", "F7", "F8", "G8"] {
                s.set(address, Body::Blank, BODY);
            }
        },
    );
    add(
        "R03",
        "見出しの直上に表題を書いた罫線の格子のフォルダ構成",
        Reads,
        vec![
            Title("B2"),
            Role("B3", "column_header"),
            Role("C5", "row_header"),
            Headers("E7", &["B3", "B4", "C5", "D6"]),
            HeadersAllowed("F7", &["F3", "E7"], &["B4", "C5", "D6"]),
        ],
        &|s| {
            s.put(
                "B2",
                "3.1 ディレクトリ構成",
                Look {
                    sides: Some([false, false, false, true]),
                    ..BOLD_BARE
                },
            );
            s.merge("B3:E3", "フォルダ構成", HEAD);
            s.put("F3", "備考", HEAD);
            tree_grid(
                s,
                4,
                (2, 5),
                &[
                    (2, "project", "プロジェクトルート"),
                    (3, "src", "ソースコード"),
                    (4, "main", ""),
                    (5, "java", "Javaソース"),
                    (5, "resources", "設定ファイル"),
                    (4, "test", "単体テスト"),
                    (3, "docs", "設計書"),
                    (4, "design", ""),
                    (4, "manual", "利用者向け"),
                    (3, "build", "ビルドスクリプト"),
                ],
            );
        },
    );
    add(
        "R04",
        "塗りも太字もない見出しの全面格子の一覧",
        Reads,
        vec![
            Table("B3:E7"),
            Role("C3", "column_header"),
            Headers("C5", &["C3", "B5"]),
        ],
        &|s| {
            full_grid(
                s,
                "B3",
                BODY,
                &["項目", "内容", "桁", "備考"],
                &[
                    &["ファイル名", "ORDER_YYYYMMDD.csv", "", "日付は処理日"],
                    &["文字コード", "UTF-8", "", "BOMなし"],
                    &["改行コード", "CRLF", "", ""],
                    &["区切り文字", "カンマ", "1", "項目はダブルクォートで囲む"],
                ],
            );
        },
    );
    add(
        "R05",
        "塗りも太字もない見出しの格子のフォルダ構成",
        Reads,
        vec![
            Role("B2", "column_header"),
            Headers("D5", &["B2", "B3", "C4"]),
            HeadersAllowed("E5", &["E2", "D5"], &["B3", "C4"]),
        ],
        &|s| {
            s.merge("B2:D2", "フォルダ構成", BODY);
            s.put("E2", "説明", BODY);
            tree_grid(
                s,
                3,
                (2, 4),
                &[
                    (2, "output", "帳票出力ルート"),
                    (3, "daily", "日次帳票"),
                    (4, "sales", "売上日報"),
                    (4, "stock", "在庫日報"),
                    (3, "monthly", "月次帳票"),
                    (4, "summary", "月次集計"),
                ],
            );
        },
    );
    add(
        "R14",
        "塗りも太字もない、結合しない見出しの格子のフォルダ構成",
        Reads,
        vec![
            Role("B2", "column_header"),
            Headers("D5", &["B2", "B3", "C4"]),
            HeadersAllowed("E5", &["E2", "D5"], &["B3", "C4"]),
        ],
        &|s| {
            grid_row(s, 2, (2, 4), &[(2, "フォルダ構成")]);
            s.put("E2", "説明", BODY);
            tree_grid(
                s,
                3,
                (2, 4),
                &[
                    (2, "output", "帳票出力ルート"),
                    (3, "daily", "日次帳票"),
                    (4, "sales", "売上日報"),
                    (4, "stock", "在庫日報"),
                    (3, "monthly", "月次帳票"),
                    (4, "summary", "月次集計"),
                ],
            );
        },
    );
    add(
        "R15",
        "縦線が1本もなく横線だけで行を区切った、書式のない見出しのフォルダ構成",
        Limit("縦線のない横線だけの帯は、空欄が名前をつながない"),
        vec![
            Role("B2", "column_header"),
            Headers("D5", &["B2", "B3", "C4"]),
            Headers("D8", &["B2", "B3", "C7"]),
        ],
        &|s| {
            let ruled = Look {
                sides: Some([false, false, true, true]),
                ..BODY
            };
            s.put("B2", "フォルダ構成", ruled);
            s.set("C2", Body::Blank, ruled);
            s.set("D2", Body::Blank, ruled);
            s.put("E2", "説明", ruled);
            for (k, (column, name, note)) in [
                (2, "output", "帳票出力ルート"),
                (3, "daily", "日次帳票"),
                (4, "sales", "売上日報"),
                (4, "stock", "在庫日報"),
                (3, "monthly", "月次帳票"),
                (4, "summary", "月次集計"),
            ]
            .into_iter()
            .enumerate()
            {
                let row = k as u32 + 3;
                for c in 2..=4u32 {
                    let address = format!("{}{row}", column_name(c));
                    if c == column {
                        s.put(&address, name, ruled);
                    } else {
                        s.set(&address, Body::Blank, ruled);
                    }
                }
                s.put(&format!("E{row}"), note, ruled);
            }
        },
    );
    add(
        "R06",
        "1件を2行で書き、確認内容だけ2行目にもある試験仕様",
        Limit("記録の2行目に書いた値を、1行目の記録に結び付けない"),
        vec![
            Table("B3:G11"),
            HeadersAllowed("E5", &["E3", "B4"], &["C4", "D4"]),
            HeadersAllowed("E11", &["E3", "B10"], &["C10", "D10"]),
        ],
        &|s| {
            s.rows(
                "B3",
                &[&["No", "区分", "テスト内容", "確認内容", "期待結果", "結果"]],
                HEAD,
            );
            let records: [[&str; 7]; 4] = [
                [
                    "1",
                    "正常",
                    "受注登録",
                    "必須項目をすべて入力する",
                    "受注が登録される",
                    "OK",
                    "登録ボタンを押下する",
                ],
                [
                    "2",
                    "異常",
                    "必須チェック",
                    "得意先コードを未入力にする",
                    "エラーE001を表示",
                    "OK",
                    "登録ボタンを押下する",
                ],
                [
                    "3",
                    "異常",
                    "日付チェック",
                    "納期に過去日を入力する",
                    "エラーE002を表示",
                    "NG",
                    "",
                ],
                [
                    "4",
                    "境界",
                    "桁数チェック",
                    "得意先名に41桁を入力する",
                    "エラーE003を表示",
                    "",
                    "登録ボタンを押下する",
                ],
            ];
            for (k, [no, kind, test, check, expected, result, more]) in
                records.into_iter().enumerate()
            {
                let first = k as u32 * 2 + 4;
                let second = first + 1;
                for (column, value) in [
                    ("B", no),
                    ("C", kind),
                    ("D", test),
                    ("F", expected),
                    ("G", result),
                ] {
                    s.merge(&format!("{column}{first}:{column}{second}"), value, BODY);
                }
                s.put(&format!("E{first}"), check, BODY);
                if more.is_empty() {
                    s.set(&format!("E{second}"), Body::Blank, BODY);
                } else {
                    s.put(&format!("E{second}"), more, BODY);
                }
            }
        },
    );
    add(
        "R07",
        "1件を2行の枠で囲み、2行目が空の記録もあるイベント定義",
        Limit("記録の2行目に書いた値を1行目の記録に結び付けず、空の2行目で表が切れる"),
        vec![
            Table("B3:E11"),
            HeadersAllowed("D5", &["D3", "B4"], &["C4"]),
            HeadersAllowed("D10", &["D3", "B10"], &["C10"]),
        ],
        &|s| {
            s.rows("B3", &[&["No", "イベント", "処理内容", "遷移先"]], HEAD);
            let records: [[&str; 5]; 4] = [
                [
                    "1",
                    "初期表示",
                    "得意先マスタを読み込み、",
                    "-",
                    "得意先コンボに設定する。",
                ],
                [
                    "2",
                    "検索ボタン押下",
                    "入力条件で受注を検索し、",
                    "-",
                    "一覧に表示する。",
                ],
                [
                    "3",
                    "明細ダブルクリック",
                    "選択行の受注番号を引き継ぐ。",
                    "受注詳細",
                    "",
                ],
                ["4", "閉じるボタン押下", "画面を閉じる。", "メニュー", ""],
            ];
            let upper = Look {
                sides: Some([true, true, true, false]),
                ..BODY
            };
            let lower = Look {
                sides: Some([true, true, false, true]),
                ..BODY
            };
            for (k, [no, event, process, next, more]) in records.into_iter().enumerate() {
                let first = k as u32 * 2 + 4;
                let second = first + 1;
                for (column, value) in [("B", no), ("C", event), ("D", process), ("E", next)] {
                    s.put(&format!("{column}{first}"), value, upper);
                    s.set(&format!("{column}{second}"), Body::Blank, lower);
                }
                s.put(&format!("D{second}"), more, lower);
            }
        },
    );
    add(
        "R08",
        "改ページ位置で見出し行を繰り返したフォルダ構成",
        Limit("木の途中で繰り返した見出し行を、名前と読む"),
        vec![
            Role("B7", "column_header"),
            HeadersAllowed("E8", &["B3", "C4", "D5"], &["B2", "B7"]),
            HeadersAllowed("C10", &["B3"], &["B2", "B7"]),
        ],
        &|s| {
            s.merge("B2:E2", "フォルダ構成", HEAD);
            s.put("F2", "備考", HEAD);
            let rows: [(Texts, &str); 11] = [
                (&[(2, "project")], "プロジェクトルート"),
                (&[(2, "+"), (3, "src")], "ソースコード"),
                (&[(3, "+"), (4, "main")], ""),
                (&[(4, "+"), (5, "java")], "Javaソース"),
                (&[], ""),
                (&[(5, "resources")], "設定ファイル"),
                (&[(4, "test")], "単体テスト"),
                (&[(3, "docs")], "設計書"),
                (&[(3, "+"), (4, "design")], ""),
                (&[(4, "manual")], "利用者向け"),
                (&[(3, "build")], "ビルドスクリプト"),
            ];
            for (k, (texts, note)) in rows.into_iter().enumerate() {
                let row = k as u32 + 3;
                if row == 7 {
                    s.merge("B7:E7", "フォルダ構成", HEAD);
                    s.put("F7", "備考", HEAD);
                    continue;
                }
                grid_row(s, row, (2, 5), texts);
                s.put(&format!("F{row}"), note, BODY);
            }
        },
    );
    add(
        "R09",
        "記名した押印欄と一覧",
        Reads,
        vec![
            // Each row of the stamp boxes is headed by its first box.
            Role("G1", "row_header"),
            Role("G2", "row_header"),
            // The function ID after the numbers names the record; the name
            // after it is a value of it.
            Role("C6", "row_header"),
            Role("D6", "data"),
            Headers("E6", &["E5", "C6"]),
        ],
        &|s| {
            s.put("B1", "基本設計書　受注管理", BOLD_BARE);
            s.rows("G1", &[&["承認", "審査", "作成"]], BODY);
            for (column, name) in [("G", "田中"), ("H", "佐藤"), ("I", "山田")] {
                s.merge(&format!("{column}2:{column}3"), name, BODY);
            }
            s.grid(
                "B5",
                &["No", "機能ID", "機能名", "概要", "担当"],
                &[
                    &["1", "F001", "受注登録", "受注情報を登録する", "山田"],
                    &["2", "F002", "受注照会", "受注情報を検索・表示する", "佐藤"],
                    &["3", "F003", "受注取消", "受注を取り消す", "山田"],
                    &["4", "F004", "出荷指示", "出荷指示データを作成する", "鈴木"],
                ],
            );
        },
    );
    add(
        "R10",
        "最上位のフォルダの間に罫線の空行を挟むフォルダ構成",
        Reads,
        vec![Table("B2:E12"), HeadersAllowed("E10", &["E2", "B10"], &[])],
        &|s| {
            s.merge("B2:D2", "フォルダ構成", HEAD);
            s.put("E2", "備考", HEAD);
            let rows: [(Texts, &str); 10] = [
                (&[(2, "frontend")], "画面"),
                (&[(3, "components")], "部品"),
                (&[(4, "common")], ""),
                (&[], ""),
                (&[(4, "forms")], "入力部品"),
                (&[(3, "pages")], ""),
                (&[], ""),
                (&[(2, "backend")], "API"),
                (&[(3, "controllers")], ""),
                (&[(3, "models")], "データモデル"),
            ];
            for (k, (texts, note)) in rows.into_iter().enumerate() {
                let row = k as u32 + 3;
                if texts.is_empty() {
                    band_in(s, row, (2, 4), &[], None);
                } else {
                    grid_row(s, row, (2, 4), texts);
                }
                s.put(&format!("E{row}"), note, BODY);
            }
        },
    );
    add(
        "R11",
        "縦線だけで段を区切ったフォルダ構成",
        Limit("横線のない名前の列は、空欄が名前をつながない"),
        vec![
            Headers("D5", &["B2", "B3", "C4"]),
            HeadersAllowed("F7", &["F2", "D7"], &["B3", "C4", "E7"]),
            HeadersAllowed("D13", &["B2", "B11", "C12"], &[]),
        ],
        &|s| {
            let side = |l: bool, r: bool, t: bool, b: bool| Look {
                sides: Some([l, r, t, b]),
                ..BODY
            };
            s.merge("B2:D2", "フォルダ構成", HEAD);
            s.put("E2", "用途", HEAD);
            s.put("F2", "備考", HEAD);
            let rows: [(u32, &str, &str, &str); 11] = [
                (2, "/opt", "アプリ配置", ""),
                (3, "app", "", ""),
                (4, "bin", "起動スクリプト", ""),
                (4, "conf", "設定", ""),
                (4, "logs", "アプリログ", "7日保持"),
                (3, "batch", "バッチ", ""),
                (4, "input", "受信ファイル", ""),
                (4, "output", "送信ファイル", "処理後削除"),
                (2, "/var", "", ""),
                (3, "log", "", ""),
                (4, "httpd", "Webサーバログ", ""),
            ];
            for (k, (column, name, use_, note)) in rows.into_iter().enumerate() {
                let row = k as u32 + 3;
                let last = row == 13;
                // The middle column draws nothing: its cells exist only where
                // a name is written, or on the last row for its bottom line.
                for c in 2..=4u32 {
                    let look = side(c == 2, c == 4, false, last);
                    let address = format!("{}{row}", column_name(c));
                    if c == column {
                        s.put(&address, name, look);
                    } else if c != 3 || last {
                        s.set(&address, Body::Blank, look);
                    }
                }
                s.put(&format!("E{row}"), use_, side(true, true, false, last));
                s.put(&format!("F{row}"), note, side(true, true, false, last));
            }
        },
    );
    add(
        "R12",
        "罫線のない、見出しだけ塗りと太字のフォルダ構成",
        Limit("罫線のない段違いの名前は、空欄が名前をつながない"),
        vec![
            Headers("E8", &["B4", "B5", "C6", "D7"]),
            HeadersAllowed("F8", &["F4", "E8"], &["B5", "C6", "D7"]),
        ],
        &|s| {
            let plain_head = Look {
                border: false,
                ..HEAD
            };
            s.put("B2", "フォルダ構成", BOLD_BARE);
            s.merge("B4:E4", "フォルダ構成", plain_head);
            s.put("F4", "作成者", plain_head);
            s.put("G4", "備考", plain_head);
            let rows: [(&str, &str, &str, &str); 10] = [
                ("B", "project", "山田", "プロジェクトルート"),
                ("C", "src", "佐藤", "ソースコード"),
                ("D", "main", "佐藤", ""),
                ("E", "java", "鈴木", "Javaソース"),
                ("E", "resources", "鈴木", "設定ファイル"),
                ("D", "test", "佐藤", "単体テスト"),
                ("C", "docs", "田中", "設計書"),
                ("D", "design", "田中", ""),
                ("D", "manual", "伊藤", "利用者向け"),
                ("C", "build", "山田", "ビルドスクリプト"),
            ];
            for (k, (column, name, author, note)) in rows.into_iter().enumerate() {
                let row = k + 5;
                s.put(&format!("{column}{row}"), name, BARE);
                s.put(&format!("F{row}"), author, BARE);
                s.put(&format!("G{row}"), note, BARE);
            }
        },
    );
    add(
        "R13",
        "端末を縦に結合した区分の中に最上位のフォルダが複数あるフォルダ構成",
        Reads,
        vec![
            Headers("C5", &["C2", "B3"]),
            Headers("D6", &["C2", "B3", "C5"]),
            Headers("D10", &["C2", "B8", "C9"]),
        ],
        &|s| {
            s.put("B2", "端末", HEAD);
            s.merge("C2:D2", "フォルダ構成", HEAD);
            s.put("E2", "用途", HEAD);
            s.merge("B3:B7", "PC01", BODY);
            s.merge("B8:B10", "PC02", BODY);
            let rows: [(u32, &str, &str); 8] = [
                (3, "C:\\", "OS"),
                (4, "Tools", "ツール"),
                (3, "D:\\", "データ"),
                (4, "work", "作業"),
                (3, "E:\\", "バックアップ"),
                (3, "C:\\", "OS"),
                (3, "D:\\", "データ"),
                (4, "share", "共有"),
            ];
            for (k, (column, name, use_)) in rows.into_iter().enumerate() {
                let row = k as u32 + 3;
                grid_row(s, row, (3, 4), &[(column, name)]);
                s.put(&format!("E{row}"), use_, BODY);
            }
        },
    );
    add(
        "R16",
        "大区分と中区分を1つの見出しの下に縦結合し、表の下に合計を集計式で書いた機能一覧",
        Reads,
        vec![
            Table("A3:F12"),
            // 区分 heads the minor categories beside the major ones too: 出荷,
            // which has none, is merged across both columns.
            Headers("C4", &["B3", "A4"]),
            Headers("C7", &["B3", "A7"]),
            Headers("D5", &["D3", "A5"]),
            // The total labels its row, under no record.
            Role("E12", "row_header"),
            Headers("F12", &["F3", "E12"]),
        ],
        &|s| {
            s.rows("A3", &[&["機能ID", "区分"]], HEAD);
            s.set("C3", Body::Blank, HEAD);
            s.rows("D3", &[&["機能名", "画面", "工数"]], HEAD);
            let functions: [(&str, &str, &str, &str); 8] = [
                ("F-01", "受注登録", "SCR001", "12"),
                ("F-02", "受注修正", "SCR001", "5"),
                ("F-03", "受注取消", "SCR001", "3"),
                ("F-04", "受注一覧", "SCR002", "8"),
                ("F-05", "受注明細照会", "SCR003", "4"),
                ("F-06", "出荷指示作成", "BAT002", "10"),
                ("F-07", "出荷実績取込", "BAT003", "6"),
                ("F-08", "月次締め", "BAT004", "9"),
            ];
            for (k, (id, name, screen, days)) in functions.into_iter().enumerate() {
                let row = k as u32 + 4;
                s.put(&format!("A{row}"), id, BODY);
                s.rows(&format!("D{row}"), &[&[name, screen, days]], BODY);
            }
            s.merge("B4:B8", "受注", BODY);
            s.merge("C4:C6", "登録", BODY);
            s.merge("C7:C8", "照会", BODY);
            s.merge("B9:C10", "出荷", BODY);
            s.put("B11", "請求", BODY);
            s.put("C11", "締め", BODY);
            for column in ["A", "B", "C", "D"] {
                s.set(&format!("{column}12"), Body::Blank, BODY);
            }
            s.put("E12", "合計", BODY);
            s.set("F12", Body::Formula("SUM(F4:F11)".into()), BODY);
        },
    );
    add(
        "F07",
        "上部に帳票情報があり直下にプログラム一覧が続く設計書",
        Reads,
        vec![
            Table("A4:N14"),
            Role("F4", "column_header"),
            Role("B6", "row_header"),
            Role("C8", "row_header"),
            Role("D9", "row_header"),
            Headers("F6", &["F4", "A5", "B6"]),
            Present("A1"),
            Present("E14"),
        ],
        &|s| {
            s.merge("A1:D2", "プログラム関連図", HEAD);
            s.merge("E1:G1", "システム名", FILLED);
            s.merge("E2:G2", "受発注管理", BODY);
            s.merge("H1:J1", "FILE", FILLED);
            s.merge("H2:J2", "ORGPGRC", BODY);
            s.merge("K1:L1", "プログラム名", FILLED);
            s.merge("K2:L2", "JR077R", BODY);
            s.put("M1", "版数", FILLED);
            s.put("M2", "01", BODY);
            s.put("N1", "作成日", FILLED);
            s.put("N2", "2026/10/1", BODY);
            for column in 1..=14 {
                s.set(&format!("{}3", column_name(column)), Body::Blank, BODY);
            }
            s.merge("A4:E4", "英文名称", HEAD);
            s.merge("F4:H4", "日本語名称", HEAD);
            s.put("I4", "区分", HEAD);
            s.merge("J4:K4", "LIB/FILE", HEAD);
            s.put("L4", "呼出名称", HEAD);
            s.put("M4", "MenuNo", HEAD);
            s.put("N4", "変更", HEAD);
            for (row, column, code, name, kind, lib, call) in [
                (5, "A", "JR077R", "受注処理", "RPG", "MSRCLIB/QRPGSRC", ""),
                (6, "B", "JR200C", "受注照会", "CL", "MSRCLIB/QCLSRC", ""),
                (7, "B", "JR130C", "在庫確認", "CL", "MSRCLIB/QCLSRC", ""),
                (8, "C", "JR130R1", "在庫引当", "RPG", "MSRCLIB/QRPGSRC", ""),
                (9, "D", "JR200R", "明細取得", "RPG", "MSRCLIB/QRPGSRC", ""),
                (
                    10,
                    "E",
                    "JR211R",
                    "取引履歴参照",
                    "RPG",
                    "MSRCLIB/QRPGSRC",
                    "",
                ),
                (11, "E", "JR201R", "出荷確認", "RPG", "MSRCLIB/QRPGSRC", ""),
                (12, "B", "JR200R", "結果表示", "RPG", "MSRCLIB/QRPGSRC", ""),
                (
                    13,
                    "C",
                    "JR300C",
                    "通知起動",
                    "CL",
                    "MSRCLIB/QCLSRC",
                    "通知処理",
                ),
                (14, "E", "JR304R", "通知作成", "RPG", "MSRCLIB/QRPGSRC", ""),
            ] {
                s.put(&format!("{column}{row}"), code, BODY);
                s.merge(&format!("F{row}:H{row}"), name, BODY);
                s.put(&format!("I{row}"), kind, BODY);
                s.merge(&format!("J{row}:K{row}"), lib, BODY);
                if !call.is_empty() {
                    s.put(&format!("L{row}"), call, BODY);
                }
            }
        },
    );
    let mut between = cases.last().unwrap().sheet.clone();
    between.put("A3", "・対象外のプログラムは記載しない", BARE);
    cases.push(Case {
        id: "F08",
        title: "帳票情報と一覧の間に箇条書きがある",
        status: Reads,
        checks: vec![
            Present("A3"),
            Outside("A3"),
            Table("A4:N14"),
            Role("A1", "row_header"),
            Role("F4", "column_header"),
        ],
        sheet: between,
    });
    let mut inside = cases.iter().find(|c| c.id == "F07").unwrap().sheet.clone();
    inside.put("L7", "・在庫確認は任意", BARE);
    inside.put("L8", "・失敗時は再実行", BARE);
    cases.push(Case {
        id: "F09",
        title: "一覧の空き列に箇条書きがある",
        status: Reads,
        checks: vec![
            Present("L7"),
            Present("L8"),
            Outside("L7"),
            Outside("L8"),
            TableExcept("A4:N14", &["L7", "L8"]),
            Role("F4", "column_header"),
        ],
        sheet: inside,
    });
    let mut open = cases.iter().find(|c| c.id == "B27").unwrap().sheet.clone();
    open.open_bottom(8);
    cases.push(Case {
        id: "B29",
        title: "最終行の下だけ罫線がない空欄の多い定義表",
        status: Reads,
        checks: vec![
            Table("A3:G8"),
            Headers("D6", &["D3", "A6"]),
            Headers("F5", &["F3", "A5"]),
            Headers("B8", &["B3", "A8"]),
        ],
        sheet: open,
    });
    let mut unlined = cases.iter().find(|c| c.id == "B28").unwrap().sheet.clone();
    for column in 1..=3 {
        unlined.drop_line(3, column, 3);
    }
    cases.push(Case {
        id: "B30",
        title: "見出しの下に罫線がない空の押印枠を挟む押印欄",
        status: Reads,
        checks: vec![
            Table("A3:C8"),
            HeadersAllowed("B7", &["B3"], &["A7"]),
            HeadersAllowed("C8", &["C3"], &["A8"]),
        ],
        sheet: unlined,
    });
    let mut screen = Sheet::default();
    {
        let s = &mut screen;
        s.merge("A1:E4", "基本設計書", HEAD);
        s.merge("F1:P4", "基本設計書\n画面遷移図", BODY);
        for (row, label, value) in [
            (1, "作成社", "本庄 マサノリ"),
            (2, "作成日", "2021/12/9"),
            (3, "更新者", ""),
            (4, "更新日", ""),
        ] {
            s.merge(&format!("Q{row}:S{row}"), label, FILLED);
            s.merge(&format!("T{row}:W{row}"), value, BODY);
        }
        s.put("A6", "システム管理機能画面一覧", BOLD_BARE);
        for (range, label) in [
            ("A8:C8", "機能ID"),
            ("D8:I8", "機能名"),
            ("J8:P8", "画面名"),
            ("Q8:R8", "項番"),
            ("S8:W8", "対応フェーズ"),
        ] {
            s.merge(range, label, HEAD);
        }
        for (first, last, id, function, phase) in [
            (9, 10, "1-1", "ログイン/ログアウト", "第一フェーズ"),
            (11, 12, "1-2", "お問い合わせ対応状況", "第一フェーズ"),
            (13, 16, "1-3", "アカウント情報管理", "第一フェーズ"),
            (17, 19, "1-4", "お知らせ登録", "第一フェーズ"),
            (20, 24, "1-5", "ユーザー情報照会", "第二フェーズ"),
        ] {
            s.merge(&format!("A{first}:C{last}"), id, BODY);
            s.merge(&format!("D{first}:I{last}"), function, BODY);
            s.merge(&format!("S{first}:W{last}"), phase, BODY);
        }
        for (row, name) in [
            (9, "認証"),
            (10, "システム画面トップ（ホーム）"),
            (11, "お問い合わせ一覧"),
            (12, "お問い合わせ詳細"),
            (13, "お問い合わせ対応依頼完了"),
            (14, "アカウント一覧"),
            (15, "アカウント追加／編集"),
            (16, "アカウント追加／編集／削除完了"),
            (17, "お知らせ一覧"),
            (18, "お知らせ情報登録／編集入力"),
            (19, "お知らせ登録／編集／削除完了"),
            (20, "ユーザー検索条件入力"),
            (21, "ユーザー一覧"),
            (22, "ユーザー情報詳細"),
            (23, "メッセージ詳細"),
            (24, "ユーザー情報編集／削除完了"),
        ] {
            s.merge(&format!("J{row}:P{row}"), name, BODY);
            s.merge(&format!("Q{row}:R{row}"), &(row - 8).to_string(), BODY);
        }
        s.put("A27", "システム管理機能画面遷移図", BOLD_BARE);
        s.drawing = [
            anchor("B30:E31", &shape(2, "rect", "認証")),
            anchor("G30:J31", &shape(3, "rect", "システム画面トップ")),
            anchor("L30:O31", &shape(4, "rect", "お問い合わせ一覧")),
            anchor("Q30:T31", &shape(5, "rect", "お問い合わせ詳細")),
            anchor("V30:Y31", &shape(6, "rect", "対応依頼完了")),
            anchor("G34:J35", &shape(7, "rect", "アカウント一覧")),
            anchor("L34:O35", &shape(8, "rect", "アカウント追加／編集")),
            anchor("Q34:T35", &shape(9, "rect", "追加／編集／削除完了")),
            anchor(
                "F30:F30",
                &connector(10, "straightConnector1", Some((2, 3))),
            ),
            anchor(
                "K30:K30",
                &connector(11, "straightConnector1", Some((3, 4))),
            ),
            anchor(
                "P30:P30",
                &connector(12, "straightConnector1", Some((4, 5))),
            ),
            anchor(
                "U30:U30",
                &connector(13, "straightConnector1", Some((5, 6))),
            ),
            anchor(
                "K34:K34",
                &connector(14, "straightConnector1", Some((7, 8))),
            ),
            anchor(
                "P34:P34",
                &connector(15, "straightConnector1", Some((8, 9))),
            ),
        ]
        .concat();
    }
    cases.push(Case {
        id: "F10",
        title: "画面一覧表と画面遷移図を持つ基本設計書",
        status: Ambiguous("図形と一覧表の業務上の対応は構造推定だけでは確定しない"),
        checks: vec![
            Table("A1:W4"),
            Table("A8:W24"),
            Outside("A6"),
            Outside("A27"),
            Role("A8", "column_header"),
            Role("J8", "column_header"),
            Present("J9"),
            Present("S20"),
            Fact("画面遷移図の図形8個と接続6本を取得"),
        ],
        sheet: screen,
    });
    let mut framed = cases.iter().find(|c| c.id == "F10").unwrap().sheet.clone();
    enclose_screen_tables(&mut framed);
    cases.push(Case {
        id: "F11",
        title: "文書情報と画面一覧を一つの外枠で囲う",
        status: Ambiguous("外枠だけで表の意味的な境界は決まらない"),
        checks: vec![
            Table("A1:W4"),
            Table("A8:W24"),
            Outside("A6"),
            Present("J9"),
        ],
        sheet: framed,
    });
    let mut one_page = cases.iter().find(|c| c.id == "F10").unwrap().sheet.clone();
    one_page.print_area = Some("$A$1:$W$24");
    one_page.fit_one_page = true;
    cases.push(Case {
        id: "F12",
        title: "文書情報と画面一覧を一ページに印刷する",
        status: Ambiguous("印刷設定は論理表の境界を定義しない"),
        checks: vec![Table("A1:W4"), Table("A8:W24"), Outside("A6")],
        sheet: one_page,
    });
    let mut page_break = cases.iter().find(|c| c.id == "F10").unwrap().sheet.clone();
    page_break.print_area = Some("$A$1:$W$40");
    page_break.row_breaks.push(24);
    cases.push(Case {
        id: "F13",
        title: "画面一覧の直後に手動改ページを置く",
        status: Ambiguous("改ページは論理表の境界を定義しない"),
        checks: vec![Table("A1:W4"), Table("A8:W24"), Outside("A6")],
        sheet: page_break,
    });
    let mut narrower = cases.iter().find(|c| c.id == "F10").unwrap().sheet.clone();
    remap_screen_list(&mut narrower, |left, right| match (left, right) {
        (1, 3) | (4, 9) => (left, right),
        (10, 16) => (10, 13),
        (17, 18) => (14, 15),
        (19, 23) => (16, 18),
        _ => panic!("unexpected screen-list column span {left}:{right}"),
    });
    cases.push(Case {
        id: "F14",
        title: "文書情報23列に対して画面一覧を左寄せ18列に縮める",
        status: Ambiguous("横幅の差は表の論理的な所属を直接定義しない"),
        checks: vec![Table("A1:W4"), Table("A8:R24"), Role("A8", "column_header")],
        sheet: narrower,
    });
    let mut narrower_right = cases.iter().find(|c| c.id == "F14").unwrap().sheet.clone();
    remap_screen_list(&mut narrower_right, |left, right| (left + 5, right + 5));
    cases.push(Case {
        id: "F15",
        title: "文書情報23列に対して画面一覧を右寄せ18列に縮める",
        status: Ambiguous("横幅の差と配置による表の推定を確認する"),
        checks: vec![Table("A1:W4"), Table("F8:W24"), Role("F8", "column_header")],
        sheet: narrower_right,
    });
    for (source, id, title) in [
        ("F14", "F16", "左寄せ18列の一覧と23列の文書情報を外枠で囲う"),
        ("F15", "F17", "右寄せ18列の一覧と23列の文書情報を外枠で囲う"),
    ] {
        let mut framed_narrow = cases.iter().find(|c| c.id == source).unwrap().sheet.clone();
        enclose_screen_tables(&mut framed_narrow);
        cases.push(Case {
            id,
            title,
            status: Ambiguous("幅が異なる二領域と共通外枠の組合せを確認する"),
            checks: vec![
                Table("A1:W4"),
                Table(if id == "F16" { "A8:R24" } else { "F8:W24" }),
            ],
            sheet: framed_narrow,
        });
    }
    let mut two_fewer = cases.iter().find(|c| c.id == "F10").unwrap().sheet.clone();
    remap_screen_list(&mut two_fewer, |left, right| match (left, right) {
        (19, 23) => (19, 21),
        _ => (left, right),
    });
    cases.push(Case {
        id: "F18",
        title: "文書情報23列に対して画面一覧を左寄せ21列に縮める",
        status: Ambiguous("上部との差が2列の場合を確認する"),
        checks: vec![Table("A1:W4"), Table("A8:U24")],
        sheet: two_fewer,
    });
    let mut two_fewer_framed = cases.iter().find(|c| c.id == "F18").unwrap().sheet.clone();
    enclose_screen_tables(&mut two_fewer_framed);
    cases.push(Case {
        id: "F19",
        title: "23列と21列の二領域を共通の外枠で囲う",
        status: Ambiguous("2列差と共通外枠の組合せを確認する"),
        checks: vec![Table("A1:W4"), Table("A8:U24")],
        sheet: two_fewer_framed,
    });
    let mut bullet_values = Sheet::default();
    bullet_values.put("A1", "箇条書きが明細列の値になっている表", BOLD_BARE);
    bullet_values.grid(
        "A3",
        &["項番", "操作", "注意事項"],
        &[
            &["1", "登録", "・入力値を確認"],
            &["2", "照会", "・権限を確認"],
            &["3", "取消", "・履歴を残す"],
            &["4", "再送", "・重複を確認"],
            &["5", "終了", "・結果を保存"],
        ],
    );
    bullet_values.look("C4:C8", |_| BARE);
    cases.push(Case {
        id: "F20",
        title: "箇条書きが明細列の値になっている表",
        status: Limit("数値で書いた項番の列を、記録を名付ける行見出しと読まない"),
        checks: vec![Table("A3:C8"), Role("C5", "data"), Role("A5", "row_header")],
        sheet: bullet_values,
    });
    cases.extend(side_by_side_cases());
    cases
}

const BOLD_BARE: Look = Look { bold: true, ..BARE };

const BLUE: &str = "FF8EA9DB";

/// A folder tree as (depth, name), parents before their children.
const TREE: [(u32, &str); 8] = [
    (0, "/"),
    (1, "opt"),
    (2, "app"),
    (3, "run.sh"),
    (3, "app.conf"),
    (1, "var"),
    (2, "log"),
    (3, "app.log"),
];

/// Texts of a row by column number.
type Texts = &'static [(u32, &'static str)];

/// One row of an outline drawn as a band from B to J: lines along the band
/// and at its ends only, `texts` at their columns, and `fill` from its column
/// to the end of the band.
fn band(s: &mut Sheet, row: u32, texts: &[(u32, &str)], fill: Option<(u32, &'static str)>) {
    band_in(s, row, (2, 10), texts, fill);
}

/// A band like [`band`] from column `left` to column `right`.
fn band_in(
    s: &mut Sheet,
    row: u32,
    (left, right): (u32, u32),
    texts: &[(u32, &str)],
    fill: Option<(u32, &'static str)>,
) {
    for column in left..=right {
        let look = Look {
            sides: Some([column == left, column == right, true, true]),
            fill: fill.and_then(|(from, color)| (column >= from).then_some(color)),
            ..BODY
        };
        let address = format!("{}{row}", column_name(column));
        match texts.iter().find(|(c, _)| *c == column) {
            Some((_, text)) => s.put(&address, text, look),
            None => s.set(&address, Body::Blank, look),
        }
    }
}

/// The tree of [`machine_tree`] with a column of marks per record, 項目１, in
/// M, and the folder `xxx` drawn as one box over rows 5 and 6: its second
/// line holds only the machine and a second mark. `merges` merge ranges of
/// the box down, each keeping the value and look of its first cell.
fn machine_tree_two_lines(s: &mut Sheet, merges: &[&str]) {
    s.put("B3", "マシン名", HEAD);
    s.merge("C3:K3", "フォルダ構成", HEAD);
    s.put("L3", "備考", HEAD);
    s.put("M3", "項目１", HEAD);
    let rows: [(Texts, Option<u32>, &str, &str); 11] = [
        (&[(3, "/")], Some(3), "", "●"),
        (&[(3, "+"), (4, "xxx")], Some(4), "", "●"),
        (&[], Some(4), "", "×"),
        (&[(4, "+"), (5, "yyy1")], Some(5), "yyy", "●"),
        (&[(5, "+"), (6, "zzz1")], None, "", ""),
        (&[(6, "zzz2")], None, "", ""),
        (&[(6, "zzz3")], None, "", "●"),
        (&[(5, "yyy2")], Some(5), "", ""),
        (&[(5, "+"), (6, "zzz4")], None, "", ""),
        (&[(6, "zzz5")], None, "yyy", "●"),
        (&[(6, "zzz6")], None, "", ""),
    ];
    for (k, (texts, fill, note, mark)) in rows.into_iter().enumerate() {
        let row = k as u32 + 4;
        s.put(&format!("B{row}"), "X", BODY);
        band_in(s, row, (3, 11), texts, fill.map(|column| (column, BLUE)));
        for (column, text) in [("L", note), ("M", mark)] {
            let address = format!("{column}{row}");
            if text.is_empty() {
                s.set(&address, Body::Blank, BODY);
            } else {
                s.put(&address, text, BODY);
            }
        }
    }
    // One box over both lines of xxx: no line between them in the band.
    s.look("C5:K5", |look| Look {
        sides: look.sides.map(|[l, r, t, _]| [l, r, t, false]),
        ..look
    });
    s.look("C6:K6", |look| Look {
        sides: look.sides.map(|[l, r, _, b]| [l, r, false, b]),
        ..look
    });
    for range in merges {
        let (left, top, ..) = bounds(range);
        let (body, look) = s.cells[&(top, left)].clone();
        let value = match body {
            Body::Text(text) => text,
            _ => String::new(),
        };
        s.merge(range, &value, look);
    }
}

/// One row of a grid ruled on every side of every cell from column `left` to
/// `right`, `texts` at their columns and empty fields elsewhere.
fn grid_row(s: &mut Sheet, row: u32, (left, right): (u32, u32), texts: &[(u32, &str)]) {
    for column in left..=right {
        let address = format!("{}{row}", column_name(column));
        match texts.iter().find(|(c, _)| *c == column) {
            Some((_, text)) => s.put(&address, text, BODY),
            None => s.set(&address, Body::Blank, BODY),
        }
    }
}

/// A tree of names in a grid ruled on every side from row `top`, the names
/// stepped across the columns `left` to `right` and a note in the column
/// after them: (column of the name, name, note).
fn tree_grid(s: &mut Sheet, top: u32, (left, right): (u32, u32), rows: &[(u32, &str, &str)]) {
    for (k, &(column, name, note)) in rows.iter().enumerate() {
        let row = top + k as u32;
        grid_row(s, row, (left, right), &[(column, name)]);
        let address = format!("{}{row}", column_name(right + 1));
        if note.is_empty() {
            s.set(&address, Body::Blank, BODY);
        } else {
            s.put(&address, note, BODY);
        }
    }
}

/// A list ruled on every side of every cell: the header in `head` and the
/// rows below in the body look, empty fields drawn as well.
fn full_grid(s: &mut Sheet, origin: &str, head: Look, header: &[&str], rows: &[&[&str]]) {
    let (left, top) = coordinate(origin);
    for (k, text) in header.iter().enumerate() {
        s.put(
            &format!("{}{top}", column_name(left + k as u32)),
            text,
            head,
        );
    }
    for (r, row) in rows.iter().enumerate() {
        let texts: Vec<(u32, &str)> = row
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.is_empty())
            .map(|(c, t)| (left + c as u32, *t))
            .collect();
        grid_row(
            s,
            top + 1 + r as u32,
            (left, left + row.len() as u32 - 1),
            &texts,
        );
    }
}

/// How the machine name is written beside a folder tree.
#[derive(Clone, Copy, PartialEq)]
enum MachineLabel {
    EveryRow,
    FirstRow,
    Merged,
}

/// A folder tree under a heading merged over C to K, between a column of the
/// machine it is on and a column of sparse notes: `+` before the first child
/// in its parent's column, and folders filled from their name to the end.
fn machine_tree(s: &mut Sheet, machine: MachineLabel) {
    s.put("B3", "マシン名", HEAD);
    s.merge("C3:K3", "フォルダ構成", HEAD);
    s.put("L3", "備考", HEAD);
    let rows: [(Texts, Option<u32>, &str); 10] = [
        (&[(3, "/")], Some(3), ""),
        (&[(3, "+"), (4, "xxx")], Some(4), ""),
        (&[(4, "+"), (5, "yyy1")], Some(5), "yyy"),
        (&[(5, "+"), (6, "zzz1")], None, ""),
        (&[(6, "zzz2")], None, ""),
        (&[(6, "zzz3")], None, ""),
        (&[(5, "yyy2")], Some(5), ""),
        (&[(5, "+"), (6, "zzz4")], None, ""),
        (&[(6, "zzz5")], None, "yyy"),
        (&[(6, "zzz6")], None, ""),
    ];
    if machine == MachineLabel::Merged {
        s.merge("B4:B13", "X", BODY);
    }
    for (k, (texts, fill, note)) in rows.into_iter().enumerate() {
        let row = k as u32 + 4;
        let address = format!("B{row}");
        match machine {
            MachineLabel::EveryRow => s.put(&address, "X", BODY),
            MachineLabel::FirstRow if k == 0 => s.put(&address, "X", BODY),
            MachineLabel::FirstRow => s.set(&address, Body::Blank, BODY),
            MachineLabel::Merged => {}
        }
        band_in(s, row, (3, 11), texts, fill.map(|column| (column, BLUE)));
        if note.is_empty() {
            s.set(&format!("L{row}"), Body::Blank, BODY);
        } else {
            s.put(&format!("L{row}"), note, BODY);
        }
    }
}

/// The folder tree of [`machine_tree`] repeated `groups` times down one
/// heading, the machine named on every row: a large tree for measuring how
/// its reading grows.
pub fn large_machine_tree(groups: usize) -> Sheet {
    let mut s = Sheet::default();
    s.put("B3", "マシン名", HEAD);
    s.merge("C3:K3", "フォルダ構成", HEAD);
    s.put("L3", "備考", HEAD);
    let rows: [(Texts, Option<u32>); 10] = [
        (&[(3, "/")], Some(3)),
        (&[(3, "+"), (4, "xxx")], Some(4)),
        (&[(4, "+"), (5, "yyy1")], Some(5)),
        (&[(5, "+"), (6, "zzz1")], None),
        (&[(6, "zzz2")], None),
        (&[(6, "zzz3")], None),
        (&[(5, "yyy2")], Some(5)),
        (&[(5, "+"), (6, "zzz4")], None),
        (&[(6, "zzz5")], None),
        (&[(6, "zzz6")], None),
    ];
    for group in 0..groups {
        for (k, (texts, fill)) in rows.into_iter().enumerate() {
            let row = (group * rows.len() + k) as u32 + 4;
            s.put(&format!("B{row}"), "X", BODY);
            band_in(
                &mut s,
                row,
                (3, 11),
                texts,
                fill.map(|column| (column, BLUE)),
            );
            s.set(&format!("L{row}"), Body::Blank, BODY);
        }
    }
    s
}

/// Text that stays text, such as `01` or `1.0`, in a band cell.
fn text_at(s: &mut Sheet, address: &str, text: &str) {
    let (column, row) = coordinate(address);
    let look = s.cells.get(&(row, column)).map_or(BODY, |(_, look)| *look);
    s.set(address, Body::Text(text.into()), look);
}

/// A heading band and one band per row below it, each naming one cell.
fn stepped(s: &mut Sheet, heading: &str, rows: &[(u32, &str)]) {
    band(s, 3, &[(2, heading)], Some((2, GRAY)));
    for (k, &(column, name)) in rows.iter().enumerate() {
        band(s, k as u32 + 4, &[(column, name)], None);
    }
}

/// S. Two different tables side by side: touching, set one empty column
/// apart, or joined by fields, a title or a note drawn across both.
fn side_by_side_cases() -> Vec<Case> {
    use Check::*;
    use Status::*;
    let mut cases = vec![];
    let mut add = |id, title, status, checks: Vec<Check>, build: &dyn Fn(&mut Sheet)| {
        let mut sheet = Sheet::default();
        sheet.put("A1", title, BOLD_BARE);
        build(&mut sheet);
        cases.push(Case {
            id,
            title,
            status,
            checks,
            sheet,
        });
    };
    // Five columns from `left` on rows 3 to 8: quarters under halves.
    let quarters = |s: &mut Sheet, left: u32| {
        let c = |n: u32| column_name(left + n);
        s.merge(&format!("{}3:{}4", c(0), c(0)), "品名", HEAD);
        s.merge(&format!("{}3:{}3", c(1), c(2)), "上期", HEAD);
        s.merge(&format!("{}3:{}3", c(3), c(4)), "下期", HEAD);
        s.rows(&format!("{}4", c(1)), &[&["Q1", "Q2", "Q3", "Q4"]], HEAD);
        s.rows(
            &format!("{}5", c(0)),
            &[
                &["りんご", "30", "28", "35", "40"],
                &["みかん", "50", "44", "61", "70"],
                &["ぶどう", "12", "15", "9", "11"],
                &["もも", "8", "6", "10", "12"],
            ],
            BODY,
        );
    };
    // Four columns from `left` on rows 3 to 10: departments merged down over
    // their steps, and a total.
    let departments = |s: &mut Sheet, left: u32| {
        let c = |n: u32| column_name(left + n);
        s.rows(
            &format!("{}3", c(0)),
            &[&["部門", "工程", "工数", "担当"]],
            HEAD,
        );
        s.merge(&format!("{}4:{}6", c(0), c(0)), "開発", BODY);
        s.rows(
            &format!("{}4", c(1)),
            &[
                &["設計", "20", "佐藤"],
                &["実装", "35", "田中"],
                &["試験", "12", "鈴木"],
            ],
            BODY,
        );
        s.merge(&format!("{}7:{}9", c(0), c(0)), "運用", BODY);
        s.rows(
            &format!("{}7", c(1)),
            &[
                &["監視", "8", "山田"],
                &["保守", "15", "高橋"],
                &["改善", "10", "伊藤"],
            ],
            BODY,
        );
        s.rows(&format!("{}10", c(0)), &[&["合計", "", "100", ""]], BOLD);
    };
    let fruits = |s: &mut Sheet, origin: &str| {
        s.grid(
            origin,
            &["品名", "単価", "数量"],
            &[
                &["りんご", "120", "30"],
                &["みかん", "80", "50"],
                &["ぶどう", "300", "12"],
            ],
        );
    };
    // Regions merged down over their stores, rows 3 to 9.
    let regions = |s: &mut Sheet, left: u32, merges: [&str; 2]| {
        let c = |n: u32| column_name(left + n);
        s.rows(&format!("{}3", c(0)), &[&["地域", "店舗", "売上"]], HEAD);
        s.merge(merges[0], "東日本", BODY);
        s.merge(merges[1], "西日本", BODY);
        s.rows(
            &format!("{}4", c(1)),
            &[
                &["札幌", "320"],
                &["仙台", "280"],
                &["大阪", "510"],
                &["神戸", "260"],
                &["広島", "190"],
                &["福岡", "430"],
            ],
            BODY,
        );
    };
    // Departments merged down over their steps, rows 3 to 9.
    let steps = |s: &mut Sheet, left: u32| {
        let c = |n: u32| column_name(left + n);
        s.rows(&format!("{}3", c(0)), &[&["部門", "工程", "工数"]], HEAD);
        s.merge(&format!("{}4:{}6", c(0), c(0)), "開発", BODY);
        s.merge(&format!("{}7:{}9", c(0), c(0)), "運用", BODY);
        s.rows(
            &format!("{}4", c(1)),
            &[
                &["設計", "20"],
                &["実装", "35"],
                &["試験", "12"],
                &["監視", "8"],
                &["保守", "15"],
                &["改善", "10"],
            ],
            BODY,
        );
    };

    add(
        "S01",
        "1列空けて並ぶ2段見出しの表と縦結合した部門の表",
        Reads,
        vec![
            Table("A3:E8"),
            Table("G3:J10"),
            Headers("C5", &["B3", "C4", "A5"]),
            Headers("I5", &["I3", "G4", "H5"]),
            Role("I10", "data"),
        ],
        &|s| {
            quarters(s, 1);
            departments(s, 7);
        },
    );
    add(
        "S02",
        "接して並ぶ2段見出しの表と縦結合した部門の表",
        Reads,
        vec![
            Table("A3:E8"),
            Table("F3:I10"),
            Headers("C5", &["B3", "C4", "A5"]),
            Headers("H5", &["H3", "F4", "G5"]),
            Headers("H10", &["H3", "F10"]),
        ],
        &|s| {
            quarters(s, 1);
            departments(s, 6);
        },
    );
    add(
        "S03",
        "上下端がそろって接する2段見出しの2表",
        Ambiguous("値の意味を読まなければ、名前の列を2つ持つ1表とも2表とも読める"),
        vec![
            Role("B3", "column_header"),
            Role("G3", "column_header"),
            Present("A5"),
            Present("F5"),
        ],
        &|s| {
            quarters(s, 1);
            s.merge("F3:F4", "工程", HEAD);
            s.merge("G3:H3", "予定", HEAD);
            s.merge("I3:J3", "実績", HEAD);
            s.rows("G4", &[&["開始", "終了", "開始", "終了"]], HEAD);
            s.rows(
                "F5",
                &[
                    &["要件定義", "9/1", "9/10", "9/2", "9/12"],
                    &["基本設計", "9/11", "9/30", "9/13", "10/3"],
                    &["詳細設計", "10/1", "10/20", "10/4", "10/22"],
                    &["製造", "10/21", "11/30", "10/23", "12/2"],
                ],
                BODY,
            );
        },
    );
    add(
        "S04",
        "2段見出しの表の右に接する横持ちの項目表",
        Reads,
        vec![
            Table("A3:E8"),
            Table("F3:G7"),
            Headers("C5", &["B3", "C4", "A5"]),
            HeadersAllowed("G5", &["F5"], &["G3"]),
        ],
        &|s| {
            quarters(s, 1);
            for (row, (label, value)) in [
                ("案件名", "基幹更改"),
                ("担当", "佐藤"),
                ("期間", "9/1～12/28"),
                ("予算", "1200"),
                ("状態", "進行中"),
            ]
            .into_iter()
            .enumerate()
            {
                s.put(&format!("F{}", row + 3), label, HEAD);
                s.put(&format!("G{}", row + 3), value, BODY);
            }
        },
    );
    add(
        "S05",
        "2行下にずれて接する2表",
        Reads,
        vec![
            Table("A3:D7"),
            Table("E5:G9"),
            Headers("B5", &["B3", "A5"]),
            Headers("F7", &["F5", "E7"]),
        ],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.grid(
                "E5",
                &["工程", "担当", "期限"],
                &[
                    &["設計", "佐藤", "9/10"],
                    &["開発", "田中", "9/20"],
                    &["試験", "鈴木", "9/30"],
                    &["移行", "山田", "10/5"],
                ],
            );
        },
    );
    add(
        "S06",
        "それぞれ表題と合計行を持ち1列空けて並ぶ2表",
        Reads,
        vec![
            Title("A3"),
            Title("F3"),
            Table("A4:D9"),
            Table("F4:H7"),
            Headers("C6", &["C4", "A6"]),
            Headers("G6", &["G4", "F6"]),
        ],
        &|s| {
            s.put("A3", "■売上明細", BOLD_BARE);
            s.grid("A4", &ITEM_HEAD, &ITEMS);
            s.merge("A9:C9", "合計", BOLD);
            s.put("D9", "13200", BOLD);
            s.put("F3", "■工程表", BOLD_BARE);
            s.grid("F4", &["工程", "担当", "期限"], &STEPS);
        },
    );
    add(
        "S07",
        "結合した合計行を持つ表の右に接するCRUD表",
        Reads,
        vec![
            Table("A3:D8"),
            Table("E3:H9"),
            Headers("D5", &["D3", "A5"]),
            Headers("G5", &["G3", "E5"]),
        ],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            s.merge("A8:C8", "合計", BOLD);
            s.put("D8", "13200", BOLD);
            s.rows("E3", &[&["機能", "顧客", "受注", "在庫"]], HEAD);
            for (row, line) in [
                ["顧客登録", "C", "", ""],
                ["受注入力", "R", "C", "U"],
                ["出荷指示", "", "U", "U"],
                ["在庫照会", "", "", "R"],
                ["請求締め", "R", "R", ""],
                ["顧客削除", "D", "", ""],
            ]
            .into_iter()
            .enumerate()
            {
                for (column, value) in line.into_iter().enumerate() {
                    let address = format!("{}{}", column_name(5 + column as u32), row + 4);
                    s.put(&address, value, BODY);
                }
            }
        },
    );
    add(
        "S08",
        "先頭2列の見出しが同じで高さの違う番号付きの2表が接する",
        Reads,
        vec![
            Table("A3:C6"),
            Table("D3:F8"),
            Role("D3", "column_header"),
            Role("F5", "data"),
        ],
        &|s| {
            s.grid(
                "A3",
                &["No", "名称", "単価"],
                &[
                    &["1", "ねじ", "10"],
                    &["2", "ボルト", "25"],
                    &["3", "ナット", "8"],
                ],
            );
            s.grid(
                "D3",
                &["No", "名称", "担当"],
                &[
                    &["1", "受付", "佐藤"],
                    &["2", "審査", "田中"],
                    &["3", "承認", "鈴木"],
                    &["4", "発送", "山田"],
                    &["5", "請求", "高橋"],
                ],
            );
        },
    );
    add(
        "S09",
        "3段見出しの表の最下段の見出し行に右の表の見出しが接する",
        Reads,
        vec![
            Table("A3:E9"),
            Table("F5:H9"),
            Headers("C7", &["B3", "B4", "C5", "A7"]),
            Headers("G7", &["G5", "F7"]),
        ],
        &|s| {
            s.merge("A3:A5", "品名", HEAD);
            s.merge("B3:E3", "2026年", HEAD);
            s.merge("B4:C4", "上期", HEAD);
            s.merge("D4:E4", "下期", HEAD);
            s.rows("B5", &[&["Q1", "Q2", "Q3", "Q4"]], HEAD);
            s.rows(
                "A6",
                &[
                    &["りんご", "30", "28", "35", "40"],
                    &["みかん", "50", "44", "61", "70"],
                    &["ぶどう", "12", "15", "9", "11"],
                    &["もも", "8", "6", "10", "12"],
                ],
                BODY,
            );
            s.grid(
                "F5",
                &["倉庫", "在庫", "発注点"],
                &[
                    &["東京", "120", "50"],
                    &["大阪", "80", "40"],
                    &["名古屋", "60", "30"],
                    &["福岡", "40", "20"],
                ],
            );
        },
    );
    add(
        "S10",
        "罫線だけの空き列を挟んで並ぶ2表",
        Reads,
        vec![
            Table("A3:D7"),
            Table("F3:H8"),
            Headers("C5", &["C3", "A5"]),
            Headers("G5", &["G3", "F5"]),
        ],
        &|s| {
            s.grid("A3", &ITEM_HEAD, &ITEMS);
            for row in 3..=8 {
                s.put(&format!("E{row}"), "", BODY);
            }
            s.grid(
                "F3",
                &["工程", "担当", "期限"],
                &[
                    &["設計", "佐藤", "9/10"],
                    &["開発", "田中", "9/20"],
                    &["試験", "鈴木", "9/30"],
                    &["移行", "山田", "10/5"],
                    &["保守", "高橋", "10/31"],
                ],
            );
        },
    );
    add(
        "S11",
        "見出しの色が違い上下端がそろって接する列",
        // A fill of their own does not part the columns from the grid.
        Reads,
        vec![
            Table("A3:F7"),
            HeadersAllowed("C5", &["C3", "A5"], &["B5"]),
            HeadersAllowed("F5", &["F3", "A5"], &["B5"]),
        ],
        &|s| {
            s.grid(
                "A3",
                &["社員ID", "氏名", "部署"],
                &[
                    &["E001", "佐藤", "総務"],
                    &["E002", "田中", "経理"],
                    &["E003", "鈴木", "営業"],
                    &["E004", "山田", "開発"],
                ],
            );
            let gray = Look {
                fill: Some(GRAY),
                ..HEAD
            };
            s.rows("D3", &[&["資格コード", "資格名", "取得日"]], gray);
            s.rows(
                "D4",
                &[
                    &["Q01", "基本情報", "2019/4"],
                    &["Q02", "応用情報", "2020/10"],
                    &["Q03", "簿記2級", "2021/6"],
                    &["Q04", "TOEIC", "2022/1"],
                ],
                BODY,
            );
        },
    );
    add(
        "S12",
        "同じ書式で上下端がそろって接する単純な2表",
        Ambiguous("値の意味を読まなければ、6列の1表とも3列の2表とも読める"),
        vec![
            Role("A3", "column_header"),
            Role("D3", "column_header"),
            Present("A6"),
            Present("F6"),
        ],
        &|s| {
            s.grid("A3", &["工程", "担当", "期限"], &STEPS);
            fruits(s, "D3");
        },
    );
    add(
        "S13",
        "Excelテーブルの右に接する書式だけの表",
        Reads,
        vec![
            Table("A3:D7"),
            Table("E3:G6"),
            Headers("B5", &["B3", "A5"]),
            Headers("F5", &["F3", "E5"]),
        ],
        &|s| {
            s.rows("A3", &[&ITEM_HEAD], BODY);
            s.rows("A4", &ITEMS, BODY);
            s.table = Some("A3:D7");
            s.grid("E3", &["工程", "担当", "期限"], &STEPS);
        },
    );
    add(
        "S14",
        "区切りの違う縦結合の行見出しを持ち上下端がそろって接する2表",
        Reads,
        vec![
            Table("A3:C9"),
            Table("D3:F9"),
            Headers("C5", &["C3", "A4", "B5"]),
            Headers("F7", &["F3", "D6", "E7"]),
        ],
        &|s| {
            steps(s, 1);
            regions(s, 4, ["D4:D5", "D6:D9"]);
        },
    );
    add(
        "S15",
        "左の縦結合の行見出しが右の区切りをまたいで接する2表",
        Reads,
        vec![
            Table("A3:C9"),
            Table("D3:F9"),
            Headers("F5", &["F3", "D4", "E5"]),
        ],
        &|s| {
            regions(s, 1, ["A4:A5", "A6:A9"]);
            steps(s, 4);
        },
    );
    add(
        "S16",
        "右の表が高く見出しを縦結合し、左の表が最下段の見出し行から始まる",
        Reads,
        vec![
            Table("A5:C8"),
            Table("D3:G8"),
            Headers("B7", &["B5", "A7"]),
            Headers("F7", &["E3", "F4", "D7"]),
        ],
        &|s| {
            s.grid(
                "A5",
                &["工程", "担当", "期限"],
                &[
                    &["設計", "佐藤", "9/10"],
                    &["開発", "田中", "9/20"],
                    &["試験", "鈴木", "9/30"],
                ],
            );
            s.merge("D3:D4", "品名", HEAD);
            s.merge("E3:F3", "上期", HEAD);
            s.merge("G3:G4", "備考", HEAD);
            s.rows("E4", &[&["Q1", "Q2"]], HEAD);
            s.rows(
                "D5",
                &[
                    &["りんご", "30", "28", "特売"],
                    &["みかん", "50", "44", "通常"],
                    &["ぶどう", "12", "15", "通常"],
                    &["もも", "8", "6", "限定"],
                ],
                BODY,
            );
        },
    );
    add(
        "S17",
        "3つの表が接して並ぶ",
        Reads,
        vec![
            Table("A3:C6"),
            Table("D3:F8"),
            Table("G3:I7"),
            Headers("E5", &["E3", "D5"]),
            Headers("H5", &["H3", "G5"]),
        ],
        &|s| {
            s.grid("A3", &["工程", "担当", "期限"], &STEPS);
            s.grid(
                "D3",
                &["品名", "単価", "数量"],
                &[
                    &["りんご", "120", "30"],
                    &["みかん", "80", "50"],
                    &["ぶどう", "300", "12"],
                    &["もも", "250", "8"],
                    &["なし", "200", "5"],
                ],
            );
            s.grid(
                "G3",
                &["拠点", "人数", "責任者"],
                &[
                    &["東京", "12", "山田"],
                    &["大阪", "8", "高橋"],
                    &["名古屋", "5", "伊藤"],
                    &["福岡", "4", "渡辺"],
                ],
            );
        },
    );
    add(
        "S18",
        "1列空けた2表の上に両方にまたがる罫線付きの結合表題",
        Reads,
        vec![
            Title("A2"),
            Describes("A2", "A5"),
            Describes("A2", "H5"),
            Table("A3:E8"),
            Table("G3:J10"),
            Headers("C5", &["B3", "C4", "A5"]),
            Headers("I5", &["I3", "G4", "H5"]),
        ],
        &|s| {
            s.merge("A2:J2", "部門別集計", BOLD);
            quarters(s, 1);
            departments(s, 7);
        },
    );
    // Two tables one empty column apart, ending on the same row, joined
    // by what is drawn in that column or across it.
    let pair = |s: &mut Sheet| {
        s.grid("A3", &["工程", "担当", "期限"], &STEPS);
        fruits(s, "E3");
    };
    let pair_read = || {
        vec![
            Table("A3:C6"),
            Table("E3:G6"),
            Headers("C5", &["C3", "A5"]),
            Headers("G5", &["G3", "E5"]),
        ]
    };
    add(
        "S19",
        "1列空けた2表の見出しの塗りが空き列まで続く",
        Reads,
        pair_read(),
        &|s| {
            pair(s);
            s.put("D3", "", HEAD);
        },
    );
    add(
        "S20",
        "1列空けた上下端のそろう2表の間の空き列にも罫線",
        Reads,
        pair_read(),
        &|s| {
            pair(s);
            for row in 3..=6 {
                s.put(&format!("D{row}"), "", BODY);
            }
        },
    );
    add(
        "S21",
        "1列空けた2表の直下に両方にまたがる罫線付きの注記",
        Reads,
        // The note starts under the left table and names its 担当.
        pair_read()
            .into_iter()
            .chain([Describes("A7", "A4")])
            .collect(),
        &|s| {
            pair(s);
            s.merge("A7:G7", "※ 担当は9月時点", BODY);
        },
    );
    add(
        "S22",
        "番号列の2表が罫線の空き列を挟み上下端がそろう",
        Reads,
        vec![Table("A3:C6"), Table("E3:G6")],
        &|s| {
            s.grid(
                "A3",
                &["No", "名称", "単価"],
                &[
                    &["1", "ねじ", "10"],
                    &["2", "ボルト", "25"],
                    &["3", "ナット", "8"],
                ],
            );
            for row in 3..=6 {
                s.put(&format!("D{row}"), "", BODY);
            }
            s.grid(
                "E3",
                &["No", "工程", "担当"],
                &[
                    &["1", "受付", "佐藤"],
                    &["2", "審査", "田中"],
                    &["3", "承認", "鈴木"],
                ],
            );
        },
    );
    add(
        "S23",
        "（対照）見出し1段目が一部の列だけで、残りの列の上段は罫線の空欄",
        Reads,
        vec![Table("A3:E7"), Headers("D5", &["C3", "D4", "A5"])],
        &|s| {
            s.put("A3", "", HEAD);
            s.put("B3", "", HEAD);
            s.merge("C3:E3", "第1四半期", HEAD);
            s.grid(
                "A4",
                &["品名", "単位", "4月", "5月", "6月"],
                &[
                    &["りんご", "箱", "30", "28", "35"],
                    &["みかん", "箱", "50", "44", "61"],
                    &["ぶどう", "房", "12", "15", "9"],
                ],
            );
        },
    );
    add(
        "S24",
        "（対照）グループ見出しの下に名前の列を含む2段見出しの1表",
        Reads,
        vec![
            Table("A3:F7"),
            HeadersAllowed("E6", &["D3", "E4", "A6"], &["B6"]),
        ],
        &|s| {
            s.merge("A3:A4", "社員ID", HEAD);
            s.merge("B3:B4", "氏名", HEAD);
            s.merge("C3:C4", "部署", HEAD);
            s.merge("D3:F3", "保有資格", HEAD);
            s.rows("D4", &[&["資格名", "取得日", "更新"]], HEAD);
            s.rows(
                "A5",
                &[
                    &["E001", "佐藤", "総務", "基本情報", "2019/4", "不要"],
                    &["E002", "田中", "経理", "簿記2級", "2020/6", "不要"],
                    &["E003", "鈴木", "営業", "TOEIC", "2022/1", "要"],
                ],
                BODY,
            );
        },
    );
    add(
        "S25",
        "（対照）多段見出しの3段目だけ塗りの違う、縦結合の行見出しを持つ1表",
        Reads,
        vec![Table("A3:G9"), Role("D5", "column_header")],
        &|s| {
            let light = Look {
                bold: false,
                fill: Some(GRAY),
                ..HEAD
            };
            s.merge("A3:A5", "系統", HEAD);
            s.merge("B3:B5", "状態", HEAD);
            s.merge("C3:D3", "80℃未満", HEAD);
            s.merge("E3:F3", "80℃以上", HEAD);
            s.merge("G3:G4", "例外", HEAD);
            s.rows("C4", &[&["低圧", "高圧", "低圧", "高圧"]], HEAD);
            s.rows("C5", &[&["処置", "処置", "処置", "処置", "処置"]], light);
            s.merge("A6:A7", "冷却系", BODY);
            s.merge("A8:A9", "供給系", BODY);
            s.rows(
                "B6",
                &[
                    &["自動", "継続", "監視", "減速", "停止", "判断"],
                    &["手動", "継続", "監視", "減速", "停止", "判断"],
                    &["自動", "継続", "監視", "減速", "停止", "判断"],
                    &["手動", "継続", "監視", "減速", "停止", "判断"],
                ],
                BODY,
            );
        },
    );
    cases
}
