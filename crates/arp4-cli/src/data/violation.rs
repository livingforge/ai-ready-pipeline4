//! What a value breaks of a contract, said so that it can be mended: the
//! place and the rule, for a value that takes one of several forms those of
//! the form it was meant to have.
use super::*;
use jsonschema::{ValidationError, error::ValidationErrorKind};

/// The longest value a message repeats, no object.
const SHOWN: usize = 120;
/// The members that tell which of the forms of a contract a value has.
const TELLING: [&str; 2] = ["kind", "basis"];

/// A rule of a contract a value breaks.
pub(crate) struct Violation {
    /// The JSON pointer of what breaks it.
    pub(crate) path: String,
    pub(crate) message: String,
}

impl Violation {
    /// The rule `error` tells is broken and where in the value.
    pub(crate) fn told(error: &ValidationError<'_>) -> String {
        let told = Violation::of(error, true, &|_| String::new());
        if told.path.is_empty() {
            return told.message;
        }
        format!("{} at {}", told.message, told.path)
    }

    /// The violation `error` tells. The message repeats a short value when
    /// `shown`. `note` gives what to add to it, from the error it tells of.
    pub(crate) fn of(
        error: &ValidationError<'_>,
        shown: bool,
        note: &dyn Fn(&ValidationError<'_>) -> String,
    ) -> Self {
        let path = error.instance_path().to_string();
        let (context, any) = match error.kind() {
            ValidationErrorKind::OneOfNotValid { context } => (context, false),
            ValidationErrorKind::AnyOf { context } => (context, true),
            _ => {
                return Violation {
                    message: format!("{}{}", rule(error, shown), note(error)),
                    path,
                };
            }
        };
        // A form of another kind or type is not the one meant.
        let other = |error: &ValidationError<'_>| {
            let at = error.instance_path().as_str();
            telling(error, &path).is_some()
                || (matches!(error.kind(), ValidationErrorKind::Type { .. }) && at == path)
        };
        let mut meant: Vec<_> = context
            .iter()
            .filter(|errors| !errors.is_empty() && !errors.iter().any(other))
            .collect();
        if meant.is_empty() {
            if let Some(unknown) = unknown_kind(context, &path) {
                return unknown;
            }
            meant = context.iter().filter(|errors| !errors.is_empty()).collect();
        }
        // A value of no kind may be of any.
        let kindless = |errors: &Vec<ValidationError<'static>>| {
            errors.iter().find_map(|error| match error.kind() {
                ValidationErrorKind::Required { property }
                    if error.instance_path().as_str() == path =>
                {
                    TELLING.into_iter().find(|member| property == *member)
                }
                _ => None,
            })
        };
        if meant.len() > 1
            && let Some(member) = kindless(meant[0])
            && meant.iter().all(|errors| kindless(errors) == Some(member))
        {
            return Violation {
                message: format!("\"{member}\" is a required property"),
                path,
            };
        }
        // Nor one whose members the value has not, where another has them.
        let lacking = |error: &ValidationError<'_>| {
            matches!(error.kind(), ValidationErrorKind::Required { .. })
                && error.instance_path().as_str() == path
        };
        if meant.iter().any(|errors| !errors.iter().any(lacking)) {
            meant.retain(|errors| !errors.iter().any(lacking));
        }
        if meant.len() > 1 {
            let mut with_members = meant.iter().filter(|errors| {
                errors
                    .iter()
                    .all(|error| error.instance_path().to_string() != path)
            });
            if let (Some(&one), None) = (with_members.next(), with_members.next()) {
                meant = vec![one];
            }
        }
        if let [errors] = meant[..] {
            return Violation::of(&errors[0], shown, note);
        }
        // Forms that differ in the members they need.
        let needed: Option<Vec<String>> = meant
            .iter()
            .map(|errors| {
                let names: Option<Vec<String>> = errors
                    .iter()
                    .map(|error| match error.kind() {
                        ValidationErrorKind::Required { property }
                            if error.instance_path().to_string() == path =>
                        {
                            property.as_str().map(str::to_owned)
                        }
                        _ => None,
                    })
                    .collect();
                names.map(|names| names.join(" and "))
            })
            .collect();
        if let Some(mut needed) = needed.filter(|needed| !needed.is_empty()) {
            needed.dedup();
            let message = match (&needed[..], any) {
                ([one], _) => format!("{one} is required"),
                (_, true) => format!("give at least one of {}", needed.join(", ")),
                (_, false) => format!("give one of {}", needed.join(", ")),
            };
            return Violation { path, message };
        }
        // Forms of the same type, as a number or a word.
        let mut told: Vec<String> = vec![];
        for errors in &meant {
            // What to write in place of the value is for one form alone.
            let of = Violation::of(&errors[0], shown, &|_| String::new());
            let message = match of.path.strip_prefix(&path) {
                Some("") | None => of.message,
                Some(below) => format!("{} at {below}", of.message),
            };
            if !told.contains(&message) {
                told.push(message);
            }
        }
        Violation {
            path,
            message: if (1..=4).contains(&told.len()) {
                told.join(", or ")
            } else {
                error.masked().to_string()
            },
        }
    }
}

