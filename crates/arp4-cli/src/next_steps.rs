//! The commands to run after a refusal, written out with the arguments of
//! the command refused: an agent takes the first that fits rather than
//! working the arguments out of the message.
use serde_json::{Value, json};

/// A command line as an agent types it: an argument with a space or a
/// quote in double quotes.
fn written(arguments: &[String]) -> String {
    let mut parts = vec!["arp4".to_owned()];
    for argument in arguments {
        if argument.is_empty() || argument.contains([' ', '\t', '"', '\'']) {
            parts.push(format!("\"{}\"", argument.replace('"', "\\\"")));
        } else {
            parts.push(argument.clone());
        }
    }
    parts.join(" ")
}

/// `arguments` with the option `name` given `value`, in place of the value
/// it has or at the end.
fn with_option(arguments: &[String], name: &str, value: &str) -> Vec<String> {
    let mut out = arguments.to_vec();
    match out.iter().position(|argument| argument == name) {
        Some(at) if at + 1 < out.len() => out[at + 1] = value.to_owned(),
        _ => out.extend([name.to_owned(), value.to_owned()]),
    }
    out
}

/// `arguments` without the option `name` and its value.
fn without_option(arguments: &[String], name: &str) -> Vec<String> {
    let mut out = arguments.to_vec();
    if let Some(at) = out.iter().position(|argument| argument == name) {
        out.drain(at..(at + 2).min(out.len()));
    }
    out
}

/// The document the command names, as the arguments another documents
/// command names it by: its ID, and `--proposal` or `--adopted` when it
/// says which of the two it names.
fn document(arguments: &[String]) -> Option<Vec<String>> {
    let which = arguments
        .iter()
        .find(|argument| *argument == "--proposal" || *argument == "--adopted");
    // The ID stands before the options, after the words of the command,
    // which hold no period; --proposal, which takes no value, may stand
    // before it.
    let mut named: Vec<String> = arguments
        .iter()
        .skip(1)
        .filter(|argument| *argument != "--proposal" && *argument != "--adopted")
        .take_while(|argument| !argument.starts_with('-'))
        .find(|argument| argument.contains('.') || argument.contains('/'))
        .map(|id| vec![id.clone()])?;
    named.extend(which.cloned());
    Some(named)
}

