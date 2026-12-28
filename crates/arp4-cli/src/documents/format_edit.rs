//! The format of a range of cells of an Excel worksheet, changed as a
//! `format_cells` operation in mappings.yml after a trial write of every
//! pending change: a format copied from a cell, alignment, font emphasis,
//! fill, borders, number format, row heights, column widths and merges.
//! Values stay as they are.
use super::copy_edit::CopyPlaces;
use super::sheet_edit::{base_changed, rejection};
use super::*;

pub struct FormatRequest {
    pub sheet: String,
    /// The cells, as the operations recorded before leave them.
    pub range: String,
    /// The cell whose whole format the range takes.
    pub from: Option<String>,
    pub wrap: Option<bool>,
    pub shrink: Option<bool>,
    pub horizontal: Option<String>,
    pub vertical: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub strike: Option<bool>,
    /// `none`, `single` or `double`.
    pub underline: Option<String>,
    /// `RRGGBB`, or `none` for no fill.
    pub fill: Option<String>,
    pub number_format: Option<String>,
    /// Lines as `edges:style[:RRGGBB]`, in the order they are drawn.
    pub borders: Vec<String>,
    /// Points, or `auto` for the height Excel fits to the text.
    pub row_height: Option<String>,
    pub column_width: Option<f64>,
    /// Merge the range, or take apart the merges inside it.
    pub merge: Option<bool>,
    pub id: Option<String>,
    pub reason: String,
    /// The content fingerprint the edit was planned against.
    pub base: Option<String>,
    pub dry_run: bool,
}

impl FormatRequest {
    pub(super) fn header(&self) -> SheetOperation<'_> {
        SheetOperation {
            sheet: &self.sheet,
            kind: "format_cells",
            prefix: "format",
            id: self.id.as_deref(),
            reason: &self.reason,
            base: self.base.as_deref(),
            dry_run: self.dry_run,
        }
    }

    /// Writes what the request sets into its operation.
    pub(super) fn settings(&self, operation: &mut Value) -> Result<()> {
        operation["range"] = json!(self.range);
        if let Some(code) = &self.number_format {
            excel::number_format::check(code)
                .map_err(|error| rejection("invalid_format", format!("{error:#}")))?;
        }
        for (key, value) in [
            ("from", self.from.as_ref().map(|v| json!(v))),
            ("wrap", self.wrap.map(|v| json!(v))),
            ("shrink", self.shrink.map(|v| json!(v))),
            ("horizontal", self.horizontal.as_ref().map(|v| json!(v))),
            ("vertical", self.vertical.as_ref().map(|v| json!(v))),
            ("column_width", self.column_width.map(|v| json!(v))),
            ("merge", self.merge.map(|v| json!(v))),
            ("bold", self.bold.map(|v| json!(v))),
            ("italic", self.italic.map(|v| json!(v))),
            ("strike", self.strike.map(|v| json!(v))),
            ("underline", self.underline.as_ref().map(|v| json!(v))),
            (
                "number_format",
                self.number_format.as_ref().map(|v| json!(v)),
            ),
        ] {
            if let Some(value) = value {
                operation[key] = value;
            }
        }
        if let Some(fill) = &self.fill {
            operation["fill"] = json!(if fill == "none" {
                fill.clone()
            } else {
                color(fill, "--fill")?
            });
        }
        if !self.borders.is_empty() {
            let lines = self
                .borders
                .iter()
                .map(|line| border_line(line))
                .collect::<Result<Vec<_>>>()?;
            operation["borders"] = json!(lines);
        }
        if let Some(height) = &self.row_height {
            operation["row_height"] = if height == "auto" {
                json!("auto")
            } else {
                json!(height.parse::<f64>().map_err(|_| {
                    rejection("invalid_format", "--row-height must be points or auto")
                })?)
            };
        }
        Ok(())
    }
}