/// The member of the value at `path` that `error` tells to be of another
/// form of it.
fn telling<'e>(error: &'e ValidationError<'_>, path: &str) -> Option<&'e str> {
    if !matches!(
        error.kind(),
        ValidationErrorKind::Constant { .. } | ValidationErrorKind::Enum { .. }
    ) {
        return None;
    }
    let at = error.instance_path().as_str();
    let member = at.strip_prefix(path)?.strip_prefix('/')?;
    TELLING.contains(&member).then_some(member)
}

/// The violation of a value at `path` of a kind none of the forms, whose
/// errors `context` gives, is of.
fn unknown_kind(context: &[Vec<ValidationError<'static>>], path: &str) -> Option<Violation> {
    let mut kinds: Vec<&str> = vec![];
    let mut member = None;
    for error in context.iter().flatten() {
        let Some(at) = telling(error, path) else {
            continue;
        };
        member = Some(at);
        match error.kind() {
            ValidationErrorKind::Constant { expected_value } => {
                kinds.extend(expected_value.as_str())
            }
            ValidationErrorKind::Enum { options } => {
                kinds.extend(
                    options
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str),
                );
            }
            _ => {}
        }
    }
    Some(Violation {
        path: format!("{path}/{}", member?),
        message: format!("must be one of {}", kinds.join(", ")),
    })
}

/// The rule `error` tells is broken, with the value when it is short and
/// `shown`.
fn rule(error: &ValidationError<'_>, shown: bool) -> String {
    let instance = error.instance();
    let value = (shown && !instance.is_object())
        .then(|| instance.to_string())
        .filter(|text| text.chars().count() <= SHOWN);
    match error.kind() {
        ValidationErrorKind::Pattern { pattern } => match form(pattern) {
            Some(form) => format!("{} is not {form}", value.as_deref().unwrap_or("value")),
            None if value.is_some() => error.to_string(),
            None => error.masked().to_string(),
        },
        // jsonschema names the first of many alone.
        ValidationErrorKind::Enum { options } => {
            let options: Vec<String> = options
                .as_array()
                .into_iter()
                .flatten()
                .map(|option| {
                    option
                        .as_str()
                        .map_or_else(|| option.to_string(), str::to_owned)
                })
                .collect();
            let value = value.as_deref().unwrap_or("value");
            format!("{value} is not one of {}", options.join(", "))
        }
        ValidationErrorKind::OneOfMultipleValid { .. } => {
            "the value has more than one of the forms the contract takes".into()
        }
        ValidationErrorKind::MinLength { limit: 1 } => "must not be empty".into(),
        _ if value.is_some() => error.to_string(),
        _ => error.masked().to_string(),
    }
}

