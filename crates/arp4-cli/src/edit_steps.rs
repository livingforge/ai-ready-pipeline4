//! The steps of `documents edit --steps`: each is one of the documents edit
//! commands with its options as the members of a mapping, turned into the
//! command line that command takes. A value may name a member of the result
//! of an earlier step (`$1.table.range`).
use crate::cli::Cli;
use anyhow::Result;
use arp4_cli::data::Rejection;
use clap::CommandFactory;
use serde_json::{Value, json};

/// The members of a step that are not options of its command.
const OWN: [&str; 1] = ["command"];
/// The options a step leaves to the plan: its document and whether it writes.
const OF_THE_PLAN: [&str; 4] = ["document", "proposal", "dry_run", "base"];

fn refusal(code: &str, message: String) -> anyhow::Error {
    Rejection(json!({"code":code,"message":message})).into()
}

/// The value a step names by `$<step>.<member>...` in the results of the
/// steps before it, or `value` itself.
fn resolved(value: &Value, results: &[Value]) -> Result<Value> {
    let Some(reference) = value.as_str().and_then(|text| text.strip_prefix('$')) else {
        return Ok(value.clone());
    };
    let (step, path) = reference.split_once('.').unwrap_or((reference, ""));
    let Ok(step) = step.parse::<usize>() else {
        // A text that starts with a dollar sign and names no step.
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
                "${reference} names no text or number in the result of an earlier step; a reference is $<step number>.<member>, such as $1.table.range, and the steps before this one are 1 to {}",
                results.len()
            ),
        )
    })
}

/// Whether the documents command named by `words` takes the option
/// `--<long>`.
pub fn takes(words: &str, long: &str) -> bool {
    let root = Cli::command();
    let mut command = root.find_subcommand("documents");
    for word in words
        .split_whitespace()
        .skip_while(|word| matches!(*word, "arp4" | "documents"))
    {
        command = command.and_then(|command| command.find_subcommand(word));
    }
    command.is_some_and(|command| {
        command
            .get_arguments()
            .any(|argument| argument.get_long() == Some(long))
    })
}

/// The command line of the step `step` on the document named by
/// `document` (its ID, and `--proposal` for its proposal): the words of its
/// command, the document and its members as options. Returns the words of
/// the command with it.
pub fn command_line(
    step: &Value,
    document: &[String],
    results: &[Value],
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
        .map(|command| {
            command
                .split_whitespace()
                .skip_while(|word| matches!(*word, "arp4" | "documents"))
                .collect()
        })
        .unwrap_or_default();
    if words.is_empty() {
        return Err(refusal(
            "invalid_steps",
            "a step names its command, such as command: rows insert".into(),
        ));
    }
    let name = words.join(" ");
    // The command the words name, which tells its flags from its options.
    let root = Cli::command();
    let mut command = root
        .find_subcommand("documents")
        .ok_or_else(|| refusal("invalid_steps", "documents commands are missing".into()))?;
    for word in &words {
        command = command.find_subcommand(word).ok_or_else(|| {
            let known: Vec<&str> = command.get_subcommands().map(|c| c.get_name()).collect();
            anyhow::Error::new(Rejection(json!({"code":"invalid_steps","message":format!("documents {name} is no command; after {word}'s place come {}", known.join(", ")),"subcommands":known})))
        })?;
    }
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
        let long = key.replace('_', "-");
        if OF_THE_PLAN.contains(&key.as_str())
            || OF_THE_PLAN.contains(&long.replace('-', "_").as_str())
        {
            return Err(refusal(
                "invalid_steps",
                format!(
                    "{key} is given to documents edit, not to a step: the steps are of one document and are written together or not at all"
                ),
            ));
        }
        let Some(argument) = command
            .get_arguments()
            .find(|argument| argument.get_long() == Some(long.as_str()))
        else {
            let accepted: Vec<String> = command
                .get_arguments()
                .filter_map(|argument| argument.get_long())
                .filter(|long| !OF_THE_PLAN.contains(&long.replace('-', "_").as_str()))
                .map(|long| long.replace('-', "_"))
                .collect();
            return Err(Rejection(json!({"code":"invalid_steps","message":format!("documents {name} takes no {key}"),"accepted":accepted})).into());
        };
        let flag = matches!(argument.get_action(), clap::ArgAction::SetTrue);
        let mut push = |value: &Value| -> Result<()> {
            let value = resolved(value, results)?;
            match (&value, flag) {
                (Value::Bool(true), true) => arguments.push(format!("--{long}")),
                (Value::Bool(false), true) | (Value::Null, _) => {}
                (_, true) => {
                    return Err(refusal(
                        "invalid_steps",
                        format!("{key} of documents {name} is true or false"),
                    ));
                }
                (Value::String(text), false) => {
                    arguments.extend([format!("--{long}"), text.clone()]);
                }
                (Value::Bool(_) | Value::Number(_), false) => {
                    arguments.extend([format!("--{long}"), value.to_string()]);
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
