//! The commands to run after a refusal, written out with the arguments of
//! the command refused: an agent takes the first that fits rather than
//! working the arguments out of the message.
use crate::cli::Named;
use arp4_cli::suggested::{again, option, suggest, word};
use serde_json::{Value, json};

/// Where `arguments` give the option `name`, before the `--` after which
/// none stands, and whether its value is part of the argument (`--name=…`).
fn place(arguments: &[String], name: &str) -> Option<(usize, bool)> {
    arguments
        .iter()
        .take_while(|argument| *argument != "--")
        .position(|argument| {
            argument
                .strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
        })
        .map(|at| (at, arguments[at] != name))
}

/// `arguments` without the option `name` and its value.
fn without_option(arguments: &[String], name: &str) -> Vec<String> {
    let mut out = arguments.to_vec();
    if let Some((at, whole)) = place(arguments, name) {
        out.drain(at..(at + if whole { 1 } else { 2 }).min(out.len()));
    }
    out
}

/// The command `arguments` again, with the option `name` given `value`, in
/// place of the value it has or added.
fn with_option(arguments: &[String], name: &str, value: &str) -> String {
    let mut out = arguments.to_vec();
    match place(arguments, name) {
        Some((at, true)) => out[at] = format!("{name}={value}"),
        Some((at, false)) if at + 1 < out.len() => out[at + 1] = value.to_owned(),
        _ => return again(arguments, &[option(name, value)]),
    }
    again(&out, &[])
}