/// What the texts of `pattern` are, for the patterns whose texts are
/// written by hand.
fn form(pattern: &str) -> Option<&'static str> {
    Some(match pattern {
        r"\S" => "a text of more than blanks",
        "^[A-Z]{1,3}[1-9][0-9]*$" | "^[A-Z]+[1-9][0-9]*$" => {
            "a cell such as B5, in capitals, without $ or the sheet's name"
        }
        "^[A-Z]{1,3}[1-9][0-9]*(:[A-Z]{1,3}[1-9][0-9]*)?$" => {
            "a range of cells such as B5 or B5:F8, in capitals, without $ or the sheet's name"
        }
        "^[0-9A-F]{6}$" => "a color as RRGGBB in capitals, such as FFC7CE",
        "^([0-9A-F]{6}|none)$" => "a color as RRGGBB in capitals, such as FFC7CE, or none",
        r"^assets/[^\\]+\.[Pp][Nn][Gg]$" => {
            "assets/<file>.png, a PNG picture in the document's assets folder"
        }
        "^([0-9A-F]{6}|auto)$" => "a color as RRGGBB in capitals, such as FFC7CE, or auto",
        "^s[1-9][0-9]*$" => "the alias of a source, such as s6",
        "^([0-9A-F]{6}|auto|mixed)$" => {
            "a color as RRGGBB in capitals, such as FFC7CE, auto or mixed"
        }
        "^(none|TableStyle(Light([1-9]|1[0-9]|2[01])|Medium([1-9]|1[0-9]|2[0-8])|Dark([1-9]|1[01])))$" => {
            "one of Excel's table styles (TableStyleLight1 to TableStyleLight21, TableStyleMedium1 to TableStyleMedium28, TableStyleDark1 to TableStyleDark11) or none"
        }
        "^xl/drawings/[^#]+#[0-9]+$" => {
            "a drawing's ID in the extraction, such as xl/drawings/drawing1.xml#4"
        }
        "^[a-zA-Z0-9][a-zA-Z0-9_-]*$" => "an ID of letters, digits, _ and - such as rows-1",
        _ => return None,
    })
}

/// The part of the mappings contract that describes the operations of `kind`.
fn operation_part(kind: &str) -> Option<String> {
    type Parts = BTreeMap<String, String>;
    static PARTS: std::sync::LazyLock<Parts> = std::sync::LazyLock::new(|| {
        const FORMS: &str = "/properties/operations/items/oneOf";
        let schema = crate::schema("mappings").unwrap_or(Value::Null);
        let mut parts = Parts::new();
        let forms = schema.pointer(FORMS).and_then(Value::as_array);
        for (at, form) in forms.into_iter().flatten().enumerate() {
            let kind = &form["properties"]["kind"];
            let kinds = kind["enum"].as_array().into_iter().flatten();
            for kind in kinds.chain([&kind["const"]]).filter_map(Value::as_str) {
                parts.insert(kind.to_owned(), format!("{FORMS}/{at}"));
            }
        }
        parts
    });
    PARTS.get(kind).cloned()
}

/// Checks `operation`, one a command makes, against what the mappings
/// contract takes of its kind; the message names the member that breaks it
/// (`rule.prompt_title`) and speaks of no file.
pub fn validate_operation(operation: &Value) -> Result<()> {
    let kind = operation["kind"].as_str().unwrap_or_default();
    let part = operation_part(kind).with_context(|| format!("no operation of kind {kind:?}"))?;
    let Err(error) = validator_at("mappings", &part)?.validate(operation) else {
        return Ok(());
    };
    let told = Violation::of(&error, true, &|error| fixed_value("mappings", &part, error));
    let member = told.path.trim_start_matches('/').replace('/', ".");
    if member.is_empty() {
        bail!("{}", told.message)
    }
    bail!("{member}: {}", told.message)
}

