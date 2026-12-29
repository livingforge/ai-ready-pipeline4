//! What Excel cells carry besides values and formats, changed as operations
//! in mappings.yml after a trial write of every pending change: links,
//! notes, data validations and conditional formats set on or cleared from a
//! range. The content stays as it is.
use super::copy_edit::CopyPlaces;
use super::format_edit::{SheetOperation, unchanged_content};
use super::sheet_edit::{Moment, rejection};
use super::*;

pub struct ObjectRequest {
    pub sheet: String,
    /// The cells, as the operations recorded before leave them.
    pub range: String,
    /// The operation kind: `set_link`, `clear_links`, `set_note`, ...
    pub kind: String,
    /// What the operation sets besides its range, as mappings.yml records it.
    pub settings: Value,
    pub id: Option<String>,
    pub reason: String,
    pub base: Option<String>,
    pub dry_run: bool,
}

impl ObjectRequest {
    pub(super) fn header(&self) -> SheetOperation<'_> {
        SheetOperation {
            sheet: &self.sheet,
            kind: &self.kind,
            prefix: match self.kind.as_str() {
                "set_link" | "clear_links" => "link",
                "set_note" | "clear_notes" => "note",
                "set_validation" | "clear_validations" => "validation",
                "make_table" => "make-table",
                _ => "conditional",
            },
            id: self.id.as_deref(),
            reason: &self.reason,
            base: self.base.as_deref(),
            dry_run: self.dry_run,
        }
    }

    /// Writes what the request sets into its operation, on a workbook of the
    /// sheets `sheets`, which its rule and the place its link goes to name.
    pub(super) fn settings(&self, operation: &mut Value, sheets: &excel::SheetNames) -> Result<()> {
        operation["range"] = json!(self.range);
        for (key, value) in self.settings.as_object().into_iter().flatten() {
            operation[key] = value.clone();
        }
        if let Some(location) = self.settings["location"].as_str() {
            let location = sheets.link_location(location).map_err(|error| {
                rejection("invalid_operation", format!("--location: {error:#}"))
            })?;
            operation["location"] = json!(location);
        }
        if let Some(place) = self.settings["url"]
            .as_str()
            .and_then(|url| url.trim().strip_prefix('#'))
        {
            return Err(rejection(
                "invalid_operation",
                format!(
                    "--url #{place} is a place in this workbook, not an address outside it: give it with {}",
                    option("--location", place)
                ),
            ));
        }
        let rule = &self.settings["rule"];
        for formula in [&rule["formula1"], &rule["formula2"]]
            .into_iter()
            .chain(rule["formulas"].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
        {
            // One no formula is read from is refused with its operation.
            if excel::check_formula(formula).is_ok() {
                sheets
                    .check(formula)
                    .map_err(|error| invalid_rule(format!("the formula {formula}: {error:#}")))?;
            }
        }
        Ok(())
    }
}

impl ObjectRequest {
    /// Refuses cells a merge of `places` hides, but in `operation` recorded as
    /// `existing` before the merge was made: what is set on them is not seen,
    /// and what is seen there is not cleared from them.
    pub(super) fn ensure_shown(
        &self,
        operation: &Value,
        existing: Option<&Value>,
        places: &CopyPlaces,
    ) -> Result<()> {
        if self.kind == "make_table" || existing == Some(operation) {
            return Ok(());
        }
        let Some((columns, rows)) = places.hiding(&self.range, self.kind == "set_note") else {
            return Ok(());
        };
        let corner =
            |column, row| -> Result<String> { Ok(format!("{}{row}", excel::column_name(column)?)) };
        let (first, last) = (corner(columns.0, rows.0)?, corner(columns.1, rows.1)?);
        let merge = format!("{first}:{last}");
        Err(Rejection(json!({"code":"merged_non_anchor",
            "message":format!("{} is hidden in the merge {merge}, which shows what its top left cell {first} holds: give {} to name the merged cell", self.range, option("--range", &merge)),
            "merge":merge,"cell":first}))
        .into())
    }
}