/// A color given as `RRGGBB`, in capitals as Excel writes it.
fn color(text: &str, option: &str) -> Result<String> {
    let upper = text.trim_start_matches('#').to_ascii_uppercase();
    if upper.len() == 6 && upper.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(upper)
    } else {
        Err(rejection(
            "invalid_format",
            format!("{option} takes a color as RRGGBB, such as D9D9D9; {text} is none"),
        ))
    }
}

/// A line of `--border` (`edges:style[:RRGGBB]`) as format_cells records it.
fn border_line(text: &str) -> Result<Value> {
    const EDGES: [&str; 9] = [
        "all",
        "outline",
        "inside",
        "horizontal",
        "vertical",
        "top",
        "bottom",
        "left",
        "right",
    ];
    const STYLES: [&str; 14] = [
        "none",
        "thin",
        "medium",
        "thick",
        "dashed",
        "dotted",
        "double",
        "hair",
        "mediumDashed",
        "dashDot",
        "mediumDashDot",
        "dashDotDot",
        "mediumDashDotDot",
        "slantDashDot",
    ];
    let mut parts = text.split(':');
    let (Some(edges), Some(style)) = (parts.next(), parts.next()) else {
        return Err(rejection(
            "invalid_format",
            format!("--border {text} must be edges:style[:RRGGBB], such as outline:thin"),
        ));
    };
    if !EDGES.contains(&edges) {
        return Err(rejection(
            "invalid_format",
            format!("--border edges {edges} must be one of {}", EDGES.join(", ")),
        ));
    }
    if !STYLES.contains(&style) {
        return Err(rejection(
            "invalid_format",
            format!(
                "--border style {style} must be one of {}",
                STYLES.join(", ")
            ),
        ));
    }
    let mut line = json!({"edges":edges,"style":style});
    if let Some(color_text) = parts.next() {
        line["color"] = json!(color(color_text, "--border")?);
    }
    if parts.next().is_some() {
        return Err(rejection(
            "invalid_format",
            format!("--border {text} must be edges:style[:RRGGBB]"),
        ));
    }
    Ok(line)
}

/// The columns each merge of the original's worksheets spans, by sheet and
/// the cell it starts at.
pub(super) type MergeWidths = HashMap<String, HashMap<String, u32>>;

pub(super) fn merge_widths(inspected: &Inspection) -> Result<MergeWidths> {
    let mut widths = MergeWidths::default();
    for sheet in &inspected.extraction.sheets {
        let own = widths
            .entry(string(&sheet["name"])?.to_owned())
            .or_default();
        for merge in sheet["merges"].as_array().into_iter().flatten() {
            if let Some((first, last)) = merge.as_str().and_then(|merge| merge.split_once(':')) {
                own.insert(
                    first.to_ascii_uppercase(),
                    excel::coordinate(last)?.0 - excel::coordinate(first)?.0 + 1,
                );
            }
        }
    }
    Ok(widths)
}

/// A warning when the --from of `edit`, one cell or the merge it heads, is
/// narrower than its range: every cell of the range takes that one cell's
/// format, as the columns of a row copied cell by cell do not. Read on the
/// original's merges, as the addresses stand before any operation.
pub(super) fn wider_than(widths: &MergeWidths, edit: &FormatRequest) -> Result<Option<String>> {
    let (Some(from), range) = (&edit.from, &edit.range) else {
        return Ok(None);
    };
    if from.contains(':') {
        return Ok(None);
    }
    let (left, right) = match range.split_once(':') {
        Some((first, last)) => (excel::coordinate(first)?.0, excel::coordinate(last)?.0),
        None => return Ok(None),
    };
    excel::coordinate(from)?;
    let width = widths
        .get(&edit.sheet)
        .and_then(|own| own.get(&from.to_ascii_uppercase()))
        .copied()
        .unwrap_or(1);
    if right - left < width {
        return Ok(None);
    }
    Ok(Some(format!(
        "--from {from} gave every cell of {range} the format of {from} alone, its alignment and lines included: the columns of a row keep their own formats only when copied cell by cell. To give rows the formats and merges of other rows column by column, take this operation back (documents operations remove) and use documents cells copy --formats-only --range <the rows to copy> --to <the first cell of the rows>; to add records to a table, documents rows insert --style-from <its rows>"
    )))
}

