//! The steps of `documents edit --steps`: each is one of the documents edit
//! commands with its options as the members of a mapping, turned into the
//! command line that command takes. A value may name a member of the result
//! of an earlier step (`$1.table.range`); other texts that start with a dollar
//! sign, such as `$100` and `$1.50`, are texts. The commands `run` of a
//! script gives are read the same way, but for references.
use crate::cli::Cli;
use anyhow::Result;
use arp4_cli::data::Rejection;
use clap::CommandFactory;
use serde_json::{Value, json};

/// The members of a step that are not options of its command.
const OWN: [&str; 1] = ["command"];
/// The options a step leaves to the plan: its document and whether it writes.
const OF_THE_PLAN: [&str; 5] = ["document", "proposal", "adopted", "dry_run", "base"];
/// The commands of `documents` that are steps, by the first word of each.
pub const COMMANDS: [&str; 15] = [
    "rows",
    "columns",
    "sheets",
    "slides",
    "shapes",
    "images",
    "cells",
    "format",
    "links",
    "notes",
    "validations",
    "conditional-formats",
    "drawings",
    "tables",
    "values",
];
/// The members of a `values` step beside its command.
const OF_VALUES: [&str; 3] = ["reason", "actor", "edits"];
/// The members of an edit of a `values` step that name its target, which
/// take references; what a cell holds may itself read as one.
const TARGETS: [&str; 4] = ["sheet", "cell", "shape", "element"];

fn refusal(code: &str, message: String) -> anyhow::Error {
    Rejection(json!({"code":code,"message":message})).into()
}

/// The value a step names by `$<step>.<member>...` in the results of the
/// steps before it, or `value` itself. The members of a result start with a
/// letter: `$100` and `$1.50` name none and are texts.
fn resolved(value: &Value, results: &[Value]) -> Result<Value> {
    let named = value
        .as_str()
        .and_then(|text| text.strip_prefix('$'))
        .and_then(|reference| Some((reference, reference.split_once('.')?)))
        .filter(|(_, (_, path))| path.starts_with(|c: char| c.is_ascii_alphabetic()))
        .and_then(|(reference, (step, path))| {
            let digits = step.bytes().all(|b| b.is_ascii_digit());
            Some((
                reference,
                step.parse::<usize>().ok().filter(|_| digits)?,
                path,
            ))
        });
    let Some((reference, step, path)) = named else {
        return Ok(value.clone());
    };
    let found = step
        .checked_sub(1)
        .and_then(|index| results.get(index))
        .and_then(|result| result.pointer(&format!("/{}", path.replace('.', "/"))))
        .filter(|found| found.is_string() || found.is_number() || found.is_boolean());
    found.cloned().ok_or_else(|| {
        refusal(
            "invalid_reference",
            format!(
                "${reference} names no text or number in the result of an earlier step; a reference is $<step number>.<member>, such as $1.table.range, and {}. To write this text itself, give it in a command of its own, outside the steps",
                match results.len() {
                    0 => "this step has none before it".to_owned(),
                    1 => "the step before this one is 1".to_owned(),
                    steps => format!("the steps before this one are 1 to {steps}"),
                }
            ),
        )
    })
}

/// Whether the documents command named by `words` takes the option
/// `--<long>`.
pub fn takes(words: &str, long: &str) -> bool {
    let root = Cli::command();
    named(&root, words).is_some_and(|command| {
        command
            .get_arguments()
            .any(|argument| crate::arguments::named(argument, long))
    })
}

/// The words of the command `command` after `arp4 documents`.
fn words(command: &str) -> Vec<&str> {
    command
        .split_whitespace()
        .skip_while(|word| matches!(*word, "arp4" | "documents"))
        .collect()
}

/// A member given to a step that is the plan's to take.
fn of_the_plan(key: &str) -> anyhow::Error {
    refusal(
        "invalid_steps",
        format!(
            "{key} is given to documents edit, not to a step: the steps are of one document and are written together or not at all"
        ),
    )
}

fn is_of_the_plan(key: &str) -> bool {
    OF_THE_PLAN.contains(&key.replace('-', "_").as_str())
}

/// The options the documents command `name` takes as members of a step, or
/// for a call of `run` as its keyword arguments: `from`, a word of Python, is
/// `from_` there.
pub fn accepted(name: &str, call: bool) -> Vec<String> {
    let root = Cli::command();
    named(&root, name).map_or(vec![], |command| options(command, call))
}