impl Store {
    /// Records the setting or clearing of links, notes, validations or
    /// conditional formats on a range of an adopted workbook, or of the
    /// proposal of `id`, once a trial write of every pending change with it
    /// succeeds.
    pub fn edit_cell_objects(
        &self,
        id: &str,
        proposal: bool,
        edit: &ObjectRequest,
    ) -> Result<Value> {
        self.record_sheet_operation(
            id,
            proposal,
            &edit.header(),
            |inspected, operation| {
                edit.settings(operation, &sheet_names(inspected))?;
                let recorded = array(&inspected.mappings["operations"])?;
                let existing = recorded.iter().find(|held| held["id"] == operation["id"]);
                let places = CopyPlaces::new(inspected, &edit.sheet)?;
                edit.ensure_shown(operation, existing, &places)
            },
            |values, inspected| {
                excel::parse_cell_object_operations(values, &inspected.extraction.sheets)
                    .map(|_| ())
            },
            unchanged_content,
        )
    }
}

/// The refusal of a rule given wrong on the command line.
pub fn invalid_rule(message: impl Into<String>) -> anyhow::Error {
    rejection("invalid_rule", message)
}

/// The sheets a formula of the workbook `inspected` can name: those it has
/// with every operation recorded, and the names given to sheets renamed.
pub(super) fn sheet_names(inspected: &Inspection) -> excel::SheetNames {
    let renamed = renamed_sheets(inspected);
    let sheets = inspected.extraction.sheets.iter();
    excel::SheetNames::new(sheets.filter_map(|sheet| {
        let name = sheet["name"].as_str()?;
        Some((name, renamed.get(name).copied().unwrap_or(name)))
    }))
}

/// The names the operations of `inspected` give the sheets they rename, by
/// the names those had.
pub(super) fn renamed_sheets(inspected: &Inspection) -> HashMap<&str, &str> {
    inspected.mappings["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|operation| operation["kind"] == "rename_sheet")
        .filter_map(|operation| Some((operation["sheet"].as_str()?, operation["name"].as_str()?)))
        .collect()
}

/// The most characters Excel takes in a formula of a rule.
const MOST_RULE: usize = 255;

/// A formula as a rule records it: without its `=`, once it is one Excel
/// reads in a rule. `list` tells that it gives the items of a list.
pub fn rule_formula(text: &str, option: &str, list: bool) -> Result<String> {
    let text = text.trim();
    let formula = text.strip_prefix('=').unwrap_or(text).trim();
    if formula.is_empty() {
        return Err(invalid_rule(format!("{option} takes a value or formula")));
    }
    if let Some(reached) = excel::external_reference(formula) {
        return Err(invalid_rule(format!(
            "{option} {text} reaches {reached}: a rule takes nothing from outside the workbook; tell the user what was asked for"
        )));
    }
    excel::check_rule_formula(formula, list)
        .map_err(|error| invalid_rule(format!("{option} {text}: {error:#}")))?;
    if formula.chars().count() > MOST_RULE {
        return Err(invalid_rule(format!(
            "{option} is longer than the {MOST_RULE} characters Excel takes in a rule; calculate it in a cell and name that cell"
        )));
    }
    Ok(formula.to_owned())
}

/// What the values of a rule are compared with, as the cells hold them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Compared {
    Whole,
    Decimal,
    Date,
    Time,
    TextLength,
    /// The value of a cell, whatever it is: a conditional format.
    Cell,
}

impl Compared {
    /// The values a validation of the type `name` compares.
    pub fn of_type(name: &str) -> Self {
        match name {
            "whole" => Self::Whole,
            "decimal" => Self::Decimal,
            "date" => Self::Date,
            "time" => Self::Time,
            _ => Self::TextLength,
        }
    }