/// The capture `arguments` again with the structures of `documents`, which
/// are those of adopted documents: of a proposal given, it is adopted first.
fn with_structures(documents: &Value, arguments: &[String]) -> Vec<String> {
    let documents: Vec<&str> = documents
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut out = arguments.to_vec();
    let mut proposals = vec![];
    // The project the folders given are of, unless the command names one.
    let mut root = None;
    for argument in &mut out {
        let folder = argument.replace('\\', "/");
        // The option may be of the same argument.
        let (given, folder) = match folder.strip_prefix("--extraction=") {
            Some(folder) => ("--extraction=", folder),
            None => ("", folder.as_str()),
        };
        let Some((project, held)) = folder.rsplit_once(".arp/") else {
            continue;
        };
        let Some((area, id)) = held.trim_end_matches('/').split_once('/') else {
            continue;
        };
        if documents.contains(&id) && ["changes", "documents"].contains(&area) {
            root.get_or_insert(match project.trim_end_matches('/') {
                "" => ".".to_owned(),
                project => project.to_owned(),
            });
            if area == "changes" {
                *argument = format!("{given}{project}.arp/documents/{id}");
                proposals.push(id.to_owned());
            }
        }
    }
    let mut options = vec![];
    let mut elsewhere = String::new();
    if place(arguments, "--root").is_none() {
        let named = root.map(|root| (root != ".", option("--root", &root)));
        if let Some((true, named)) = &named {
            elsewhere = named.clone();
        }
        options.push(named.map_or("--root <project>".to_owned(), |(_, named)| named));
    }
    options.push(format!(
        "--document {}",
        documents
            .iter()
            .map(|id| word(id))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    let mut next: Vec<String> = proposals
        .iter()
        .map(|id| suggest("documents adopt", &[id], &elsewhere))
        .collect();
    next.push(again(&out, &options));
    next
}

/// The refusal `payload` of the command `arguments` (without the program),
/// which name `named`, with the commands to run next in `next_actions`,
/// where the refusal tells them.
pub fn after_refusal(mut payload: Value, arguments: &[String], named: &Named) -> Value {
    if payload.get("next_actions").is_some() {
        return payload;
    }
    // Another command of the document, the one of the two the refused names.
    // where the command takes one.
    let other = |words: &str, options: &str| -> Option<String> {
        let which = match (named.proposal, named.adopted) {
            (true, _) => "--proposal",
            (_, true) => "--adopted",
            _ => "",
        };
        let taken = !which.is_empty() && crate::cli::takers().contains(&format!("{words} {which}"));
        let options = match taken {
            true => format!("{which} {options}"),
            false => options.to_owned(),
        };
        Some(suggest(
            words,
            &[named.document.as_deref()?],
            options.trim_end(),
        ))
    };
    let mut next: Vec<String> = vec![];
    match payload["code"].as_str().unwrap_or_default() {
        // The command again, naming the proposal, then the adopted document.
        "ambiguous_document" => {
            for which in ["--proposal", "--adopted"] {
                next.push(again(arguments, &[which.into()]));
            }
        }
        "no_git_baseline" => {
            next.extend(other("documents operations list", ""));
            next.extend(other("documents review", "--reviewer <reviewer>"));
        }
        // An export records the review itself when given a reviewer.
        "not_reviewed" if named.command == "documents export" => {
            next.push(again(
                &without_option(arguments, "--reviewer"),
                &["--reviewer <your-own-name>".into()],
            ));
        }
        // Apply writes what an export wrote, and the export records the review.
        "not_reviewed" if named.command == "documents apply" => {
            next.extend(other(
                "documents export",
                "--reviewer <your-own-name> --out",
            ));
        }
        // Of the documents a capture names, the one refused.
        "not_reviewed" if named.command == "spec capture" => {
            if let Some(id) = payload["document_id"].as_str() {
                next = vec![
                    suggest("documents review", &[id], "--reviewer <reviewer>"),
                    again(arguments, &[]),
                ];
            }
        }
        "not_reviewed" => next.extend(other("documents review", "--reviewer <reviewer>")),
        // A capture takes the structures of adopted documents.
        "structure_required" => {
            if named.command == "spec capture" {
                next = with_structures(&payload["documents"], arguments);
            }
            // All of them were for the command; a project may have hundreds.
            const LISTED: usize = 20;
            if let Some(documents) = payload["documents"].as_array_mut()
                && documents.len() > LISTED
            {
                let total = documents.len();
                documents.truncate(LISTED);
                payload["documents_total"] = json!(total);
            }
        }
        "structure_not_ready" if named.command == "spec capture" => {
            if let Some(id) = payload["document_id"].as_str() {
                next = vec![
                    suggest("documents structure-read", &[id], ""),
                    suggest("spec structure check", &[id], ""),
                    suggest(
                        "spec structure review",
                        &[id],
                        "--decision accepted --actor <reviewer> --reason <what-was-compared>",
                    ),
                    suggest("documents structure-save", &[id], ""),
                    suggest("documents review", &[id], "--reviewer <reviewer>"),
                    again(arguments, &[]),
                ];
                // What the check lists is resolved before a review accepts it.
                if payload["unresolved_total"].as_u64() > Some(0) {
                    let edit = suggest("spec structure edit", &[id], "--input <corrections.json>");
                    next.insert(2, edit);
                }
            }
        }
        "operation_has_dependents" => {
            // The last recorded goes first.
            if let Some(last) = payload["dependents"]
                .as_array()
                .and_then(|dependents| dependents.last())
                .and_then(Value::as_str)
            {
                next.extend(other(
                    "documents operations remove",
                    &format!("--id {}", word(last)),
                ));
            }
        }
        "range_occupied" => {
            if let Some(free) = payload["free_at"].as_str() {
                next.push(with_option(arguments, "--at", free));
            }
            // Rows inserted would leave what begins above them in the way.
            let clears = payload["not_moved"].is_null();
            if clears && place(arguments, "--make-room").is_none() {
                next.push(again(arguments, &["--make-room".into()]));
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
                next.push(with_option(
                    &without_option(arguments, "--id"),
                    "--drawing",
                    connector,
                ));
            }
            if !next.is_empty() {
                next.push(again(arguments, &[]));
            }
        }
        "target_not_found" if place(arguments, "--drawing").is_some() => {
            next.extend(other("documents operations list", ""));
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

    /// [`super::after_refusal`] of the command `given`, read as it is run.
    fn after_refusal(payload: Value, given: &[String]) -> Value {
        let line: Vec<std::ffi::OsString> = std::iter::once("arp4".into())
            .chain(given.iter().map(Into::into))
            .collect();
        let (_, _, named, _) = crate::arguments::parse(&line).unwrap();
        super::after_refusal(payload, given, &named)
    }

    /// Options may stand before the words of the command, be joined to their
    /// values, or end at a `--`: the commands suggested stay ones that run.
    #[test]
    fn a_refused_command_is_told_again_however_its_options_were_given() {
        let next = |code: Value, given: &str| {
            after_refusal(code, &arguments(given))["next_actions"].clone()
        };
        assert_eq!(
            next(
                json!({"code":"range_occupied","free_at":"A7"}),
                "documents tables add r.xlsx --sheet=概要 --at=A3 --values=t.yml --reason=(仮)",
            ),
            json!([
                "arp4 documents tables add r.xlsx --sheet=概要 --at=A7 --values=t.yml \"--reason=(仮)\"",
                "arp4 documents tables add r.xlsx --sheet=概要 --at=A3 --values=t.yml \"--reason=(仮)\" --make-room"
            ])
        );
        assert_eq!(
            next(
                json!({"code":"not_reviewed"}),
                "documents --root ../p apply 見積(案).xlsx --reason r --layout-reviewed",
            ),
            json!(["arp4 documents export \"見積(案).xlsx\" --reviewer <your-own-name> --out"])
        );
        assert_eq!(
            next(
                json!({"code":"not_reviewed"}),
                "documents --root ../p export --reviewer=me --out -- -a.xlsx",
            ),
            json!([
                "arp4 documents --root ../p export --out --reviewer <your-own-name> -- \"-a.xlsx\""
            ])
        );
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
            &arguments(
                "documents tables add report.xlsx --sheet 概要 --at A3 --values t.yml --reason 表",
            ),
        );
        assert_eq!(
            refused["next_actions"],
            json!([
                "arp4 documents tables add report.xlsx --sheet 概要 --at A7 --values t.yml --reason 表"
            ])
        );
    }

    /// Structures are taken of adopted documents alone, and with --root.
    #[test]
    fn a_capture_lacking_structures_is_told_again_with_the_documents_needing_them() {
        let next = |given: &str| {
            after_refusal(
                json!({"code":"structure_required","documents":["a b.xlsx","c/d.docx"]}),
                &[arguments(given), vec![".arp/documents/a b.xlsx".into()]].concat(),
            )["next_actions"]
                .clone()
        };
        assert_eq!(
            next(
                "spec capture --out i.json --extraction .arp/documents/e.txt .arp/changes/c/d.docx"
            ),
            json!([
                "arp4 documents adopt c/d.docx",
                "arp4 spec capture --out i.json --extraction .arp/documents/e.txt .arp/documents/c/d.docx \".arp/documents/a b.xlsx\" --root . --document \"a b.xlsx\" c/d.docx"
            ])
        );
        assert_eq!(
            next("spec capture --root p --out i.json --extraction p/.arp/documents/c/d.docx"),
            json!([
                "arp4 spec capture --root p --out i.json --extraction p/.arp/documents/c/d.docx \".arp/documents/a b.xlsx\" --document \"a b.xlsx\" c/d.docx"
            ])
        );
        assert_eq!(
            next("spec capture --out i.json --extraction C:/p/.arp/changes/c/d.docx")[0],
            "arp4 documents adopt c/d.docx --root C:/p"
        );
        assert_eq!(
            next("spec capture --out i.json --extraction=p/.arp/changes/c/d.docx --extraction"),
            json!([
                "arp4 documents adopt c/d.docx --root p",
                "arp4 spec capture --out i.json --extraction=p/.arp/documents/c/d.docx --extraction \".arp/documents/a b.xlsx\" --root p --document \"a b.xlsx\" c/d.docx"
            ])
        );
    }

    /// A capture names several documents, and the review is of the one refused.
    #[test]
    fn a_capture_refused_for_one_of_its_documents_names_that_one() {
        let capture =
            "spec capture --root p --out i.json --extraction e f --document a.xlsx b.xlsx";
        let refused = after_refusal(
            json!({"code":"not_reviewed","document_id":"b.xlsx"}),
            &arguments(capture),
        );
        assert_eq!(
            refused["next_actions"],
            json!([
                "arp4 documents review b.xlsx --reviewer <reviewer>",
                format!("arp4 {capture}")
            ])
        );
    }

    /// The correction is among the steps where places are left unresolved.
    #[test]
    fn a_structure_with_places_unresolved_is_told_to_be_corrected() {
        let steps = |unresolved: usize| {
            let refused = after_refusal(
                json!({"code":"structure_not_ready","document_id":"a.xlsx","unresolved_total":unresolved}),
                &arguments("spec capture --root . --out i.json --extraction e --document a.xlsx"),
            );
            let steps: Vec<String> =
                serde_json::from_value(refused["next_actions"].clone()).unwrap();
            steps
        };
        assert_eq!(steps(0).len(), 6);
        let steps = steps(2);
        assert_eq!(steps.len(), 7);
        assert!(steps[1].starts_with("arp4 spec structure check "));
        assert_eq!(
            steps[2],
            "arp4 spec structure edit a.xlsx --input <corrections.json>"
        );
        assert!(steps[3].starts_with("arp4 spec structure review "));
    }

    /// The commands name every document; the refusal beside them some.
    #[test]
    fn a_capture_of_many_documents_names_them_all_in_the_command_alone() {
        let documents: Vec<String> = (0..300).map(|n| format!("d{n}.xlsx")).collect();
        let refused = after_refusal(
            json!({"code":"structure_required","documents":documents}),
            &arguments("spec capture --root . --out i.json --extraction e"),
        );
        assert_eq!(refused["documents"].as_array().unwrap().len(), 20);
        assert_eq!(refused["documents_total"], 300);
        let command = refused["next_actions"][0].as_str().unwrap();
        assert!(command.ends_with(" d299.xlsx"), "{command}");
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
        // The commands of spec structure take the ID too, and are refused
        // before the command is run.
        let refused = super::after_refusal(
            json!({"code":"ambiguous_document"}),
            &arguments("spec structure read a.xlsx --sheet A&B"),
            &Named::default(),
        );
        assert_eq!(
            refused["next_actions"],
            json!([
                "arp4 spec structure read a.xlsx --sheet \"A&B\" --proposal",
                "arp4 spec structure read a.xlsx --sheet \"A&B\" --adopted"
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
        // A review takes no such option.
        assert_eq!(
            stale["next_actions"],
            json!([
                "arp4 documents operations list a/b.xlsx --proposal",
                "arp4 documents review a/b.xlsx --reviewer <reviewer>"
            ])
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
                "--sheet=S",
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
                "arp4 documents drawings delete book.xlsx --sheet=S --drawing d.xml#7 --reason \"不要 な図形\"",
                "arp4 documents drawings delete book.xlsx --sheet=S --drawing d.xml#6 --id s --reason \"不要 な図形\""
            ])
        );
        // A refusal that tells no command is left as it is.
        let plain = after_refusal(
            json!({"code":"invalid_values"}),
            &arguments("documents values b.xlsx --input v.json"),
        );
        assert!(plain.get("next_actions").is_none());
    }
}