impl FormatRequest {
    /// Whether the merges its range takes part of are formatted whole: lines
    /// around part of a merged cell would part it, and Excel selects a merged
    /// cell whole. The top left cell holds what else a merged cell shows.
    pub(super) fn takes_whole_merges(&self) -> bool {
        !self.borders.is_empty() && self.merge.is_none()
    }
}

/// Gives `operation` the range `edit` names with the whole of the merges it
/// takes part of in `places`, and tells the range where that widens it. One
/// recorded as given (`existing`) before a merge was made there stays it.
pub(super) fn widen(
    edit: &FormatRequest,
    operation: &mut Value,
    existing: Option<&Value>,
    places: &CopyPlaces,
) -> Result<Option<Value>> {
    if !edit.takes_whole_merges() || existing == Some(operation) {
        return Ok(None);
    }
    let Some(range) = places.widened(&edit.range)? else {
        return Ok(None);
    };
    operation["range"] = json!(range);
    Ok(Some(json!({"given":edit.range,"formatted":range,
        "detail":format!("{} takes part of a merged range, so the lines go around the whole merge, as Excel selects a merged cell whole", edit.range)})))
}

/// What every Excel sheet operation request gives besides its settings.
pub(super) struct SheetOperation<'a> {
    pub(super) sheet: &'a str,
    pub(super) kind: &'a str,
    /// The start of a generated operation ID.
    pub(super) prefix: &'a str,
    pub(super) id: Option<&'a str>,
    pub(super) reason: &'a str,
    pub(super) base: Option<&'a str>,
    pub(super) dry_run: bool,
}

impl SheetOperation<'_> {
    /// The operation `id` with what every operation says, before its settings.
    pub(super) fn operation(&self, id: &str) -> Value {
        json!({"id":id,"sheet":self.sheet,"reason":self.reason,"kind":self.kind})
    }
}

/// The refusal of a worksheet that is none of `names`.
pub(super) fn sheet_not_found(sheet: &str, names: &[Value]) -> anyhow::Error {
    Rejection(json!({"code":"sheet_not_found","message":format!("no worksheet {sheet} in this workbook"),"sheets":names})).into()
}

/// The operation ID given with --id, when it is one.
pub(super) fn given_id(id: &str) -> Result<String> {
    identifier(id).map_err(|_| {
        rejection(
            "invalid_operation_id",
            format!("--id {id} must match ^[a-zA-Z0-9][a-zA-Z0-9_-]*$"),
        )
    })?;
    Ok(id.to_owned())
}

/// The report of `operation` given under the ID of `existing`: unchanged when
/// it is that one again, refused when it says otherwise.
pub(super) fn recorded_again(existing: &Value, operation: &Value) -> Result<Value> {
    if existing == operation {
        return Ok(json!({"state":"unchanged","operation":operation}));
    }
    let id = operation["id"].as_str().unwrap_or_default();
    Err(Rejection(json!({"code":"operation_id_conflict","message":format!("operation {id} is already recorded with other settings; choose another --id, or omit --id to have one generated"),"recorded":existing})).into())
}

/// The `content` of [`Store::record_sheet_operation`] for an operation that
/// changes no content: the original alone.
pub(super) fn unchanged_content(
    _: &Path,
    _: &Inspection,
    _: &[Value],
    _: &mut Planned,
) -> Result<Value> {
    Ok(json!({}))
}