    /// The value `text`, given with `option`, as a rule records it. With a
    /// leading `=` it is a formula. Without, it is read as Excel reads one
    /// typed into its dialog: a number, a date or a time, and for a cell a
    /// text, which goes into quotes.
    pub fn value(self, text: &str, option: &str) -> Result<String> {
        let text = text.trim();
        if text.is_empty() || text.starts_with('=') {
            return rule_formula(text, option, false);
        }
        if let Some((number, whole)) = number(text) {
            if whole || !matches!(self, Self::Whole | Self::TextLength) {
                return Ok(number);
            }
        } else if let Some(moment) = Moment::of(text) {
            let taken = match self {
                Self::Date => moment.has_date(),
                Self::Time => !moment.has_date() && moment.within_day(),
                Self::Cell => true,
                _ => false,
            };
            if taken {
                return Ok(moment.formula());
            }
        }
        let expected = match self {
            Self::Whole => "a whole number, such as 10",
            Self::Decimal => "a number, such as 0.5",
            Self::Date => "a date, such as 2026/01/02",
            Self::Time => "a time, such as 09:30",
            Self::TextLength => "a number of characters, such as 10",
            Self::Cell => return cell_text(text, option),
        };
        Err(invalid_rule(format!(
            "{option} {text} is not {expected}; a cell or a formula is written with a leading =, such as =$D$7"
        )))
    }
}

/// The text `text` a conditional format compares cells with, in quotes.
fn cell_text(text: &str, option: &str) -> Result<String> {
    if excel::literal(text) {
        return rule_formula(text, option, false);
    }
    if ["TRUE", "FALSE"]
        .iter()
        .any(|b| text.eq_ignore_ascii_case(b))
    {
        return Ok(text.to_ascii_uppercase());
    }
    let quoted = format!("\"{}\"", text.replace('"', "\"\""));
    // $D$7 may be the cell or, as a product number may be, the text.
    if excel::reads_cells(text) {
        return Err(invalid_rule(format!(
            "{option} {text} may be a cell or formula, or a text: write ={text} for the formula, or {quoted}, its double quotes included, for the text"
        )));
    }
    rule_formula(&quoted, option, false)
}

/// The number `text` writes, without the commas of its thousands, and whether
/// it is a whole one. A percentage stays one, which a formula takes.
fn number(text: &str) -> Option<(String, bool)> {
    let digits = text.strip_suffix('%').unwrap_or(text);
    if !digits
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b',' | b'e' | b'E'))
    {
        return None;
    }
    let mut plain = digits.to_owned();
    if digits.contains(',') {
        let (whole, _) = digits.split_once('.').unwrap_or((digits, ""));
        let mut groups = whole.trim_start_matches(['+', '-']).split(',');
        let first = groups.next()?;
        if !(1..=3).contains(&first.len()) || !groups.all(|group| group.len() == 3) {
            return None;
        }
        plain = digits.replace(',', "");
    }
    let value = plain
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())?;
    let percent = digits.len() < text.len();
    let whole = value.fract() == 0.0 && !percent;
    Some((format!("{plain}{}", if percent { "%" } else { "" }), whole))
}