/// Checks `value` against what the mappings contract takes as the member
/// `member` (`rule/prompt_title`) of an operation of `kind`: the rule it
/// breaks, without the value.
pub fn validate_member(kind: &str, member: &str, value: &Value) -> Result<(), String> {
    let part = operation_part(kind).ok_or_else(|| format!("no operation of kind {kind}"))?;
    let part = format!("{part}/properties/{}", member.replace('/', "/properties/"));
    let validator = validator_at("mappings", &part).map_err(|error| format!("{error:#}"))?;
    validator
        .validate(value)
        .map_err(|error| Violation::of(&error, false, &|_| String::new()).message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn refused(operation: Value) -> String {
        let mut whole = json!({"id":"x","sheet":"S","reason":"r"});
        whole
            .as_object_mut()
            .unwrap()
            .extend(operation.as_object().unwrap().clone());
        let own = validate_operation(&whole).unwrap_err().to_string();
        // A file written by hand is told the same, with the place in it.
        let filed = json!({"schema_version":"1","operations":[whole]});
        let filed = validate("mappings", &filed).unwrap_err().to_string();
        assert!(filed.starts_with("mappings: "), "{filed}");
        assert!(filed.contains(" at /operations/0"), "{filed}");
        let message = own.split_once(": ").map_or(own.as_str(), |(_, told)| told);
        assert!(filed.contains(message), "{own}\n{filed}");
        assert!(!own.contains("schemas listed"), "{own}");
        own
    }

    /// An operation is told what is wrong with it as one of its kind, not
    /// that it is none of all the operations.
    #[test]
    fn an_operation_is_told_the_member_and_rule_it_breaks() {
        for (operation, says) in [
            (
                json!({"kind":"set_link","range":"$A$5","url":"u"}),
                "range: \"$A$5\" is not a range of cells such as B5 or B5:F8",
            ),
            (
                json!({"kind":"set_link","range":"A5"}),
                "give one of location, url",
            ),
            (
                json!({"kind":"set_link","range":"A5","url":"u","location":"T!A1"}),
                "more than one of the forms the contract takes: give only one of location, url",
            ),
            (
                json!({"kind":"format_cells","range":"A5"}),
                "give at least one of from, wrap, shrink",
            ),
            (
                json!({"kind":"format_cells","range":"A5","row_height":500}),
                "row_height: 500 is greater than the maximum of 409, or \"auto\" was expected",
            ),
            (
                json!({"kind":"set_validation","range":"A5","rule":{"type":"list","formula1":"A1","prompt_title":"長".repeat(33)}}),
                "rule.prompt_title: \"長",
            ),
            (
                json!({"kind":"set_note","range":"A5","text":""}),
                "text: must not be empty",
            ),
            (
                json!({"kind":"make_table","range":"A5","style":"Medium2"}),
                "style: \"Medium2\" is not one of Excel's table styles",
            ),
            (
                json!({"kind":"make_table","range":"A5","style":"TableStyleMedium29"}),
                "TableStyleMedium1 to TableStyleMedium28",
            ),
            (
                json!({"kind":"format_cells","range":"A5","borders":[{"edges":"all","style":"wavy"}]}),
                "borders.0.style: \"wavy\" is not one of none, thin, ",
            ),
            (
                json!({"kind":"add_image","asset":"new.png","anchor":{"from":{"cell":"A1"},"to":{"cell":"B2"}}}),
                "asset: \"new.png\" is not assets/<file>.png",
            ),
            (
                json!({"kind":"add_drawing","geometry":"rect","font":{"size":500},"anchor":{"from":{"cell":"A1"},"to":{"cell":"B2"}}}),
                "font.size: 500 is greater than the maximum of 409",
            ),
        ] {
            let message = refused(operation);
            assert!(message.contains(says), "{message}");
        }
        let unknown =
            json!({"schema_version":"1","operations":[{"id":"x","kind":"paint","reason":"r"}]});
        let error = validate("mappings", &unknown).unwrap_err().to_string();
        assert!(error.contains("must be one of add_image, "), "{error}");
        assert!(error.contains("at /operations/0/kind"), "{error}");
        let told = |document: Value| validate("mappings", &document).unwrap_err().to_string();
        assert_eq!(
            told(json!({"schema_version":"1","operations":[{"id":"x","range":"A5","reason":"r"}]})),
            "mappings: \"kind\" is a required property at /operations/0"
        );
        // A word of another form is no advice for a wrong color.
        assert_eq!(
            told(json!({"schema_version":"1","operations":[
                {"id":"x","kind":"format_cells","sheet":"S","range":"A5","reason":"r","fill":"red"}]})),
            "mappings: \"red\" is not a color as RRGGBB in capitals, such as FFC7CE, or \"none\" was expected at /operations/0/fill"
        );
        assert_eq!(
            told(json!({"operations":[]})),
            "mappings: \"schema_version\" is a required property: add \"schema_version\": \"1\""
        );
    }

    /// A value of a form told by the members it has is told of that form.
    #[test]
    fn a_value_is_told_of_the_form_whose_members_it_has() {
        let request = |edit: Value| {
            json!({"base":"0".repeat(64),"source_sha256":"0".repeat(64),
                "actor":"a","reason":"r","edits":[edit]})
        };
        for (edit, says) in [
            (
                json!({"sheet":"S","before":1,"after":2}),
                "value-edits: give one of cell, shape, element at /edits/0",
            ),
            (
                json!({"sheet":"S","cell":"A1","element":"e","before":1,"after":2}),
                "give only one of cell, shape, element at /edits/0",
            ),
            (
                json!({"sheet":"S","cell":"A1","font":{"after":{"color":"red"}}}),
                "\"red\" is not a color as RRGGBB in capitals, such as FFC7CE, or auto at /edits/0/font/after/color",
            ),
        ] {
            let error = validate("value-edits", &request(edit))
                .unwrap_err()
                .to_string();
            assert!(error.contains(says), "{error}");
        }
        let target = |target: Value| -> String {
            let schema = crate::schema("mappings").unwrap();
            let part = schema
                .pointer("/properties/entries/items/properties/target")
                .unwrap();
            let validator = jsonschema::validator_for(part).unwrap();
            Violation::told(&validator.validate(&target).unwrap_err())
        };
        assert_eq!(
            target(json!({"sheet":"S","cell":"A1","foo":1})),
            "Additional properties are not allowed ('foo' was unexpected)"
        );
        assert_eq!(
            target(json!({"sheet":"S","cell":5})),
            "5 is not of type \"string\" at /cell"
        );
    }

    /// Every pattern the operations and the edits of values hold a text a
    /// person writes to is told in words.
    #[test]
    fn the_patterns_of_edits_are_told_in_words() {
        fn walk(value: &Value, patterns: &mut BTreeSet<String>) {
            if let Some(pattern) = value["pattern"].as_str() {
                patterns.insert(pattern.to_owned());
            }
            match value {
                Value::Array(items) => items.iter().for_each(|item| walk(item, patterns)),
                Value::Object(members) => members.values().for_each(|item| walk(item, patterns)),
                _ => {}
            }
        }
        let schema = crate::schema("mappings").unwrap();
        let mut patterns = BTreeSet::new();
        walk(&schema["properties"]["operations"], &mut patterns);
        let requests = crate::schema("value-edits").unwrap();
        walk(&requests["properties"]["edits"], &mut patterns);
        // The layout parts are taken from the extraction by the command.
        patterns.remove(r"^ppt/slideLayouts/[^/]+\.xml$");
        assert!(patterns.len() > 5);
        for pattern in patterns {
            assert!(form(&pattern).is_some(), "{pattern}");
        }
    }

    #[test]
    fn a_member_is_checked_alone() {
        assert_eq!(
            validate_member("format_cells", "column_width", &json!(255)),
            Ok(())
        );
        assert_eq!(
            validate_member(
                "set_validation",
                "rule/prompt_title",
                &json!("x".repeat(33))
            ),
            Err("value is longer than 32 characters".into())
        );
        assert_eq!(
            validate_member("set_note", "text", &json!("")),
            Err("must not be empty".into())
        );
    }
}