impl Store {
    /// Records a change of the format of a range of cells of an adopted
    /// workbook, or of the proposal of `id`, once a trial write of every
    /// pending change with it succeeds.
    pub fn format_cells(&self, id: &str, proposal: bool, edit: &FormatRequest) -> Result<Value> {
        let mut wide = None;
        let mut widened = None;
        let mut report = self.record_sheet_operation(
            id,
            proposal,
            &edit.header(),
            |inspected, operation| {
                if edit.from.is_some() {
                    wide = wider_than(&merge_widths(inspected)?, edit)?;
                }
                edit.settings(operation)?;
                if edit.takes_whole_merges() {
                    let places = CopyPlaces::new(inspected, &edit.sheet)?;
                    let recorded = array(&inspected.mappings["operations"])?;
                    let existing = recorded.iter().find(|held| held["id"] == operation["id"]);
                    widened = widen(edit, operation, existing, &places)?;
                }
                Ok(())
            },
            |values, inspected| {
                excel::parse_format_operations(values, &inspected.extraction.sheets).map(|_| ())
            },
            unchanged_content,
        )?;
        if let Some(warning) = wide {
            report["warnings"] = json!([warning]);
        }
        if let Some(widened) = widened {
            report["range_widened"] = widened;
        }
        Ok(report)
    }

    /// Inspects the document in `dir` for an operation of `kind` on its
    /// workbook, planned against `base` when given: one that fails check, no
    /// workbook, or one whose original changed takes none.
    pub(super) fn open_for_operations(
        &self,
        dir: &Path,
        kind: &str,
        base: Option<&str>,
    ) -> Result<Inspection> {
        let inspected = self.inspect(dir, false).map_err(|error| {
            rejection(
                "invalid_document",
                format!("the document fails check before the edit; fix that first: {error:#}"),
            )
        })?;
        if let Some(base) = base
            && base != inspected.fingerprint
        {
            return Err(base_changed(&inspected));
        }
        let format = Path::new(string(&inspected.meta["source"]["path"])?)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !crate::document_source::is_excel(&format) {
            return Err(rejection(
                "unsupported_format",
                format!("{kind} operations apply to Excel workbooks only"),
            ));
        }
        if !inspected.source_current {
            return Err(rejection(
                "source_changed",
                "the original changed or is missing; re-import it before editing",
            ));
        }
        Ok(inspected)
    }

    /// The inspection of the document in `dir` with the files `planned`,
    /// once every pending change is written to a scratch copy of its
    /// original, as export will write them.
    pub(super) fn try_operations(&self, dir: &Path, planned: &Planned) -> Result<Inspection> {
        let checked = self
            .inspect_with(dir, false, planned)
            .map_err(|error| rejection("validation_failed", format!("{error:#}")))?;
        let source = under(&self.root, string(&checked.meta["source"]["path"])?)?;
        let book = Source::open(&source)?;
        let writeback = self
            .writeback(dir, &checked, &book)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        let stage = Stage::new_in(&under(&self.arp, "cache/export")?, &self.arp)?;
        let preview = stage
            .path()
            .join(source.file_name().context("missing filename")?);
        book.patch(&preview, &writeback.edits(&checked)?)
            .map_err(|error| rejection("writeback_refused", format!("{error:#}")))?;
        Ok(checked)
    }

