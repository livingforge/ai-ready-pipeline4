//! What Excel cells carry besides values and formats, changed as operations
//! in mappings.yml after a trial write of every pending change: links,
//! notes, data validations and conditional formats set on or cleared from a
//! range. The content stays as it is.
use super::format_edit::{SheetOperation, unchanged_content};
use super::sheet_edit::rejection;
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
        let prefix = match edit.kind.as_str() {
            "set_link" | "clear_links" => "link",
            "set_note" | "clear_notes" => "note",
            "set_validation" | "clear_validations" => "validation",
            "make_table" => "make-table",
            _ => "conditional",
        };
        let header = SheetOperation {
            sheet: &edit.sheet,
            kind: &edit.kind,
            prefix,
            id: edit.id.as_deref(),
            reason: &edit.reason,
            base: edit.base.as_deref(),
            dry_run: edit.dry_run,
        };
        let settings = |_: &Inspection, operation: &mut Value| -> Result<()> {
            operation["range"] = json!(edit.range);
            if let Some(settings) = edit.settings.as_object() {
                for (key, value) in settings {
                    operation[key] = value.clone();
                }
            }
            Ok(())
        };
        self.record_sheet_operation(
            id,
            proposal,
            &header,
            settings,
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

/// A formula as a rule records it: without its `=`.
pub fn rule_formula(text: &str, option: &str) -> Result<String> {
    let formula = text.trim().trim_start_matches('=').trim();
    if formula.is_empty() {
        return Err(rejection(
            "invalid_rule",
            format!("{option} takes a value or formula"),
        ));
    }
    Ok(formula.to_owned())
}

/// The list formula of a validation listing `items` (comma-separated), as
/// Excel writes it: the items in quotes, at most 255 characters.
pub fn list_formula(items: &str) -> Result<String> {
    let formula = format!("\"{}\"", items.replace('"', "\"\""));
    if formula.chars().count() > 255 {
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
        assert_eq!(rule_formula(" =B2>3 ", "--formula").unwrap(), "B2>3");
        assert_eq!(rule_formula("10", "--value").unwrap(), "10");
        for empty in ["", " ", "=", "= "] {
            let error = rule_formula(empty, "--value").unwrap_err().to_string();
            assert!(error.contains("--value takes a value or formula"));
            assert!(error.contains("invalid_rule"));
        }
    }

    #[test]
    fn a_list_is_quoted_and_held_to_the_length_excel_takes() {
        assert_eq!(list_formula("可,否").unwrap(), "\"可,否\"");
        assert_eq!(list_formula("a\"b").unwrap(), "\"a\"\"b\"");
        // 255 characters with the quotes around them, however many bytes.
        assert!(list_formula(&"可".repeat(253)).is_ok());
        assert!(list_formula(&"可".repeat(254)).is_err());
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
}