/// The list formula of a validation listing `items` (comma-separated), as
/// Excel writes it: the items in quotes, at most 255 characters.
pub fn list_formula(items: &str) -> Result<String> {
    if items.split(',').all(|item| item.trim().is_empty()) {
        return Err(invalid_rule(
            "--list gives no item; write them parted by commas, such as --list 可,否",
        ));
    }
    let formula = format!("\"{}\"", items.replace('"', "\"\""));
    if formula.chars().count() > MOST_RULE {
        return Err(rejection(
            "invalid_rule",
            "a validation list holds at most 255 characters; list the items in cells and give them with --source",
        ));
    }
    Ok(formula)
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn object(kind: &str, range: &str, settings: Value) -> ObjectRequest {
        ObjectRequest {
            sheet: "S".into(),
            range: range.into(),
            kind: kind.into(),
            settings,
            id: None,
            reason: "test".into(),
            base: None,
            dry_run: false,
        }
    }

    #[test]
    fn rule_formulas_lose_their_equals_sign() {
        assert_eq!(rule_formula(" =B2>3 ", "--formula", false).unwrap(), "B2>3");
        assert_eq!(
            rule_formula("$A$1:$A$3", "--source", true).unwrap(),
            "$A$1:$A$3"
        );
        for empty in ["", " ", "=", "= "] {
            let error = rule_formula(empty, "--value", false)
                .unwrap_err()
                .to_string();
            assert!(error.contains("--value takes a value or formula"));
            assert!(error.contains("invalid_rule"));
        }
        for (formula, list, message) in [
            ("==A1", false, "single leading"),
            ("=SUM(", false, "--value =SUM(: a ( is not closed"),
            ("a,b", true, "comma"),
            ("=WEBSERVICE(A1)=1", false, "the function WEBSERVICE"),
            ("=[1]S!A1", false, "another workbook"),
        ] {
            let error = rule_formula(formula, "--value", list)
                .unwrap_err()
                .to_string();
            assert!(error.contains(message), "{formula}: {error}");
        }
        let long = format!("=A1{}", "+1".repeat(127));
        assert_eq!(
            code(rule_formula(&long, "--formula", false).map(Value::from)),
            "invalid_rule"
        );
    }

    #[test]
    fn a_value_compared_is_what_excel_reads_typed() {
        use Compared::*;
        for (kind, text, formula) in [
            (Whole, "10", "10"),
            (Whole, "1,000", "1000"),
            (Whole, "=$D$7", "$D$7"),
            (Decimal, "-0.5", "-0.5"),
            (Decimal, "50%", "50%"),
            (Date, "2026/01/02", "DATE(2026,1,2)"),
            (Date, "2026-01-02", "DATE(2026,1,2)"),
            (Date, "=TODAY()", "TODAY()"),
            (Date, "46024", "46024"),
            (Time, "09:30", "TIME(9,30,0)"),
            (TextLength, "20", "20"),
            (Cell, "10", "10"),
            (Cell, "2025/11/20", "DATE(2025,11,20)"),
            (Cell, "9:00", "TIME(9,0,0)"),
            (Cell, "25:30", "1+TIME(1,30,0)"),
            (Cell, "通常", "\"通常\""),
            (Cell, "\"みかん\"", "\"みかん\""),
            (Cell, "a\"b", "\"a\"\"b\""),
            (Cell, "対象(一部)", "\"対象(一部)\""),
            (Cell, "true", "TRUE"),
            (Cell, "\"$D$7\"", "\"$D$7\""),
            (Cell, "\"2026/01/02\"", "\"2026/01/02\""),
        ] {
            assert_eq!(kind.value(text, "--value1").unwrap(), formula, "{text}");
        }
        for (kind, text, message) in [
            (Whole, "1.5", "a whole number"),
            (TextLength, "x", "a number of characters"),
            (Decimal, "2026/01/02", "a number"),
            (Date, "zz", "a date, such as 2026/01/02"),
            (Date, "2026年", "a date"),
            (Date, "9:30", "a date"),
            (Time, "9時", "a time"),
            (Time, "24:00", "a time"),
            (Date, "$D$7", "a leading ="),
            (Cell, "$D$7", "write =$D$7 for the formula, or"),
            (Cell, "TODAY()", "=TODAY()"),
            (Cell, "", "takes a value"),
        ] {
            let error = kind.value(text, "--value1").unwrap_err().to_string();
            assert!(error.contains(message), "{text}: {error}");
        }
    }

    #[test]
    fn a_list_is_quoted_and_held_to_the_length_excel_takes() {
        assert_eq!(list_formula("可,否").unwrap(), "\"可,否\"");
        assert_eq!(list_formula("a\"b").unwrap(), "\"a\"\"b\"");
        // 255 characters with the quotes around them, however many bytes.
        assert!(list_formula(&"可".repeat(253)).is_ok());
        assert!(list_formula(&"可".repeat(254)).is_err());
        for empty in ["", " ", ",", " , "] {
            assert!(list_formula(empty).is_err(), "{empty}");
        }
    }

    #[test]
    fn objects_are_numbered_by_what_they_are() {
        let project = Project::orders();
        let content = project.shown("S");
        for (kind, range, settings, id) in [
            ("set_link", "A1", json!({"location":"T!A1"}), "link-1"),
            ("clear_links", "A1", json!({}), "link-2"),
            ("set_note", "B1", json!({"text":"注記"}), "note-1"),
            (
                "set_validation",
                "B2:B3",
                json!({"rule":{"type":"list","formula1":"\"1,2\""}}),
                "validation-1",
            ),
        ] {
            let edit = object(kind, range, settings.clone());
            let report = project.store.edit_cell_objects(BOOK, false, &edit).unwrap();
            assert_eq!(report["state"], "written");
            assert_eq!(report["operation"]["id"], id);
            assert_eq!(report["operation"]["range"], range);
            for (key, value) in settings.as_object().unwrap() {
                assert_eq!(&report["operation"][key], value);
            }
        }
        let sheets = project.store.shown_sheets(BOOK, false).unwrap();
        assert_eq!(sheets[0]["comments"][0]["text"], "注記");
        assert_eq!(sheets[0]["validations"][0]["range"], "B2:B3");
        assert!(sheets[0]["links"].as_array().is_none_or(Vec::is_empty));
        assert_eq!(project.shown("S"), content);
    }

    /// What cells carry is set on and cleared from the cell a merge shows, not
    /// those it hides, edits recorded together too and merges made by them.
    #[test]
    fn cells_a_merge_hides_are_refused_with_the_merge_to_name() {
        let merged = format!(
            r#"{}<mergeCells count="1"><mergeCell ref="B2:C3"/></mergeCells>"#,
            cells(&[("A1", "k"), ("B2", "v"), ("E5", "w")])
        );
        let project = Project::workbook(&book(&merged));
        let store = &project.store;
        let rule = || json!({"rule":{"type":"list","formula1":"\"1,2\""}});
        let hidden = [
            object("set_note", "B3", json!({"text":"注"})),
            object("set_note", "C3:D5", json!({"text":"注"})),
            object("set_link", "C2:C3", json!({"location":"S!A1"})),
            object("clear_links", "C2", json!({})),
            object("set_validation", "B3", rule()),
        ];
        let before = project.files();
        for edit in &hidden {
            let one = refused(store.edit_cell_objects(BOOK, false, edit));
            let setting = CellSetting::Object(Box::new(object(
                &edit.kind,
                &edit.range,
                edit.settings.clone(),
            )));
            let mut batch = store.setting_batch(BOOK, false, &setting).unwrap();
            let added = batch.add(store, &setting, &Unwritten::new());
            let together = refused(added.map(Option::unwrap_or_default));
            for refusal in [one, together] {
                assert_eq!(refusal["code"], "merged_non_anchor", "{refusal}");
                assert_eq!(refusal["merge"], "B2:C3");
                assert_eq!(refusal["cell"], "B2");
                let message = refusal["message"].as_str().unwrap();
                assert!(message.contains("--range B2:C3"), "{message}");
            }
        }
        assert!(project.files() == before);
        for edit in [
            object("set_note", "B2:C3", json!({"text":"注"})),
            object("set_link", "B2", json!({"location":"S!A1"})),
            object("set_validation", "C3:D5", rule()),
        ] {
            store.edit_cell_objects(BOOK, false, &edit).unwrap();
        }
    }

    #[test]
    fn a_setting_the_operation_does_not_take_is_refused() {
        let project = Project::orders();
        let before = project.files();
        for edit in [
            object("set_note", "A1", json!({})),
            object("set_note", "A1", json!({"text":"x","色":"赤"})),
            object("set_link", "A1", json!({})),
            object("set_note", "", json!({"text":"x"})),
        ] {
            assert_eq!(
                code(project.store.edit_cell_objects(BOOK, false, &edit)),
                "invalid_operation"
            );
        }
        assert!(project.files() == before);
    }

    /// Edits of rows and columns leave a table recorded here one Excel reads:
    /// what would take its headings away is refused as it is asked for, not
    /// at the export.
    #[test]
    fn a_table_made_keeps_its_headings_through_edits_of_rows_and_columns() {
        let project = Project::orders();
        let made = object("make_table", "A1:C3", json!({}));
        project.store.edit_cell_objects(BOOK, false, &made).unwrap();
        let columns = |values: Option<Value>| {
            project.store.edit_sheet(
                BOOK,
                false,
                &sheet_edit(
                    "c",
                    Axis::Columns,
                    EditKind::Insert {
                        position: Position::After("B".into()),
                        count: None,
                        style_from: None,
                        no_merges: false,
                        values,
                    },
                ),
            )
        };
        let before = project.files();
        for (refusal, told) in [
            (project.delete_rows("d", "r1", 1), "holds the headings"),
            (project.delete_rows("d", "r2", 2), "make-table-1"),
            (columns(None), "give each its heading"),
        ] {
            let refusal = refused(refusal);
            assert_eq!(refusal["code"], "structural_edit_unsupported");
            let message = refusal["message"].as_str().unwrap();
            assert!(message.contains(told), "{message}");
        }
        assert!(project.files() == before);
        columns(Some(json!([{"1":"単価"}]))).unwrap();
        project.delete_rows("d", "r2", 1).unwrap();
        let table = project.part("xl/tables/table1.xml");
        assert!(table.contains(r#" ref="A1:D2""#), "{table}");
        assert!(table.contains(r#"name="単価""#), "{table}");
    }

    /// The filter the sheet has over the cells becomes that of the table with
    /// its conditions, and a table takes no name the workbook gives cells.
    #[test]
    fn a_table_made_over_a_filter_takes_it() {
        let filter = r#"<autoFilter ref="A1:B3"><filterColumn colId="1"><filters><filter val="2"/></filters></filterColumn><sortState ref="A2:B3"><sortCondition descending="1" ref="B2:B3"/></sortState></autoFilter>"#;
        let package = book(&format!(
            "{}{filter}",
            cells(&[("A1", "k"), ("B1", "n"), ("C1", "m"), ("A2", "a"), ("B2", "2"), ("A3", "b")])
        ))
        .workbook_content(
            r#"<definedNames><definedName name="_xlnm._FilterDatabase" localSheetId="0" hidden="1">S!$A$1:$B$3</definedName><definedName name="Table1">S!$A$1</definedName></definedNames>"#,
        );
        let project = Project::workbook(&package);
        let make = |range: &str, settings: Value| {
            project
                .store
                .edit_cell_objects(BOOK, false, &object("make_table", range, settings))
        };
        for (range, settings, told) in [
            ("A1:A3", json!({}), "meets the filter of the sheet"),
            ("A1:B3", json!({"name":"table1"}), "a defined name table1"),
        ] {
            let refusal = refused(make(range, settings));
            let message = refusal["message"].as_str().unwrap();
            assert!(message.contains(told), "{message}");
        }
        make("A1:C3", json!({})).unwrap();
        let sheet = project.part("xl/worksheets/sheet1.xml");
        assert!(!sheet.contains("autoFilter"), "{sheet}");
        let table = project.part("xl/tables/table1.xml");
        assert!(table.contains(r#"displayName="Table2""#), "{table}");
        assert!(
            table.contains(r#"<autoFilter ref="A1:C3"><filterColumn colId="1"><filters><filter val="2"></filter></filters></filterColumn></autoFilter><sortState ref="A2:B3"><sortCondition descending="1" ref="B2:B3"></sortCondition></sortState><tableColumns"#),
            "{table}"
        );
        let workbook = project.part("xl/workbook.xml");
        assert!(!workbook.contains("_FilterDatabase"), "{workbook}");
        assert!(workbook.contains("Table1"), "{workbook}");
    }
}