    /// Records the Excel sheet operation of `header` with the `settings` it
    /// takes on an adopted workbook, or on the proposal of `id`, once the
    /// operations `parse` reads them and a trial write of every pending
    /// change with it succeeds. `content` writes into the files planned the
    /// content and layout the operations change, if any, and gives what the
    /// report adds of it.
    pub(super) fn record_sheet_operation(
        &self,
        id: &str,
        proposal: bool,
        header: &SheetOperation<'_>,
        settings: impl FnOnce(&Inspection, &mut Value) -> Result<()>,
        parse: impl FnOnce(&[Value], &Inspection) -> Result<()>,
        content: impl FnOnce(&Path, &Inspection, &[Value], &mut Planned) -> Result<Value>,
    ) -> Result<Value> {
        let dir = self.structure_dir(id, proposal)?;
        let inspected = self.open_for_operations(&dir, header.kind, header.base)?;
        if header.reason.trim().is_empty() {
            return Err(rejection("invalid_reason", "--reason must not be empty"));
        }
        let sheets = &inspected.extraction.sheets;
        if !sheets.iter().any(|sheet| sheet["name"] == header.sheet) {
            let names: Vec<_> = sheets.iter().map(|sheet| sheet["name"].clone()).collect();
            return Err(sheet_not_found(header.sheet, &names));
        }
        let mappings_path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&mappings_path)?;
        let recorded = array(&mappings["operations"])?.clone();
        // The layout keeps the shifts of cells applied before, whose IDs
        // name the cells they inserted.
        let mut reserved = recorded.clone();
        if matches!(header.kind, "insert_cells" | "delete_cells") {
            reserved.extend(identity::applied_operations(&dir)?);
        }
        let op_id = match header.id {
            Some(op) => given_id(op)?,
            None => next_operation_id(&reserved, header.prefix),
        };
        let uses = |operations: &[Value]| operations.iter().any(|o| o["id"] == op_id.as_str());
        if uses(&reserved) && !uses(&recorded) {
            return Err(super::sheet_edit::applied_id(&op_id));
        }
        let mut operation = header.operation(&op_id);
        settings(&inspected, &mut operation)?;
        if let Some(existing) = recorded.iter().find(|o| o["id"] == op_id.as_str()) {
            let mut report = recorded_again(existing, &operation)?;
            report["content"] = json!(inspected.fingerprint);
            return Ok(report);
        }
        let mut values = recorded;
        values.push(operation.clone());
        validate(
            "mappings",
            &json!({"schema_version":"1","operations":values}),
        )
        .map_err(|error| rejection("invalid_operation", format!("{error:#}")))?;
        parse(&values, &inspected)
            .map_err(|error| rejection("invalid_operation", format!("{error:#}")))?;
        let mut planned = Planned::new();
        let changes = content(&dir, &inspected, &values, &mut planned)?;
        mappings["operations"] = Value::Array(values);
        planned.insert(
            "mappings.yml".to_owned(),
            Some(stored_mappings(&mappings_path, &mappings)?),
        );
        let checked = self.try_operations(&dir, &planned)?;
        let mut report = json!({"operation":operation});
        if let Value::Object(changes) = changes {
            report
                .as_object_mut()
                .context("report must be an object")?
                .extend(changes);
        }
        if header.dry_run {
            report["state"] = json!("planned");
            report["content"] = json!(checked.fingerprint);
            return Ok(report);
        }
        self.commit(&dir, &planned, &inspected.fingerprint)?;
        report["state"] = json!("written");
        report["content"] = json!(checked.fingerprint);
        let row = self.state_of(id, &dir, Ok(checked));
        self.remember_state(id, &dir, &row);
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn format(range: &str) -> FormatRequest {
        FormatRequest {
            sheet: "S".into(),
            range: range.into(),
            from: None,
            wrap: None,
            shrink: None,
            horizontal: None,
            vertical: None,
            bold: None,
            italic: None,
            strike: None,
            underline: None,
            fill: None,
            number_format: None,
            borders: vec![],
            row_height: None,
            column_width: None,
            merge: None,
            id: Some("f".into()),
            reason: "test".into(),
            base: None,
            dry_run: false,
        }
    }

    fn message(result: Result<Value>) -> String {
        let refusal = refused(result);
        assert_eq!(refusal["code"], "invalid_format");
        refusal["message"].as_str().unwrap().to_owned()
    }

    #[test]
    fn colors_are_six_hex_digits_in_capitals() {
        assert_eq!(color("d9d9d9", "--fill").unwrap(), "D9D9D9");
        assert_eq!(color("#00ffAA", "--fill").unwrap(), "00FFAA");
        for wrong in ["", "FFF", "FF00FF00", "GGGGGG", "赤"] {
            let error = color(wrong, "--fill").unwrap_err().to_string();
            assert!(error.contains("--fill takes a color as RRGGBB"), "{wrong}");
        }
    }