/// The refusal `payload` of the command `arguments` (without the program)
/// with the commands to run next in `next_actions`, where the refusal
/// tells them.
pub fn after_refusal(mut payload: Value, arguments: &[String]) -> Value {
    if arguments.first().map(String::as_str) != Some("documents")
        || payload.get("next_actions").is_some()
    {
        return payload;
    }
    let named = document(arguments);
    let other = |words: &[&str], more: &[&str]| -> Option<String> {
        let mut command: Vec<String> = std::iter::once("documents")
            .chain(words.iter().copied())
            .map(str::to_owned)
            .collect();
        command.extend(named.clone()?);
        command.extend(more.iter().map(|word| (*word).to_owned()));
        Some(written(&command))
    };
    let mut next: Vec<String> = vec![];
    match payload["code"].as_str().unwrap_or_default() {
        // The command again, naming the proposal, then the adopted document.
        "ambiguous_document" => {
            for which in ["--proposal", "--adopted"] {
                let mut named = arguments.to_vec();
                named.push(which.into());
                next.push(written(&named));
            }
        }
        "no_git_baseline" => {
            next.extend(other(&["operations", "list"], &[]));
            next.extend(other(&["review"], &["--reviewer", "<reviewer>"]));
        }
        // An export records the review itself when given a reviewer.
        "not_reviewed" if arguments.get(1).map(String::as_str) == Some("export") => {
            next.push(written(&with_option(
                arguments,
                "--reviewer",
                "<your-own-name>",
            )));
        }
        // Apply writes what an export wrote, and the export records the review.
        "not_reviewed" if arguments.get(1).map(String::as_str) == Some("apply") => {
            next.extend(other(
                &["export"],
                &["--reviewer", "<your-own-name>", "--out"],
            ));
        }
        "not_reviewed" => next.extend(other(&["review"], &["--reviewer", "<reviewer>"])),
        "operation_has_dependents" => {
            // The last recorded goes first.
            if let Some(last) = payload["dependents"]
                .as_array()
                .and_then(|dependents| dependents.last())
                .and_then(Value::as_str)
            {
                next.extend(other(&["operations", "remove"], &["--id", last]));
            }
        }
        "range_occupied" => {
            if let Some(free) = payload["free_at"].as_str() {
                next.push(written(&with_option(arguments, "--at", free)));
            }
            // Rows inserted would leave what begins above them in the way.
            let clears = payload["not_moved"].is_null();
            if clears && !arguments.iter().any(|argument| argument == "--make-room") {
                let mut room = arguments.to_vec();
                room.push("--make-room".into());
                next.push(written(&room));
            }
        }
        "invalid_operation" => {
            // The connectors joined to a drawing are deleted before it.
            for connector in payload["joined_connectors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                next.push(written(&with_option(
                    &without_option(arguments, "--id"),
                    "--drawing",
                    connector,
                )));
            }
            if !next.is_empty() {
                next.push(written(arguments));
            }
        }
        "target_not_found" if arguments.iter().any(|argument| argument == "--drawing") => {
            next.extend(other(&["operations", "list"], &[]));
        }
        _ => {}
    }
    if !next.is_empty() {
        payload["next_actions"] = json!(next);
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_refused_table_is_told_where_it_fits_and_how_to_make_room() {
        let refused = after_refusal(
            json!({"code":"range_occupied","free_at":"A7"}),
            &arguments(
                "documents tables add report.xlsx --sheet 概要 --at A3 --values t.yml --reason 表",
            ),
        );
        assert_eq!(
            refused["next_actions"],
            json!([
                "arp4 documents tables add report.xlsx --sheet 概要 --at A7 --values t.yml --reason 表",
                "arp4 documents tables add report.xlsx --sheet 概要 --at A3 --values t.yml --reason 表 --make-room"
            ])
        );
        // What would stay in the way of the rows inserted.
        let refused = after_refusal(
            json!({"code":"range_occupied","free_at":"A7","not_moved":["A2:B4"]}),
            &arguments("documents tables add report.xlsx --at A3 --reason 表"),
        );
        assert_eq!(
            refused["next_actions"],
            json!(["arp4 documents tables add report.xlsx --at A7 --reason 表"])
        );
    }

    #[test]
    fn a_document_with_a_proposal_too_is_told_to_name_one_of_the_two() {
        let refused = after_refusal(
            json!({"code":"ambiguous_document"}),
            &arguments("documents extraction-read a.xlsx --out r.json"),
        );
        assert_eq!(
            refused["next_actions"],
            json!([
                "arp4 documents extraction-read a.xlsx --out r.json --proposal",
                "arp4 documents extraction-read a.xlsx --out r.json --adopted"
            ])
        );
        // A refusal of a command naming the adopted document keeps naming it.
        let unreviewed = after_refusal(
            json!({"code":"no_git_baseline"}),
            &arguments("documents diff a.xlsx --adopted"),
        );
        assert_eq!(
            unreviewed["next_actions"][0],
            json!("arp4 documents operations list a.xlsx --adopted")
        );
    }

    #[test]
    fn an_unreviewed_export_or_apply_is_told_to_export_with_a_reviewer() {
        let refused = after_refusal(
            json!({"code":"not_reviewed"}),
            &arguments("documents export 資料/a.xlsx --out .arp/cache/export/a.xlsx"),
        );
        assert_eq!(
            refused["next_actions"],
            json!([
                "arp4 documents export 資料/a.xlsx --out .arp/cache/export/a.xlsx --reviewer <your-own-name>"
            ])
        );
        let refused = after_refusal(
            json!({"code":"not_reviewed"}),
            &arguments("documents apply 資料/a.xlsx --reviewer me --reason seen --layout-reviewed"),
        );
        assert_eq!(
            refused["next_actions"],
            json!(["arp4 documents export 資料/a.xlsx --reviewer <your-own-name> --out"])
        );
    }

    #[test]
    fn other_commands_name_the_document_as_the_refused_one_does() {
        let stale = after_refusal(
            json!({"code":"no_git_baseline"}),
            &arguments("documents diff --proposal a/b.xlsx"),
        );
        assert_eq!(
            stale["next_actions"][0],
            json!("arp4 documents operations list a/b.xlsx --proposal")
        );
        let depended = after_refusal(
            json!({"code":"operation_has_dependents","dependents":["x","y"]}),
            &arguments("documents operations remove book.xlsx --id rows"),
        );
        assert_eq!(
            depended["next_actions"],
            json!(["arp4 documents operations remove book.xlsx --id y"])
        );
        let joined = after_refusal(
            json!({"code":"invalid_operation","joined_connectors":["d.xml#7"]}),
            &[
                "documents",
                "drawings",
                "delete",
                "book.xlsx",
                "--drawing",
                "d.xml#6",
                "--id",
                "s",
                "--reason",
                "不要 な図形",
            ]
            .map(str::to_owned),
        );
        assert_eq!(
            joined["next_actions"],
            json!([
                "arp4 documents drawings delete book.xlsx --drawing d.xml#7 --reason \"不要 な図形\"",
                "arp4 documents drawings delete book.xlsx --drawing d.xml#6 --id s --reason \"不要 な図形\""
            ])
        );
        // A refusal that tells no command is left as it is.
        let plain = after_refusal(
            json!({"code":"invalid_values"}),
            &arguments("documents values b.xlsx"),
        );
        assert!(plain.get("next_actions").is_none());
    }
}