/// The documents command `name` names.
fn named<'a>(root: &'a clap::Command, name: &str) -> Option<&'a clap::Command> {
    words(name)
        .into_iter()
        .try_fold(root.find_subcommand("documents")?, |command, word| {
            command.find_subcommand(word)
        })
}

fn options(command: &clap::Command, call: bool) -> Vec<String> {
    command
        .get_arguments()
        .filter_map(|argument| argument.get_long())
        .filter(|long| !is_of_the_plan(long))
        .map(|long| match long {
            "from" if call => "from_".into(),
            long => long.replace('-', "_"),
        })
        .collect()
}

/// The request of a `values` step but its base, or none for a step of
/// another command: its reason, the name of its editor and its edits, the
/// targets of which may name what a step before gave in `results`.
pub fn values_request(step: &Value, results: &[Value]) -> Option<Result<Value>> {
    let members = step.as_object()?;
    if words(step["command"].as_str()?) != ["values"] {
        return None;
    }
    for key in members.keys() {
        if OWN.contains(&key.as_str()) || OF_VALUES.contains(&key.as_str()) {
            continue;
        }
        return Some(Err(if is_of_the_plan(key) {
            of_the_plan(key)
        } else if TARGETS.contains(&key.as_str()) {
            Rejection(json!({"code":"invalid_steps","message":format!("a values step takes no {key}: each edit of its edits names its own {key}"),"accepted":OF_VALUES})).into()
        } else {
            Rejection(json!({"code":"invalid_steps","message":format!("a values step takes no {key}"),"accepted":OF_VALUES})).into()
        }));
    }
    let mut edits = step["edits"].clone();
    for edit in edits.as_array_mut().into_iter().flatten() {
        for key in TARGETS {
            if let Some(target) = edit.get_mut(key) {
                match resolved(target, results) {
                    Ok(value) => *target = value,
                    Err(error) => return Some(Err(error)),
                }
            }
        }
    }
    Some(Ok(json!({
        "actor":step["actor"].as_str().unwrap_or("documents edit"),
        "reason":step["reason"],
        "edits":edits,
    })))
}