    #[test]
    fn a_border_gives_edges_a_style_and_maybe_a_color() {
        assert_eq!(
            border_line("outline:thin").unwrap(),
            json!({"edges":"outline","style":"thin"})
        );
        assert_eq!(
            border_line("top:mediumDashed:ff0000").unwrap(),
            json!({"edges":"top","style":"mediumDashed","color":"FF0000"})
        );
        for (wrong, says) in [
            ("thin", "must be edges:style[:RRGGBB], such as"),
            ("around:thin", "edges around must be one of"),
            ("all:wavy", "style wavy must be one of"),
            ("all:thin:red", "takes a color as RRGGBB"),
            ("all:thin:FF0000:x", "must be edges:style[:RRGGBB]"),
        ] {
            assert!(message(border_line(wrong)).contains(says), "{wrong}");
        }
    }

    #[test]
    fn only_the_settings_given_are_recorded() {
        let project = Project::orders();
        let mut edit = format("A1:C1");
        edit.bold = Some(true);
        edit.fill = Some("#d9d9d9".into());
        edit.borders = vec!["all:thin".into(), "bottom:double:ff0000".into()];
        edit.row_height = Some("24.5".into());
        let shown = project.shown("S");
        let report = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["state"], "written");
        assert_eq!(
            report["operation"],
            json!({"id":"f","kind":"format_cells","sheet":"S","reason":"test","range":"A1:C1",
                "bold":true,"fill":"D9D9D9","row_height":24.5,
                "borders":[{"edges":"all","style":"thin"},
                    {"edges":"bottom","style":"double","color":"FF0000"}]})
        );
        assert_eq!(
            project.store.operations(BOOK, false).unwrap(),
            [report["operation"].clone()]
        );
        assert_eq!(project.shown("S"), shown, "values stay as they are");
    }

    #[test]
    fn no_fill_and_a_fitted_height_are_words() {
        let project = Project::orders();
        let mut edit = format("A1");
        edit.fill = Some("none".into());
        edit.row_height = Some("auto".into());
        let report = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["operation"]["fill"], "none");
        assert_eq!(report["operation"]["row_height"], "auto");
        edit.id = None;
        edit.row_height = Some("高い".into());
        assert!(
            message(project.store.format_cells(BOOK, false, &edit))
                .contains("--row-height must be points or auto")
        );
    }

    /// One cell's format given to a wider row is warned of; a merge the cell
    /// heads counts with its whole width.
    #[test]
    fn a_format_taken_from_one_cell_for_more_columns_warns() {
        let content = format!(
            r#"{}<mergeCells count="1"><mergeCell ref="A2:B2"/></mergeCells>"#,
            cells(&[("A1", "a"), ("A2", "b"), ("C3", "c")])
        );
        let project = Project::workbook(&book(&content));
        let dir = project.store.document(BOOK).unwrap();
        let inspected = project.store.inspect(&dir, false).unwrap();
        let widths = merge_widths(&inspected).unwrap();
        let warned = |from: &str, range: &str| {
            let mut edit = format(range);
            edit.from = Some(from.into());
            wider_than(&widths, &edit).unwrap().is_some()
        };
        assert!(!warned("A1", "A3"));
        assert!(!warned("A1", "A3:A5"), "one column as the cell is");
        assert!(warned("A1", "A3:B3"));
        assert!(!warned("A2", "A3:B3"), "the merge is two columns wide");
        assert!(warned("A2", "A3:C3"));
        assert!(!warned("A1:C1", "A3:C3"), "a range gives each its own");

        let mut edit = format("A3:B3");
        edit.from = Some("A1".into());
        let report = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["warnings"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn an_operation_recorded_again_is_unchanged_and_another_under_its_id_refused() {
        let project = Project::orders();
        let mut edit = format("A1");
        edit.bold = Some(true);
        project.store.format_cells(BOOK, false, &edit).unwrap();
        let before = project.files();
        let again = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(again["state"], "unchanged");
        edit.bold = Some(false);
        let refusal = refused(project.store.format_cells(BOOK, false, &edit));
        assert_eq!(refusal["code"], "operation_id_conflict");
        assert_eq!(refusal["recorded"]["bold"], true);
        assert!(project.files() == before);
        edit.id = None;
        let report = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["operation"]["id"], "format-1");
    }

    #[test]
    fn operations_refuse_what_they_cannot_record() {
        let project = Project::orders();
        let before = project.files();
        type Change = fn(&mut FormatRequest);
        let cases: [(&str, Change); 6] = [
            ("sheet_not_found", |f| f.sheet = "無い".into()),
            ("invalid_reason", |f| f.reason = " ".into()),
            ("base_changed", |f| f.base = Some("0".repeat(64))),
            ("invalid_operation_id", |f| f.id = Some("書式".into())),
            ("invalid_operation", |f| f.range = "A1:".into()),
            ("invalid_operation", |f| f.horizontal = Some("斜め".into())),
        ];
        let mut edit = format("A1");
        edit.bold = Some(true);
        for (number, (expected, change)) in cases.into_iter().enumerate() {
            let mut edit = format("A1");
            edit.bold = Some(true);
            change(&mut edit);
            let got = code(project.store.format_cells(BOOK, false, &edit));
            assert_eq!(got, expected, "case {number}");
        }
        fs::write(project.original(BOOK), b"changed").unwrap();
        assert_eq!(
            code(project.store.format_cells(BOOK, false, &edit)),
            "source_changed"
        );
        assert!(project.files() == before);
    }

    #[test]
    fn documents_of_other_formats_take_no_sheet_operation() {
        let project = Project::empty();
        project.adopt("note.html", "<p>本文</p>".as_bytes());
        let mut edit = format("A1");
        edit.bold = Some(true);
        assert_eq!(
            code(project.store.format_cells("note.html", false, &edit)),
            "unsupported_format"
        );
    }

    /// Lines given to part of a merged cell go around the whole of it, as in
    /// Excel, where a merge is one cell.
    #[test]
    fn lines_of_part_of_a_merge_go_around_the_whole() {
        let content = format!(
            r#"{}<mergeCells count="1"><mergeCell ref="A2:C2"/></mergeCells>"#,
            cells(&[("A1", "a"), ("A2", "b"), ("D2", "c")])
        );
        let project = Project::workbook(&book(&content));
        let mut edit = format("A2");
        edit.borders = vec!["outline:thin".into()];
        let report = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["operation"]["range"], "A2:C2");
        assert_eq!(report["range_widened"]["given"], "A2");
        assert_eq!(report["range_widened"]["formatted"], "A2:C2");
        let again = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(again["state"], "unchanged");
        // Where the merge is taken apart, and for what the first cell holds,
        // the range is the one given.
        edit.id = Some("fill".into());
        edit.borders = vec![];
        edit.fill = Some("FF0000".into());
        let report = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["operation"]["range"], "A2");
        let mut apart = format("A2:C2");
        (apart.id, apart.merge) = (Some("apart".into()), Some(false));
        project.store.format_cells(BOOK, false, &apart).unwrap();
        (edit.id, edit.fill) = (Some("after".into()), None);
        edit.borders = vec!["outline:thin".into()];
        let report = project.store.format_cells(BOOK, false, &edit).unwrap();
        assert_eq!(report["operation"]["range"], "A2");
        assert!(report.get("range_widened").is_none(), "{report}");
    }

    #[test]
    fn a_number_format_excel_does_not_read_is_refused() {
        let project = Project::orders();
        let before = project.files();
        let mut edit = format("B2");
        edit.number_format = Some("yyyy\"年".into());
        let told = message(project.store.format_cells(BOOK, false, &edit));
        assert!(told.contains("does not close"), "{told}");
        assert!(project.files() == before);
    }
}