/// The command line of the step `step` on the document named by
/// `document` (its ID, and `--proposal` for its proposal): the words of its
/// command, the document and its members as options. A text may name what a
/// step before gave in `results`; a command that is no step has none, and
/// every text of it is one. Returns the words of the command with it.
pub fn command_line(
    step: &Value,
    document: &[String],
    results: Option<&[Value]>,
) -> Result<(String, Vec<String>)> {
    let members = step.as_object().ok_or_else(|| {
        refusal(
            "invalid_steps",
            "a step is a mapping: command and the options of that command".into(),
        )
    })?;
    let words: Vec<&str> = members
        .get("command")
        .and_then(Value::as_str)
        .map(|command| words(command))
        .unwrap_or_default();
    if words.is_empty() {
        return Err(refusal(
            "invalid_steps",
            "a step names its command, such as command: rows insert".into(),
        ));
    }
    let name = words.join(" ");
    if !COMMANDS.contains(&words[0]) {
        return Err(Rejection(json!({"code":"invalid_steps","message":format!("documents {name} is no edit command a step runs"),"accepted":COMMANDS})).into());
    }
    // The command the words name, which tells its flags from its options.
    let root = Cli::command();
    let mut command = root
        .find_subcommand("documents")
        .ok_or_else(|| refusal("invalid_steps", "documents commands are missing".into()))?;
    for word in &words {
        command = command.find_subcommand(word).ok_or_else(|| {
            let known: Vec<&str> = command.get_subcommands().map(|c| c.get_name()).collect();
            anyhow::Error::new(Rejection(json!({"code":"invalid_steps","message":format!("documents {name} is no command; in place of {word} comes one of {}", known.join(", ")),"subcommands":known})))
        })?;
    }
    if command.has_subcommands() {
        let known: Vec<&str> = command.get_subcommands().map(|c| c.get_name()).collect();
        return Err(Rejection(json!({"code":"invalid_steps","message":format!("documents {name} is no whole command; after it comes {}", known.join(", ")),"subcommands":known})).into());
    }
    let call = results.is_none();
    let mut arguments: Vec<String> = ["arp4", "documents"]
        .into_iter()
        .chain(words.iter().copied())
        .map(str::to_owned)
        .collect();
    arguments.extend(document.iter().cloned());
    for (key, value) in members {
        if OWN.contains(&key.as_str()) {
            continue;
        }
        if is_of_the_plan(key) {
            return Err(of_the_plan(key));
        }
        // A word of Python is no keyword argument: `from_` is --from.
        let spelled = key.strip_suffix('_').filter(|_| call).unwrap_or(key);
        let long = spelled.replace('_', "-");
        let Some(argument) = command
            .get_arguments()
            .find(|argument| crate::arguments::named(argument, &long))
        else {
            return Err(Rejection(json!({"code":"invalid_steps","message":format!("documents {name} takes no {key}"),"accepted":options(command, call)})).into());
        };
        let flag = matches!(argument.get_action(), clap::ArgAction::SetTrue);
        // Rows and columns of values are given in a file, whose path an
        // option takes.
        if long == "values" && (value.is_array() || value.is_object()) {
            return Err(refusal(
                "invalid_steps",
                format!(
                    "{key} of documents {name} names a YAML or JSON file: write the values to a file and give its path"
                ),
            ));
        }
        if let Value::Array(items) = value
            && items.len() > 1
            && matches!(argument.get_action(), clap::ArgAction::Set)
        {
            return Err(refusal(
                "invalid_steps",
                format!("{key} of documents {name} takes one value, not a list"),
            ));
        }
        let mut push = |value: &Value| -> Result<()> {
            let value = match results {
                Some(results) => resolved(value, results)?,
                None => value.clone(),
            };
            // An option that is true or false, written TRUE in YAML.
            let truth = flag
                || (argument.get_possible_values().iter())
                    .any(|possible| possible.matches("true", false));
            let value = match value.as_str().map(str::to_lowercase).as_deref() {
                Some("true") if truth => json!(true),
                Some("false") if truth => json!(false),
                _ => value,
            };
            match (&value, flag) {
                (Value::Bool(true), true) => arguments.push(format!("--{long}")),
                (Value::Bool(false), true) | (Value::Null, _) => {}
                (_, true) => {
                    return Err(refusal(
                        "invalid_steps",
                        format!("{key} of documents {name} is true or false"),
                    ));
                }
                // One argument, so that a value starting with a hyphen is read
                // as no option.
                (Value::String(text), false) => {
                    arguments.push(format!("--{long}={text}"));
                }
                (Value::Bool(_) | Value::Number(_), false) => {
                    arguments.push(format!("--{long}={value}"));
                }
                _ => {
                    return Err(refusal(
                        "invalid_steps",
                        format!(
                            "{key} of documents {name} takes a text, a number or a list of them"
                        ),
                    ));
                }
            }
            Ok(())
        };
        match value {
            Value::Array(items) => {
                for item in items {
                    push(item)?;
                }
            }
            value => push(value)?,
        }
    }
    Ok((name, arguments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Vec<String> {
        vec!["order.xlsx".into(), "--adopted".into()]
    }

    /// The JSON a refusal carries.
    fn refused(result: Result<(String, Vec<String>)>) -> Value {
        let error = result.expect_err("the step is refused");
        arp4_cli::data::rejection(&error)
            .unwrap_or_else(|| panic!("not a rejection: {error:#}"))
            .clone()
    }

    #[test]
    fn a_step_becomes_its_command_with_the_document_first_and_its_members_as_options() {
        let step = json!({"command":"arp4 documents  rows insert ","sheet":"受注","after":"5",
            "count":2,"style_from":"9:10","no_merges":true,"reason":"行を追加"});
        let (name, arguments) = command_line(&step, &document(), Some(&[])).unwrap();
        assert_eq!(name, "rows insert");
        assert_eq!(
            arguments[..6],
            [
                "arp4",
                "documents",
                "rows",
                "insert",
                "order.xlsx",
                "--adopted"
            ]
        );
        let options = arguments[6..].join(" ");
        for expected in [
            "--sheet=受注",
            "--after=5",
            "--count=2",
            "--style-from=9:10",
            "--no-merges",
            "--reason=行を追加",
        ] {
            assert!(options.contains(expected), "{expected} in {options}");
        }
        // The command line is one clap reads as the step means it.
        crate::cli::command()
            .try_get_matches_from(&arguments)
            .unwrap();
    }

    /// A text is one argument however it reads: spaces, quotes and a leading
    /// hyphen are not split or interpreted here.
    #[test]
    fn a_text_value_is_passed_as_one_argument_as_it_is() {
        let reason = "say \"no\" -- or --dry-run";
        let step = json!({"command":"rows insert","sheet":"S","reason":reason});
        let (_, arguments) = command_line(&step, &document(), Some(&[])).unwrap();
        assert!(arguments.contains(&format!("--reason={reason}")));
        assert!(!arguments.iter().any(|a| a == "--dry-run"));
    }

    #[test]
    fn flags_are_given_when_true_and_left_out_when_false_or_null() {
        let line = |no_merges: Value| {
            let step = json!({"command":"rows insert","sheet":"S","reason":"r","no_merges":no_merges,"count":null});
            command_line(&step, &document(), Some(&[])).unwrap().1
        };
        assert!(line(json!(true)).contains(&"--no-merges".to_owned()));
        for absent in [json!(false), Value::Null] {
            let arguments = line(absent);
            assert!(!arguments.contains(&"--no-merges".to_owned()));
            assert!(!arguments.iter().any(|a| a.starts_with("--count")));
        }
    }

    #[test]
    fn a_flag_given_anything_but_true_or_false_is_refused() {
        for value in [json!("yes"), json!(1), json!({"a":1})] {
            let step = json!({"command":"rows insert","no_merges":value});
            let error = refused(command_line(&step, &document(), Some(&[])));
            assert_eq!(error["code"], "invalid_steps");
            assert!(
                error["message"]
                    .as_str()
                    .unwrap()
                    .contains("no_merges of documents rows insert is true or false"),
                "{error}"
            );
        }
    }

    /// A list repeats the option for each item; a mapping is no value.
    #[test]
    fn a_list_repeats_its_option_and_a_mapping_is_refused() {
        let step = json!({"command":"format","border":["3", 4]});
        let (_, arguments) = command_line(&step, &document(), Some(&[])).unwrap();
        assert_eq!(arguments[5..], ["--border=3", "--border=4"]);
        // An option given once takes no list, and one naming a file no values.
        for (step, told) in [
            (
                json!({"after":["3", 4]}),
                "after of documents rows insert takes one value",
            ),
            (
                json!({"values":["a", "b"]}),
                "values of documents rows insert names a YAML",
            ),
            (
                json!({"values":[["a", "b"]]}),
                "values of documents rows insert names a YAML",
            ),
        ] {
            let mut step = step;
            step["command"] = json!("rows insert");
            let error = refused(command_line(&step, &document(), Some(&[])));
            assert!(
                error["message"].as_str().unwrap().starts_with(told),
                "{error}"
            );
        }
        let step = json!({"command":"rows insert","after":{"row":3}});
        let error = refused(command_line(&step, &document(), Some(&[])));
        assert_eq!(error["code"], "invalid_steps");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("takes a text, a number or a list of them"),
            "{error}"
        );
        // A list inside a list is not flattened.
        let step = json!({"command":"rows insert","after":[["3"]]});
        assert_eq!(
            refused(command_line(&step, &document(), Some(&[])))["code"],
            "invalid_steps"
        );
    }

    #[test]
    fn a_step_that_is_no_mapping_or_names_no_command_is_refused() {
        for step in [
            json!("rows insert"),
            json!(["rows", "insert"]),
            json!({"sheet":"S"}),
            json!({"command":""}),
            json!({"command":"arp4 documents"}),
            json!({"command":7}),
        ] {
            let error = refused(command_line(&step, &document(), Some(&[])));
            assert_eq!(error["code"], "invalid_steps", "{step}: {error}");
        }
    }

    /// The refusal of a command that does not exist lists what may come in
    /// the place of the word that is wrong.
    #[test]
    fn an_unknown_command_is_refused_with_the_subcommands_in_its_place() {
        let error = refused(command_line(
            &json!({"command":"rows append"}),
            &document(),
            Some(&[]),
        ));
        assert_eq!(error["code"], "invalid_steps");
        let known: Vec<&str> = error["subcommands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        assert!(
            known.contains(&"insert") && known.contains(&"delete"),
            "{error}"
        );
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .starts_with("documents rows append is no command"),
            "{error}"
        );
    }

    /// The document and whether the steps write belong to the plan, under
    /// either spelling of the option.
    #[test]
    fn the_options_of_the_plan_are_refused_in_a_step() {
        for key in [
            "document", "proposal", "adopted", "dry_run", "dry-run", "base",
        ] {
            let step = json!({"command":"rows insert","sheet":"S",(key):true});
            let error = refused(command_line(&step, &document(), Some(&[])));
            assert_eq!(error["code"], "invalid_steps");
            assert!(
                error["message"]
                    .as_str()
                    .unwrap()
                    .starts_with(&format!("{key} is given to documents edit, not to a step")),
                "{key}: {error}"
            );
        }
    }

    #[test]
    fn an_option_the_command_does_not_take_is_refused_with_those_it_takes() {
        let error = refused(command_line(
            &json!({"command":"rows insert","colour":"red"}),
            &document(),
            Some(&[]),
        ));
        assert_eq!(error["message"], "documents rows insert takes no colour");
        let accepted: Vec<&str> = error["accepted"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        // Spelled as a step spells them, and without those of the plan.
        assert!(accepted.contains(&"style_from"), "{accepted:?}");
        assert!(accepted.contains(&"no_merges"), "{accepted:?}");
        for plan in [
            "dry_run",
            "proposal",
            "adopted",
            "base",
            "dry-run",
            "style-from",
        ] {
            assert!(!accepted.contains(&plan), "{plan} in {accepted:?}");
        }
    }

    /// `TRUE` and `True` are true where an option is true or false, and the
    /// text written where it is a text.
    #[test]
    fn true_is_read_however_it_is_written() {
        let step = json!({"command":"format","sheet":"TRUE","bold":"True","wrap":"FALSE"});
        let (_, arguments) = command_line(&step, &document(), Some(&[])).unwrap();
        for given in ["--bold=true", "--wrap=false", "--sheet=TRUE"] {
            assert!(arguments.contains(&given.to_owned()), "{arguments:?}");
        }
        let step = json!({"command":"rows insert","no_merges":"TRUE","vba_unchanged":"False"});
        let (_, arguments) = command_line(&step, &document(), Some(&[])).unwrap();
        assert_eq!(arguments[6..], ["--no-merges"]);
    }

    /// Only the commands that edit a document are steps: another is refused
    /// for that, not for an option the step did not give.
    #[test]
    fn a_command_that_edits_no_document_is_no_step() {
        for command in [
            "export",
            "status",
            "operations remove",
            "edit",
            "structure values",
        ] {
            let error = refused(command_line(
                &json!({"command":command}),
                &document(),
                Some(&[]),
            ));
            assert_eq!(error["code"], "invalid_steps", "{command}: {error}");
            assert_eq!(error["accepted"], json!(COMMANDS), "{command}");
        }
        let error = refused(command_line(
            &json!({"command":"rows"}),
            &document(),
            Some(&[]),
        ));
        assert_eq!(error["subcommands"][0], "insert", "{error}");
        for command in COMMANDS {
            assert!(
                Cli::command()
                    .find_subcommand("documents")
                    .and_then(|documents| documents.find_subcommand(command))
                    .is_some(),
                "{command}"
            );
        }
    }

    /// `from` is a word of Python: the calls of a script give it as `from_`,
    /// and are told so; the steps of a plan give it as it is.
    #[test]
    fn a_call_of_a_script_gives_from_with_an_underscore() {
        let step = json!({"command":"rows delete","from_":5});
        let (_, arguments) = command_line(&step, &document(), None).unwrap();
        assert_eq!(arguments[6..], ["--from=5"]);
        let error = refused(command_line(&step, &document(), Some(&[])));
        assert!(
            error["accepted"]
                .as_array()
                .unwrap()
                .contains(&json!("from"))
        );
        let misspelled = json!({"command":"rows delete","form":5});
        let error = refused(command_line(&misspelled, &document(), None));
        assert!(
            error["accepted"]
                .as_array()
                .unwrap()
                .contains(&json!("from_"))
        );
        assert_eq!(
            accepted("rows delete", true)[..3],
            ["sheet", "id", "reason"]
        );
        assert!(accepted("rows delete", true).contains(&"from_".to_owned()));
    }

    /// A `values` step takes its reason, editor and edits alone, and the
    /// targets of its edits name what the steps before gave; what a cell
    /// holds is left as written.
    #[test]
    fn a_values_step_takes_references_in_its_targets_alone() {
        let results = [json!({"operation":{"id":"add-1"},"sheet":"写し"})];
        let step = json!({"command":"values","reason":"r","edits":[
            {"sheet":"$1.sheet","element":"$1.operation.id","before":"$1.sheet","after":"$1.operation.id"}]});
        let request = values_request(&step, &results).unwrap().unwrap();
        assert_eq!(
            request,
            json!({"actor":"documents edit","reason":"r","edits":[
                {"sheet":"写し","element":"add-1","before":"$1.sheet","after":"$1.operation.id"}]})
        );
        let error = |step: Value| {
            let error = values_request(&step, &results).unwrap().unwrap_err();
            arp4_cli::data::rejection(&error).unwrap().clone()
        };
        let unknown = json!({"command":"values","edits":[{"cell":"$2.sheet"}]});
        assert_eq!(error(unknown)["code"], "invalid_reference");
        for key in ["dry_run", "base", "document", "sheet", "typo"] {
            let told = error(json!({"command":"documents values",(key):"x","edits":[]}));
            assert_eq!(told["code"], "invalid_steps", "{key}");
            assert!(told["message"].as_str().unwrap().contains(key), "{told}");
        }
        for command in ["structure values", "rows insert"] {
            assert!(values_request(&json!({"command":command}), &results).is_none());
        }
    }

    #[test]
    fn a_reference_takes_a_member_of_the_result_of_an_earlier_step() {
        let results = [
            json!({"table":{"range":"A1:C4","rows":[{"id":"t-1"}]},"count":3,"written":true}),
            json!({"table":{"range":"E1:F2"}}),
        ];
        let step = json!({"command":"rows insert","after":"$1.table.range","before":"$2.table.range",
            "count":"$1.count","style_from":"$1.table.rows.0.id","no_merges":"$1.written"});
        let (_, arguments) = command_line(&step, &document(), Some(&results)).unwrap();
        let options = arguments[6..].join(" ");
        for expected in [
            "--after=A1:C4",
            "--before=E1:F2",
            "--count=3",
            "--style-from=t-1",
            "--no-merges",
        ] {
            assert!(options.contains(expected), "{expected} in {options}");
        }
    }

    /// A reference to the step itself, a later one, step 0, a member that is
    /// missing or one that is no text or number is refused, and tells the
    /// steps that may be named.
    #[test]
    fn a_reference_to_no_text_or_number_of_an_earlier_step_is_refused() {
        let results = [json!({"table":{"range":"A1:C4"},"none":null,"list":[1]})];
        for reference in [
            "$0.table.range",
            "$2.table.range",
            "$1.table.missing",
            "$1.table",
            "$1.none",
            "$1.list",
        ] {
            let step = json!({"command":"rows insert","after":reference});
            let error = refused(command_line(&step, &document(), Some(&results)));
            assert_eq!(error["code"], "invalid_reference", "{reference}");
            let message = error["message"].as_str().unwrap();
            assert!(
                message.starts_with(reference)
                    && message.contains("the step before this one is 1."),
                "{reference}: {message}"
            );
        }
    }

    /// Only a dollar sign followed by a step number and a member is a
    /// reference: other texts beginning with one, such as prices, are values.
    #[test]
    fn a_text_starting_with_a_dollar_that_names_no_step_is_taken_as_it_is() {
        for text in [
            "$",
            "$x.table",
            "$ 1.table",
            "$1a.table",
            "$-1.table",
            "$+1.table",
            "US$5",
            "$100",
            "$1",
            "$1.50",
            "$1.",
        ] {
            let step = json!({"command":"rows insert","after":text});
            let (_, arguments) = command_line(&step, &document(), Some(&[json!({})])).unwrap();
            assert_eq!(arguments[6..], [format!("--after={text}")]);
        }
        // A command that is no step has no steps before it to name.
        let step = json!({"command":"rows insert","after":"$1.table.range"});
        let (_, arguments) = command_line(&step, &document(), None).unwrap();
        assert_eq!(arguments[6..], ["--after=$1.table.range"]);
    }

    #[test]
    fn takes_tells_the_options_of_a_documents_command() {
        assert!(takes("rows insert", "renumber"));
        assert!(takes("arp4 documents rows insert", "reason"));
        assert!(!takes("rows insert", "colour"));
        // A command that is not there takes nothing.
        assert!(!takes("rows append", "reason"));
        assert!(!takes("spec check", "out"));
    }
}
