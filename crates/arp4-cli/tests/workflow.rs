use arp4_cli::data::{encoded, hash};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    /// The stages whose reply was previewed before it was submitted.
    previewed: RefCell<BTreeSet<String>>,
}

#[test]
fn status_summary_preserves_progress_and_decisions_without_task_diagnostics() {
    let f = Fixture::new();
    let id = f.state()["tasks"][0]["id"].as_str().unwrap().to_owned();
    assert!(
        !f.command(&["submit", "--task", &id, "--json", "{}", "--actor", "worker"])
            .status
            .success()
    );
    let before = fs::read(f.root.join("state.json")).unwrap();
    let full = f.call(&["status"]);
    let summary = f.call(&["status", "--summary"]);
    for key in [
        "status",
        "run_id",
        "next_actions",
        "blocked",
        "concerns",
        "escalation",
        "exports",
        "drafts",
        "notices",
    ] {
        assert_eq!(summary[key], full[key], "{key}");
    }
    let detailed_tasks = full["tasks"].as_array().unwrap();
    let short_tasks = summary["tasks"].as_array().unwrap();
    assert_eq!(short_tasks.len(), detailed_tasks.len());
    assert!(
        detailed_tasks
            .iter()
            .any(|task| task.get("diagnostics").is_some())
    );
    for (short, detailed) in short_tasks.iter().zip(detailed_tasks) {
        for key in [
            "task_ref",
            "stage",
            "state",
            "document",
            "failure_class",
            "retry_reason",
        ] {
            assert_eq!(short[key], detailed[key]);
        }
        assert!(short.get("diagnostics").is_none());
        if detailed.get("diagnostics").is_some() {
            assert_eq!(short["has_diagnostics"], true);
        }
    }
    assert!(summary.get("provenance").is_none());
    assert!(summary.to_string().len() < full.to_string().len());
    assert_eq!(before, fs::read(f.root.join("state.json")).unwrap());
}

#[test]
fn handoff_routes_worker_without_evidence_and_receipt_tracks_rejection_and_retirement() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    let before = fs::read(f.root.join("state.json")).unwrap();
    let assignment = f.call(&["handoff", "--task", &id[..8]]);
    assert_eq!(assignment["stage"], "extract");
    assert_eq!(assignment["agent"], "arp4-worker");
    assert_eq!(assignment["actor"], format!("arp4-worker-{}", &id[..8]));
    assert!(assignment.get("packet").is_none());
    assert!(assignment.get("context").is_none());
    assert!(assignment.get("reply_schema").is_none());
    assert!(serde_json::to_vec(&assignment).unwrap().len() < 1000);
    assert_eq!(
        f.call(&["receipt", "--task", &id[..8]])["submission_accepted"],
        Value::Null
    );
    assert_eq!(before, fs::read(f.root.join("state.json")).unwrap());

    // The prompt is all the agent is given: the actor, the working
    // directory, the command prefix and the first command.
    let prompt = assignment["prompt"].as_str().unwrap();
    let repository = f.root.ancestors().nth(4).unwrap();
    let run = f.root.file_name().unwrap().to_str().unwrap();
    for part in [
        format!("actor: arp4-worker-{}", &id[..8]),
        " spec workflow --root ".to_owned(),
        format!("--run-id {run}"),
        format!("read --task {} --max-bytes 12000", &id[..8]),
        "完了".to_owned(),
    ] {
        assert!(prompt.contains(&part), "{part}: {prompt}");
    }
    // The summary the parent assigns from carries the same handoff.
    let summary = f.call(&["status", "--summary"]);
    let row = summary["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["task_ref"] == id[..8])
        .unwrap();
    assert_eq!(row["handoff"]["prompt"], assignment["prompt"], "{summary}");
    assert_eq!(row["handoff"]["agent"], "arp4-worker");
    // The root and the run are taken after the subcommand too, where agents put them.
    let root = repository.to_str().unwrap();
    let trailing = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args([
            "spec",
            "workflow",
            "receipt",
            "--task",
            &id[..8],
            "--root",
            root,
            "--run-id",
            run,
        ])
        .current_dir(std::env::temp_dir())
        .output()
        .unwrap();
    assert!(
        trailing.status.success(),
        "{}",
        String::from_utf8_lossy(&trailing.stdout)
    );
    // Without --run-id the command is told the runs there are.
    let unnamed = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["spec", "workflow", "--root", root, "--run-id", "other"])
        .args(["read", "--task", &id[..8]])
        .output()
        .unwrap();
    let unnamed = String::from_utf8_lossy(&unnamed.stdout);
    assert!(
        unnamed.contains(&format!(
            "no workflow run other in .arp/work/workflow/: give --run-id with one of {run}"
        )),
        "{unnamed}"
    );

    assert!(
        !f.command(&["submit", "--task", id, "--json", "{}", "--actor", "worker"])
            .status
            .success()
    );
    let rejected = f.call(&["receipt", "--task", &id[..8]]);
    assert_eq!(rejected["submission_accepted"], false);
    assert_eq!(rejected["actor"], "worker");
    let reply = f.extraction(false);
    f.call(&[
        "submit",
        "--task",
        id,
        "--json",
        &reply.to_string(),
        "--actor",
        "worker",
        "--origin",
        "interactive-agent",
    ]);
    let receipt = f.call(&["receipt", "--task", &id[..8]]);
    assert_eq!(receipt["submission_accepted"], true);
    assert_eq!(receipt["state"], "retired");
    assert_eq!(receipt["actor"], "worker");
    assert_eq!(receipt["origin"], "interactive-agent");
    assert!(receipt.get("reply").is_none());
    assert!(receipt.get("reason").is_none());
    assert!(!f.command(&["handoff", "--task", id]).status.success());
    assert!(
        !f.command(&["receipt", "--task", "00000000"])
            .status
            .success()
    );
}

#[test]
fn draft_edits_preserve_good_items_and_revalidate_the_entire_reply() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    let good = f.extraction(false);
    let mut bad = good.clone();
    bad["items"][1]["section"] = json!("invalid");
    bad["items"][1]["extra"] = json!(true);
    let output = f.command(&["submit", "--task", id, "--json", &bad.to_string()]);
    assert!(!output.status.success());
    let rejected: Value = serde_json::from_slice(&output.stdout).unwrap();
    let revision = rejected["error"]["draft"].clone();
    assert!(revision.is_string(), "{rejected}");
    assert_eq!(f.state()["tasks"][0]["state"], "pending");
    assert!(f.state()["replies"]["doc"].is_null());
    let view = f.call(&["read", "--task", id, "--pointer", "draft"]);
    assert_eq!(view["value"]["revision"], revision);

    // One error is fixed; the next draft still contains the untouched good item.
    let patch = json!({"draft":revision,"set":{"/items/1/section":"process"}});
    let other = Fixture::new();
    let other_id = other.state()["tasks"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(other_id, id);
    assert!(
        !other
            .command(&[
                "submit",
                "--task",
                &other_id,
                "--json",
                &other.wire(f.internal(bad.clone())).to_string()
            ])
            .status
            .success()
    );
    let other_before = other.state();
    let output = other.command(&["submit", "--task", &other_id, "--json", &patch.to_string()]);
    let error: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(error["error"]["code"], "draft_conflict");
    assert_eq!(other.state(), other_before);
    let before = f.state();
    let preview = f.command(&["validate-reply", "--task", id, "--json", &patch.to_string()]);
    assert!(!preview.status.success());
    assert_eq!(f.state(), before);
    let output = f.command(&["submit", "--task", id, "--json", &patch.to_string()]);
    assert!(!output.status.success());
    let rejected: Value = serde_json::from_slice(&output.stdout).unwrap();
    let revised = rejected["error"]["draft"].clone();
    assert_ne!(revision, revised);
    let stored = f.object(&f.state()["tasks"][0]["rejected_reply"]);
    assert_eq!(stored["items"][0], good["items"][0]);
    assert_eq!(stored["items"][1]["section"], "process");

    // Stale patches and unsafe full replies cannot overwrite the current draft.
    let before = f.state();
    let output = f.command(&["submit", "--task", id, "--json", &patch.to_string()]);
    let error: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(error["error"]["code"], "draft_conflict");
    for bad in [
        json!({"draft":revised,"set":{"/items/1":{},"/items/1/name":"x"}}),
        json!({"draft":revised,"set":{"/document":"other"}}),
        {
            let mut value = good.clone();
            value["document"] = json!("other");
            value
        },
        {
            let mut value = good.clone();
            value["items"][1]["key"] = json!("a");
            value
        },
    ] {
        let output = f.command(&["submit", "--task", id, "--json", &bad.to_string()]);
        assert!(!output.status.success(), "{bad}");
        assert_eq!(f.state(), before);
    }
    let patch = json!({"draft":revised,"remove":["/items/1/extra"]});
    assert_eq!(
        f.call(&["validate-reply", "--task", id, "--json", &patch.to_string()])["valid"],
        true
    );
    assert_eq!(f.state(), before);
    f.call(&["submit", "--task", id, "--json", &patch.to_string()]);
    assert_eq!(f.wire(f.object(&f.state()["replies"]["doc"])), good);
    let state = f.state();
    let submission = state["submissions"].as_array().unwrap().last().unwrap();
    assert_eq!(f.object(&submission["correction"]), patch);
    assert!(
        f.state()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|task| task["stage"] != "extract")
    );
}

#[test]
fn draft_patch_rechecks_review_coverage_and_is_bound_to_its_task() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    let task = &tasks[0];
    let id = task["id"].as_str().unwrap();
    let mut bad = f.review(task, json!([]));
    bad["audits"] = json!([]);
    assert!(
        !f.command(&["submit", "--task", id, "--json", &bad.to_string()])
            .status
            .success()
    );
    let revision =
        f.call(&["read", "--task", id, "--pointer", "draft"])["value"]["revision"].clone();
    let patch = json!({"draft":revision,"set":{"/audits":f.review(task, json!([]))["audits"]}});
    let before = f.state();
    if tasks.len() > 1 {
        let output = f.command(&[
            "submit",
            "--task",
            tasks[1]["id"].as_str().unwrap(),
            "--json",
            &patch.to_string(),
        ]);
        assert!(!output.status.success());
        assert_eq!(f.state(), before);
    }
    f.call(&["submit", "--task", id, "--json", &patch.to_string()]);
}

#[test]
fn reply_wrapping_is_normalized_without_repairing_ambiguous_json() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap().to_ascii_uppercase();
    let reply = f.extraction(false);
    let wrapped = format!("\u{feff}  ```json\r\n{reply}\r\n```\r\n");
    let path = f.temp.path().join("wrapped.json");
    fs::write(&path, &wrapped).unwrap();
    assert_eq!(
        f.call(&[
            "validate-reply",
            "--task",
            &id,
            "--reply",
            path.to_str().unwrap()
        ])["valid"],
        true
    );
    assert_eq!(
        f.call(&["validate-reply", "--task", &id, "--json", &wrapped])["valid"],
        true
    );
    let before = f.state();
    for text in [
        "```json\n{\"items\":[],\"items\":[]}\n```",
        "Explanation\n{}",
        "```json\n{}",
        "{\"items\":[],}",
    ] {
        assert!(
            !f.command(&["submit", "--task", &id, "--json", text])
                .status
                .success()
        );
        assert_eq!(f.state(), before);
    }
}

#[test]
fn restructuring_can_defer_without_mutation_or_reissue() {
    let f = Fixture::new();
    let mut reply = f.extraction(false);
    reply["items"][1]["subject"] = json!("a");
    f.submit(&f.state()["tasks"][0], &reply);
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "restructure");
    let before = f.state()["replies"].clone();
    let deferred = f.wire(json!({"bases":task["bases"],"defer":{"kind":"information_required","reason":"Need the source author's decision"}}));
    let id = task["id"].as_str().unwrap();
    for bad in [
        json!({"defer":{"kind":"unresolved","reason":"  "}}),
        json!({"defer":{"kind":"unresolved","reason":"Need decision"},"edits":[],"mapping":[]}),
    ] {
        assert!(
            !f.command(&["validate-reply", "--task", id, "--json", &bad.to_string()])
                .status
                .success()
        );
    }
    assert_eq!(
        f.call(&[
            "validate-reply",
            "--task",
            id,
            "--json",
            &deferred.to_string()
        ])["valid"],
        true
    );
    assert_eq!(f.state()["replies"], before);
    f.submit(&task, &deferred);
    assert_eq!(f.state()["replies"], before);
    assert_eq!(f.unresolved()[0]["code"], "restructure_deferred");
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        assert!(matches!(
            task["stage"].as_str(),
            Some("review" | "global-review")
        ));
        f.submit(&task, &f.review(&task, json!([])));
    }
    for _ in 0..2 {
        f.call(&["advance"]);
        assert_eq!(f.state()["status"], "needs_decision");
        assert_eq!(f.state()["replies"], before);
        assert!(f.state()["tasks"].as_array().unwrap().is_empty());
    }
    reply["items"][0]["name"] = json!("Revised source interpretation");
    let updated = f.temp.path().join("updated.json");
    // update reads a reply file with the same transport normalization as submit.
    fs::write(&updated, format!("\u{feff}```json\n{reply}\n```\n")).unwrap();
    f.call(&["update", "--reply", updated.to_str().unwrap()]);
    assert!(f.unresolved().as_array().is_none_or(Vec::is_empty));
    assert_eq!(f.state()["tasks"][0]["stage"], "restructure");
}

#[test]
fn one_finding_repairs_items_on_distinct_sheets_atomically() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let findings = if task["stage"] == "review" {
            json!([{"message":"Align the two names","items":["doc/a","doc/b"],"action":"field_repair"}])
        } else {
            json!([])
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(task["stage"], "repair");
    assert_eq!(f.object(&task["scope"])["allowed_keys"], json!(["a", "b"]));
    f.submit(
        task,
        &json!({"base":f.object(&task["scope"])["base"],"changes":[
            {"key":"a","set":{"name":"A state","/classification/reason":"Source A"}},
            {"key":"b","set":{"name":"B state","/classification/reason":"Source B"}}
        ]}),
    );
    let reply = f.object(&f.state()["replies"]["doc"]);
    assert_eq!(reply["items"][0]["name"], "A state");
    assert_eq!(reply["items"][1]["classification"]["reason"], "Source B");
}

#[test]
fn restructuring_edits_open_issues_without_echoing_items() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let findings = if task["stage"] == "review" {
            json!([{"message":"Record the ambiguity","items":["doc/a"],"action":"scoped_restructure"}])
        } else {
            json!([])
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let task = f.state()["tasks"][0].clone();
    let before = f.object(&f.state()["replies"]["doc"]);
    f.submit(&task, &json!({"bases":task["bases"],"edits":[{"document":"doc","add":[],"remove":[],"changes":[],"open_issues":["Need owner clarification"]}],"mapping":[]}));
    let after = f.object(&f.state()["replies"]["doc"]);
    assert_eq!(after["items"], before["items"]);
    assert_eq!(after["open_issues"], json!(["Need owner clarification"]));
}

#[test]
fn interactive_usage_is_recorded_and_unknown_cost_is_not_zero() {
    let f = Fixture::new();
    assert!(f.call(&["status"])["provenance"]["reported_cost_usd"].is_null());
    let id = f.state()["tasks"][0]["id"].as_str().unwrap().to_owned();
    let usage = f.temp.path().join("usage.json");
    write(&usage, &json!({"reported_cost_usd":-1}));
    let reply = f.extraction(false).to_string();
    let args = [
        "submit",
        "--task",
        &id,
        "--json",
        &reply,
        "--origin",
        "interactive-agent",
        "--usage-file",
        usage.to_str().unwrap(),
    ];
    assert!(!f.command(&args).status.success());
    assert!(f.state()["submissions"].as_array().unwrap().is_empty());
    write(
        &usage,
        &json!({"reported_cost_usd":0.25,"usage":{"input_tokens":100,"output_tokens":20}}),
    );
    f.call(&args);
    let history = f.call(&["history"]);
    assert_eq!(history["reported_cost_usd"], 0.25);
    assert_eq!(history["cost_complete"], true);
    assert_eq!(history["submissions"][0]["usage"]["input_tokens"], 100);
    let task = f.state()["tasks"][0].clone();
    f.submit(&task, &f.review(&task, json!([])));
    let history = f.call(&["history"]);
    assert_eq!(history["reported_cost_usd"], 0.25);
    assert_eq!(history["cost_complete"], false);
    assert_eq!(history["unmeasured_calls"], 1);
}

#[test]
fn reason_file_preserves_submit_and_retry_text() {
    let reason = "  evidence に {\"source\":\"ringi-ai-platform/s7\",\"quote\":\"2025年度に PoC 実施済み\"}\r\npath: \\\"quoted\\\"\n末尾  \n";
    for bom in ["", "\u{feff}"] {
        let f = Fixture::new();
        let path = f.temp.path().join("reason with spaces.txt");
        fs::write(&path, format!("{bom}{reason}")).unwrap();
        let mut state = f.state();
        let task = state["tasks"][0]["id"].as_str().unwrap().to_owned();
        state["tasks"][0]["state"] = json!("failed");
        write(&f.root.join("state.json"), &state);
        f.call(&[
            "retry",
            "--task",
            &task,
            "--reason-file",
            path.to_str().unwrap(),
        ]);
        assert_eq!(f.state()["tasks"][0]["retry_reason"], reason);
        assert_eq!(f.state()["tasks"][0]["state"], "pending");
        let reply = f.temp.path().join("reply.json");
        write(&reply, &f.extraction(false));
        f.call(&[
            "submit",
            "--task",
            &task,
            "--reply",
            reply.to_str().unwrap(),
            "--reason-file",
            path.to_str().unwrap(),
        ]);
        assert_eq!(f.state()["submissions"][0]["reason"], reason);
    }
}

#[test]
fn late_usage_targets_one_submission_and_never_double_counts_or_overwrites() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    f.command(&["submit", "--task", id, "--json", "{}"]);
    f.submit(&task, &f.extraction(false));
    assert_eq!(f.call(&["receipt", "--task", id])["submission"], 2);
    let usage = f.temp.path().join("late-usage.json");
    let args = [
        "record-usage",
        "--task",
        &id[..8],
        "--submission",
        "2",
        "--usage-file",
        usage.to_str().unwrap(),
    ];
    write(
        &usage,
        &json!({"usage":{"input_tokens":100,"output_tokens":20}}),
    );
    let history = f.call(&args);
    assert_eq!(history["submissions"][1]["submission"], 2);
    assert_eq!(history["submissions"][1]["usage"]["input_tokens"], 100);
    assert!(history["submissions"][0]["usage"].is_null());
    assert_eq!(history["cost_complete"], false);
    assert_eq!(history["token_usage_complete"], false);
    assert_eq!(history["unmeasured_token_calls"], 1);
    assert_eq!(f.call(&args), history);
    let saved = f.state();
    write(
        &usage,
        &json!({"reported_cost_usd":0.25,"usage":{"input_tokens":101}}),
    );
    assert!(!f.command(&args).status.success());
    assert_eq!(f.state(), saved); // no partial cost write on conflicting tokens
    write(
        &usage,
        &json!({"reported_cost_usd":0.25,"usage":{"input_tokens":100}}),
    );
    assert_eq!(f.call(&args)["reported_cost_usd"], 0.25);
    write(
        &usage,
        &json!({"reported_cost_usd":0.01,"usage":{"input_tokens":10,"output_tokens":2}}),
    );
    let mut first = args;
    first[4] = "1";
    let history = f.call(&first);
    assert_eq!(history["cost_complete"], true);
    assert_eq!(history["token_usage_complete"], true);
    assert_eq!(f.call(&first), history);
    first[4] = "3";
    assert!(!f.command(&first).status.success());
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
    let exported = f.state()["exports"].clone();
    let last = f.call(&["history"])["submissions"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    f.call(&[
        "record-usage",
        "--task",
        last["task_ref"].as_str().unwrap(),
        "--submission",
        "1",
        "--usage-file",
        usage.to_str().unwrap(),
    ]);
    assert_eq!(f.state()["exports"], exported); // publication-time provenance is immutable
    f.call(&["export"]);
}

#[test]
fn structural_and_field_findings_share_one_atomic_correction() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    let manual =
        json!({"message":"Need source owner decision","items":[],"action":"manual_triage"});
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let read = f.call(&[
            "read",
            "--task",
            task["id"].as_str().unwrap(),
            "--pointer",
            "context",
        ]);
        assert!(read["entries"][0]["value"].get("confirmation").is_none());
        let findings = if task["stage"] == "review" {
            json!([
                {"message":"Correct A structure","items":["doc/a"],"action":"scoped_restructure"},
                {"message":"Correct B name","items":["doc/b"],"action":"field_repair"},manual
            ])
        } else {
            json!([])
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let state = f.state();
    assert_eq!(state["tasks"].as_array().unwrap().len(), 1);
    let task = &state["tasks"][0];
    assert_eq!(task["stage"], "restructure");
    let context = f.object(&task["context"]);
    assert!(
        context["findings"]
            .to_string()
            .contains("Correct A structure")
    );
    assert!(context["findings"].to_string().contains("Correct B name"));
    assert!(
        !context["findings"]
            .to_string()
            .contains("Need source owner decision")
    );
    let mut reply = f.extraction(false);
    reply["items"][0]["name"] = json!("Corrected A");
    reply["items"][1]["name"] = json!("Corrected B");
    f.submit(
        task,
        &json!({"bases":task["bases"],"replacements":[reply],"mapping":[]}),
    );
    let state = f.state();
    assert_eq!(state["round"], 1);
    assert_eq!(state["findings"], json!([manual]));
    assert!(
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["stage"] == "review" || t["stage"] == "global-review")
    );
    let status = f.call(&["status"]);
    let concern = status["concerns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["finding"] == manual)
        .unwrap();
    assert!(
        arp4_cli::semantic_contract::errors(
            &arp4_cli::semantic_contract::workflow_report_schemas()["concerns"],
            &status["concerns"]
        )
        .unwrap()
        .is_empty()
    );
    assert_eq!(concern["status"], "needs_decision");
    for task in state["tasks"].as_array().unwrap().clone() {
        assert_eq!(
            f.object(&task["context"])["escalation"]["concerns"][0]["id"],
            concern["id"]
        );
        f.submit(&task, &f.review(&task, json!([])));
    }
    let draft = read(&f.root.join("draft/open-issues.json"));
    assert_eq!(draft["concerns"][0]["id"], concern["id"]);
}

#[test]
fn unscoped_restructure_keeps_all_documents_when_combined_with_local_repairs() {
    let f = two_documents("combined-defer", false, &[]);
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let findings = if task["stage"] == "global-review" {
            json!([{"message":"Missing cross-document claim; inspect both originals","items":[],"action":"scoped_restructure"}])
        } else if task["document"] == "doc" {
            json!([{"message":"Correct local name","items":["doc/a"],"action":"field_repair"}])
        } else {
            json!([])
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let state = f.state();
    assert_eq!(state["tasks"].as_array().unwrap().len(), 1);
    let task = &state["tasks"][0];
    assert_eq!(task["stage"], "restructure");
    assert_eq!(task["bases"].as_object().unwrap().len(), 2);
    f.submit(task, &json!({"bases":task["bases"],"defer":{"kind":"information_required","reason":"Need original owner clarification"}}));
    let state = f.state();
    assert_eq!(state["replies"], task["bases"]);
    assert_eq!(state["round"], 0);
    assert_eq!(state["status"], "needs_decision");
    let concerns = f.call(&["status"])["concerns"].clone();
    assert_eq!(concerns.as_array().unwrap().len(), 2);
    assert!(
        concerns
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["status"] == "needs_decision")
    );
    f.call(&["advance"]);
    assert_eq!(f.state(), state);
}

#[test]
fn preview_exposes_coverage_loss_and_retired_task_is_distinguishable() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let mut reply = f.extraction(true);
    let id = task["id"].as_str().unwrap();
    reply["items"][0]["evidence"] = json!([{"source":"s1","quote":"enabled"}]);
    let preview = f.call(&["validate-reply", "--task", id, "--json", &reply.to_string()]);
    let coverage = &preview["quality_check"]["coverage"]["after"];
    assert!(
        coverage["covered_characters"].as_u64().unwrap() < coverage["characters"].as_u64().unwrap()
    );
    assert!(!coverage["uncovered"].as_array().unwrap().is_empty());
    f.submit(&task, &f.extraction(true));
    let retired = f.call(&["inspect", "--task", &id[..8]]);
    assert_eq!(retired["state"], "retired");
    assert_eq!(retired["submission_accepted"], true);
    let repair = f.state()["tasks"][0].clone();
    let preview = f.call(&[
        "validate-reply",
        "--task",
        repair["id"].as_str().unwrap(),
        "--json",
        &json!({"changes":[{"key":"a","set":{"evidence":[{"source":"s1","quote":"enabled"}]}}]})
            .to_string(),
    ]);
    let coverage = &preview["quality_check"]["coverage"];
    assert!(
        coverage["after"]["covered_characters"].as_u64().unwrap()
            < coverage["before"]["covered_characters"].as_u64().unwrap()
    );
    assert_eq!(f.state()["tasks"][0]["state"], "pending");
}

#[test]
fn invalid_reason_inputs_do_not_change_state_or_objects() {
    let f = Fixture::new();
    let state = f.state();
    let task = state["tasks"][0]["id"].as_str().unwrap();
    let path = f.temp.path().join("reason.txt");
    let reply = f.temp.path().join("reply.json");
    write(&reply, &f.extraction(false));
    let before = fs::read(f.root.join("state.json")).unwrap();
    let objects = fs::read_dir(f.root.join("objects")).unwrap().count();
    for contents in [
        None,
        Some(&b""[..]),
        Some("\u{feff} \r\n\t".as_bytes()),
        Some(&b"\xff"[..]),
        Some(&b"valid"[..]),
    ] {
        if let Some(contents) = contents {
            fs::write(&path, contents).unwrap();
        }
        for command in ["submit", "retry"] {
            let mut args = vec![
                command,
                "--task",
                task,
                "--reason-file",
                path.to_str().unwrap(),
            ];
            if command == "submit" {
                args.extend(["--reply", reply.to_str().unwrap()]);
            }
            if contents == Some(&b"valid"[..]) {
                args.extend(["--reason", "conflicting inline reason"]);
            }
            let output = f.command(&args);
            assert!(!output.status.success());
            let error = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(error.contains("reason"), "{error}");
            assert_eq!(fs::read(f.root.join("state.json")).unwrap(), before);
            assert_eq!(
                fs::read_dir(f.root.join("objects")).unwrap().count(),
                objects
            );
        }
    }
    assert!(!f.command(&["retry", "--task", task]).status.success());
}

#[cfg(windows)]
#[test]
fn reason_file_submit_through_windows_powershell_preserves_quotes() {
    let f = Fixture::new();
    let reason = "evidence に {\"source\":\"ringi-ai-platform/s7\",\"quote\":\"2025年度に PoC 実施済み\"}\r\n";
    let reason_path = f.temp.path().join("reason with spaces.txt");
    fs::write(&reason_path, reason).unwrap();
    let reply_path = f.temp.path().join("reply.json");
    write(&reply_path, &f.extraction(false));
    let state = f.state();
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let output = Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command",
            "& $env:ARP_TEST_EXE spec workflow --root $env:ARP_TEST_ROOT submit --task $env:ARP_TEST_TASK --reply $env:ARP_TEST_REPLY --reason-file $env:ARP_TEST_REASON; exit $LASTEXITCODE"])
        .env("ARP_TEST_EXE", env!("CARGO_BIN_EXE_arp4"))
        .env("ARP_TEST_ROOT", f.temp.path())
        .env("ARP_TEST_TASK", state["tasks"][0]["id"].as_str().unwrap())
        .env("ARP_TEST_REPLY", reply_path)
        .env("ARP_TEST_REASON", reason_path)
        .output().unwrap();
    assert!(
        output.status.success(),
        "{} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(f.state()["submissions"][0]["reason"], reason);
}

#[test]
fn overlapping_exclusion_is_rejected_without_completing_task() {
    let f = Fixture::new();
    let state = f.state();
    let task = state["tasks"][0]["id"].as_str().unwrap();
    let mut reply = f.extraction(false);
    reply["exclusions"] = json!([{"evidence":{"source":"s1","quote":"A"},"reason":"decoration"}]);
    for command in ["validate-reply", "submit"] {
        let output = f.command(&[command, "--task", task, "--json", &reply.to_string()]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("excluded_span_overlap"));
        assert_eq!(f.state()["tasks"][0]["state"], "pending");
    }
    reply["items"][0]["evidence"] = json!([{"source":"s1","quote":"enabled"}]);
    assert_eq!(
        f.call(&[
            "validate-reply",
            "--task",
            task,
            "--json",
            &reply.to_string()
        ])["valid"],
        true
    );
}
impl Fixture {
    fn new() -> Self {
        Self::with_granularity("adaptive")
    }
    fn with_granularity(granularity: &str) -> Self {
        Self::with_review_plan(granularity, false)
    }
    fn with_review_plan(granularity: &str, omit: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        arp4_cli::project::init(temp.path(), "docs").unwrap();
        // This scripted agent parses machine-readable JSON views.
        let config_path = (temp.path()).join(".arp/config.yml");
        let mut config = arp4_cli::data::read(&config_path, None).unwrap();
        config["agent_read_format"] = json!("json");
        arp4_cli::data::write(&config_path, &config).unwrap();
        let root = temp.path().join(".arp/work/workflow/current");
        let input = temp.path().join("input.json");
        let sources: Vec<_> = ["A","B"].iter().enumerate().map(|(i,sheet)| {
            let location = format!("/sheets/{i}/cells/0/value");
            json!({"id":hash(&encoded(&json!(["doc",location]))),"document":"doc","location":location,"text":format!("{sheet} enabled"),
                "context":{"sheet":sheet,"row":1,"column":1,"cell":"A1","number_format":"General"}})
        }).collect();
        write(
            &input,
            &json!({"schema_version":1,"structure_requirements":{"doc":[]},"revisions":{"doc":"a".repeat(64)},"sources":sources,"warnings":[]}),
        );
        let fixture = Self {
            temp,
            root,
            previewed: RefCell::default(),
        };
        let plan = fixture.temp.path().join("review-plan.json");
        let mut args = vec![
            "init",
            "--input",
            input.to_str().unwrap(),
            "--review-granularity",
            granularity,
        ];
        if omit {
            write(
                &plan,
                &json!({"omitted_sources":{read(&input)["sources"][1]["id"].as_str().unwrap():"Limited review budget"}}),
            );
            args.extend(["--review-plan", plan.to_str().unwrap()]);
        }
        fixture.call(&args);
        fixture
    }
    fn command(&self, args: &[&str]) -> std::process::Output {
        self.process(args).output().unwrap()
    }
    fn process(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_arp4"));
        command
            .env("PATH", "")
            .args([
                "spec",
                "workflow",
                "--root",
                self.temp.path().to_str().unwrap(),
            ])
            .args(["--run-id", self.root.file_name().unwrap().to_str().unwrap()])
            .args(args);
        command
    }
    fn call(&self, args: &[&str]) -> Value {
        let output = self.command(args);
        if !output.status.success() && self.root.join("state.json").exists() {
            let state = self.state();
            if let Some(runs) = state["runs"].as_array() {
                for run in runs {
                    for name in ["call.run.json", "call.stderr", "call.stdout"] {
                        if let Some(digest) = run["artifacts"][name].as_str()
                            && let Ok(bytes) =
                                fs::read(self.root.join(format!("objects/{digest}.json")))
                        {
                            eprintln!("{name}: {}", String::from_utf8_lossy(&bytes));
                        }
                    }
                }
            }
        }
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn state(&self) -> Value {
        read(&self.root.join("state.json"))
    }
    /// Deferred findings, which the state keeps as an object reference.
    fn unresolved(&self) -> Value {
        let state = self.state();
        if state["unresolved"].is_null() {
            json!([])
        } else {
            self.object(&state["unresolved"])
        }
    }
    fn object(&self, digest: &Value) -> Value {
        let digest = digest.as_str().unwrap();
        let path = self.root.join(format!("objects/{digest}.json"));
        let bytes = if path.exists() {
            fs::read(path).unwrap()
        } else {
            let mut archive =
                zip::ZipArchive::new(fs::File::open(self.root.join("archive.zip")).unwrap())
                    .unwrap();
            let mut bytes = Vec::new();
            archive
                .by_name(digest)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            bytes
        };
        serde_json::from_slice(&bytes).unwrap()
    }
    fn internal(&self, mut value: Value) -> Value {
        let refs = self.state()["transport_refs"].clone();
        if let Some(reference) = value["packet"].as_str()
            && let Some(digest) = refs.get(reference)
        {
            value["packet"] = digest.clone();
        }
        value
    }
    fn wire(&self, mut value: Value) -> Value {
        fn convert(value: &mut Value, refs: &serde_json::Map<String, Value>) {
            for key in ["packet", "parent_packet", "contract", "base", "draft"] {
                if let Some(value) = value.get_mut(key)
                    && let Some((reference, _)) = refs.iter().find(|(_, digest)| *digest == value)
                {
                    *value = json!(reference);
                }
            }
            if let Some(bases) = value.get_mut("bases").and_then(Value::as_object_mut) {
                for value in bases.values_mut() {
                    if let Some((reference, _)) = refs.iter().find(|(_, digest)| *digest == value) {
                        *value = json!(reference);
                    }
                }
            }
            if let Some(replies) = value.get_mut("replacements").and_then(Value::as_array_mut) {
                for reply in replies {
                    convert(reply, refs);
                }
            }
        }
        convert(
            &mut value,
            self.state()["transport_refs"].as_object().unwrap(),
        );
        value
    }
    fn extraction(&self, assumed: bool) -> Value {
        let packet = self.object(&self.state()["packets"]["doc"]);
        let items: Vec<_> = [("a","s1"),("b","s2")].iter().map(|(key,reference)| json!({"key":key,"name":key,"section":"process","subject":key,"property":"state",
            "condition":if assumed && *key == "a" {json!({"basis":"assumed","text":"inferred","reason":"test"})} else {json!({"basis":"unspecified"})},
            "value":{"kind":"text","text":"enabled"},"statement":format!("{key} enabled"),"verification":"check source","evidence":[reference],
            "classification":{"category":"specification","module":"app","requirements":[],"related":[],"reason":"explicit state"}})).collect();
        self.wire(json!({"packet":packet["packet"],"document":"doc","modules":{"app":"Application"},"items":items,"exclusions":[],"open_issues":[]}))
    }
    fn submit(&self, task: &Value, reply: &Value) -> Value {
        let reply = &self.wire(reply.clone());
        let path = self.temp.path().join("reply.json");
        write(&path, reply);
        // Exercise the same preview for extraction, linking, repair, restructure and review,
        // once a stage: each preview starts the CLI twice or more.
        let stage = task["stage"].as_str().unwrap().to_owned();
        if self.previewed.borrow_mut().insert(stage) {
            self.preview(task, reply, &path);
        }
        let result = self.call(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap(),
        ]);
        assert_eq!(result["receipt"]["submission_accepted"], true);
        assert_eq!(result["receipt"]["task_id"], task["id"]);
        result
    }
    /// Checks that the task's template matches the reply and that previewing the
    /// reply writes nothing.
    fn preview(&self, task: &Value, reply: &Value, path: &Path) {
        let before = fs::read(self.root.join("state.json")).unwrap();
        let count = fs::read_dir(self.root.join("objects")).unwrap().count();
        let template = self.call(&[
            "read",
            "--task",
            task["id"].as_str().unwrap(),
            "--pointer",
            "/reply_template",
        ]);
        let template = &template["value"];
        if task["stage"] == "repair" {
            assert_eq!(template["base"], reply["base"]);
            let scope = self.call(&[
                "read",
                "--task",
                task["id"].as_str().unwrap(),
                "--pointer",
                "/scope/base",
            ]);
            assert_eq!(scope["value"], reply["base"]);
        } else if task["stage"] == "restructure" {
            assert_eq!(template["bases"], reply["bases"]);
        } else {
            assert_eq!(template["packet"], reply["packet"]);
            if task["stage"] == "review" || task["stage"] == "global-review" {
                assert_eq!(template["scope"], reply["scope"]);
                assert_eq!(template["sheet"], reply["sheet"]);
            }
        }
        self.call(&[
            "validate-reply",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap(),
        ]);
        assert_eq!(before, fs::read(self.root.join("state.json")).unwrap());
        assert_eq!(
            count,
            fs::read_dir(self.root.join("objects")).unwrap().count()
        );
    }
    fn review(&self, task: &Value, findings: Value) -> Value {
        let packet = self.object(&task["packet"]);
        let mut refs: Vec<_> = packet["sources"]["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r[0].clone())
            .collect();
        if task["context"].is_string() {
            let context = self.object(&task["context"]);
            if let Some(required) = context["confirmation"]["required_sources"].as_array() {
                refs = required.clone();
            }
        }
        let mut result = json!({"packet":packet["packet"],"document":packet["document"],"audits":if refs.is_empty() {json!([])} else {json!([{"sources":refs,"rationale":"Fixture checked original source and claims"}])},"findings":findings});
        for key in ["sheet", "scope"] {
            if let Some(v) = packet.get(key) {
                result[key] = v.clone();
            }
        }
        self.wire(result)
    }
}
fn write(path: &Path, v: &Value) {
    fs::write(path, serde_json::to_vec(v).unwrap()).unwrap();
}

#[test]
fn explicit_review_plan_keeps_context_and_reports_actual_coverage() {
    let f = Fixture::with_review_plan("adaptive", true);
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    let task = tasks.iter().find(|t| t["stage"] == "review").unwrap();
    let packet = f.object(&task["packet"]);
    assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(
        packet["context_sources"]["rows"].as_array().unwrap().len(),
        1
    );
    for task in &tasks {
        f.submit(task, &f.review(task, json!([])));
    }
    let state = f.state();
    assert_eq!(state["status"], "complete");
    let model = f.object(&state["exports"]["model.json"]);
    assert_eq!(model["audits"].as_array().unwrap().len(), 1);
    assert_eq!(
        model["review"]["plan"]["omitted_sources"]
            .as_object()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(model["review"]["global"], true);
}
fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn changed_sheet_reextracts_only_its_scope_and_reuses_unaffected_review() {
    let f = Fixture::with_granularity("sheet");
    let original = f.extraction(false);
    f.submit(&f.state()["tasks"][0], &original);
    let unaffected = f.state()["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| f.object(&t["packet"])["sheet"] == "B")
        .unwrap()
        .clone();
    f.submit(&unaffected, &f.review(&unaffected, json!([])));
    let path = f.temp.path().join("input.json");
    let mut input = read(&path);
    input["sources"][0]["text"] = json!("A disabled");
    input["revisions"]["doc"] = json!("b".repeat(64));
    write(&path, &input);
    f.call(&["update", "--input", path.to_str().unwrap()]);
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["incremental"], true);
    let packet = f.object(&task["packet"]);
    assert_eq!(packet["scope"]["sources"], json!(["s1"]));
    assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 1);
    f.call(&["compact"]);
    let mut reply = original.clone();
    reply["packet"] = packet["packet"].clone();
    reply["items"].as_array_mut().unwrap().truncate(1);
    reply["items"][0]["value"]["text"] = json!("disabled");
    reply["items"][0]["statement"] = json!("A disabled");
    f.submit(&task, &reply);
    let state = f.state();
    let merged = f.object(&state["replies"]["doc"]);
    assert_eq!(merged["items"][0], original["items"][1]);
    assert_eq!(state["tasks"][0]["stage"], "link");
    let task = &state["tasks"][0];
    let packet = f.object(&task["packet"]);
    f.submit(task, &json!({"packet":packet["packet"],"links":[{"item":"doc/a","requirements":[],"related":[]}],"open_issues":[]}));
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| f.object(&t["packet"])["sheet"] != "B"));
    for task in tasks {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
    assert_eq!(f.state()["runs"].as_array().unwrap().len(), 0);
}

#[test]
fn physical_offset_update_keeps_extraction_and_completed_review() {
    let f = Fixture::with_granularity("sheet");
    let path = f.temp.path().join("input.json");
    let mut input = read(&path);
    for source in input["sources"].as_array_mut().unwrap() {
        source["context"]["position"] = json!({"kind":"paragraph","headings":[],"columns":[],"line_start":1,"line_end":1,"byte_start":0,"byte_end":9});
    }
    write(&path, &input);
    f.call(&["update", "--input", path.to_str().unwrap()]);
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    let done = f.state()["tasks"][0].clone();
    f.submit(&done, &f.review(&done, json!([])));
    let before = f.state();
    for source in input["sources"].as_array_mut().unwrap() {
        source["context"]["position"]["line_start"] = json!(5);
        source["context"]["position"]["line_end"] = json!(5);
        source["context"]["position"]["byte_start"] = json!(4);
        source["context"]["position"]["byte_end"] = json!(13);
    }
    input["revisions"]["doc"] = json!("b".repeat(64));
    write(&path, &input);
    f.call(&["update", "--input", path.to_str().unwrap()]);
    let after = f.state();
    assert_eq!(before["replies"], after["replies"]);
    assert_eq!(after["tasks"].as_array().unwrap().len(), 2);
    assert!(
        after["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["stage"] != "extract")
    );
    for task in after["tasks"].as_array().unwrap() {
        f.submit(task, &f.review(task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
    let output = f.object(&f.state()["exports"]["model.json"]);
    assert_eq!(output["input_hash"], hash(&encoded(&input)));
}

#[test]
fn incremental_replacement_reopens_dangling_relationships_and_rejects_key_collision() {
    let f = Fixture::new();
    let mut original = f.extraction(false);
    original["items"][1]["classification"]["related"] = json!(["a"]);
    f.submit(&f.state()["tasks"][0], &original);
    let path = f.temp.path().join("input.json");
    let mut input = read(&path);
    input["sources"][0]["text"] = json!("A disabled");
    input["revisions"]["doc"] = json!("b".repeat(64));
    write(&path, &input);
    f.call(&["update", "--input", path.to_str().unwrap()]);
    let task = f.state()["tasks"][0].clone();
    let mut reply = original.clone();
    reply["packet"] = f.wire(f.object(&task["packet"]))["packet"].clone();
    reply["items"].as_array_mut().unwrap().truncate(1);
    reply["items"][0]["value"]["text"] = json!("disabled");
    reply["items"][0]["statement"] = json!("A disabled");
    reply["items"][0]["key"] = json!("b");
    let result = f.command(&[
        "validate-reply",
        "--task",
        task["id"].as_str().unwrap(),
        "--json",
        &reply.to_string(),
    ]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("collides"));
    reply["items"][0]["key"] = json!("replacement");
    f.submit(&task, &reply);
    let state = f.state();
    assert_eq!(state["tasks"][0]["stage"], "link");
    let packet = f.object(&state["tasks"][0]["packet"]);
    assert_eq!(packet["pending"], json!(["doc/b", "doc/replacement"]));
    let merged = f.object(&state["replies"]["doc"]);
    assert!(
        merged["items"][0]["classification"]
            .get("related")
            .is_none()
    );
    assert!(
        merged["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["key"] != "a")
    );
}

#[test]
fn short_task_references_resolve_without_changing_persisted_ids() {
    let f = Fixture::new();
    let shared = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.root.join(".rust-workflow.lock"))
        .unwrap();
    shared.lock_shared().unwrap();
    let next = f.call(&["next"]);
    let state = f.state();
    let id = state["tasks"][0]["id"].as_str().unwrap();
    let short = next["next"]["task_ref"].as_str().unwrap();
    assert_eq!(short.len(), 8);
    assert!(id.starts_with(short));
    // next carries the short reference only; inspect adds the audit ID.
    assert!(next["next"].get("task_id").is_none());
    assert_eq!(f.call(&["inspect", "--task", short])["task_id"], id);
    assert_eq!(f.call(&["status"])["tasks"][0]["task_ref"], short);
    assert_eq!(
        f.call(&["read", "--task", short, "--pointer", "instructions"]),
        f.call(&["read", "--task", id, "--pointer", "/instructions"])
    );
    let reply = f.extraction(false).to_string();
    assert_eq!(
        f.call(&["validate-reply", "--task", short, "--json", &reply])["valid"],
        true
    );
    drop(shared);
    f.call(&["submit", "--task", short, "--json", &reply]);
    assert_eq!(f.state()["submissions"][0]["task"], id);
}

#[test]
fn ambiguous_task_prefix_is_rejected_before_mutation() {
    let f = Fixture::new();
    let mut state = f.state();
    let mut other = state["tasks"][0].clone();
    state["tasks"][0]["id"] = json!(format!("12345678a{}", "0".repeat(55)));
    other["id"] = json!(format!("12345678b{}", "0".repeat(55)));
    state["tasks"].as_array_mut().unwrap().push(other);
    write(&f.root.join("state.json"), &state);
    let before = fs::read(f.root.join("state.json")).unwrap();
    let result = f.command(&["retry", "--task", "12345678", "--reason", "test"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("ambiguous task prefix"));
    assert_eq!(before, fs::read(f.root.join("state.json")).unwrap());
    assert_eq!(f.call(&["next"])["next"]["task_ref"], "12345678a");
    assert!(
        !f.command(&["inspect", "--task", "1234567"])
            .status
            .success()
    );
}

#[test]
fn interactive_task_read_includes_all_sections_without_pointer_discovery() {
    let f = Fixture::new();
    let before = fs::read(f.root.join("state.json")).unwrap();
    let object_count = fs::read_dir(f.root.join("objects")).unwrap().count();
    let next = f.call(&["next"]);
    let task = next["next"]["task_ref"].as_str().unwrap();
    assert_eq!(next["next"]["read"], json!({"command":"read","task":task}));
    let bundle = f.call(&["read", "--task", task]);
    assert!(bundle["page"]["next_offset"].is_null());
    assert_eq!(bundle["page"]["complete"], true);
    assert!(bundle["page"]["next_command"].is_null());
    assert_eq!(bundle["page"]["unit"], "fragments");
    let fragments = bundle["entries"].as_array().unwrap();
    // Instructions can span multiple fragments as the generated contract grows.
    let instructions: String = fragments
        .iter()
        .filter(|e| e["pointer"] == "/instructions")
        .map(|e| e["value"].as_str().unwrap())
        .collect();
    let mut entries = vec![json!({"pointer":"/instructions","value":instructions})];
    entries.extend(
        fragments
            .iter()
            .filter(|e| e["pointer"] != "/instructions")
            .cloned(),
    );
    let sections = [
        "instructions",
        "packet",
        "context",
        "scope",
        "reply_schema",
        "module_vocabulary",
        "references",
        "previous_error",
        "previous_reply",
        "draft",
        "reply_template",
    ];
    assert_eq!(entries.len(), sections.len());
    for (entry, section) in entries.iter().zip(sections) {
        assert_eq!(entry["pointer"], format!("/{section}"));
        assert!(entry.get("value").is_some());
        assert!(entry.get("needs_read").is_none());
    }
    assert!(
        entries[0]["value"]
            .as_str()
            .unwrap()
            .starts_with(&arp4_cli::semantic::guidance_for(
                arp4_cli::semantic::Material::of(
                    &f.object(&f.state()["tasks"][0]["packet"]),
                    false
                )
            ))
    );
    assert_eq!(
        entries[1]["value"],
        f.wire(f.object(&f.state()["tasks"][0]["packet"]))
    );
    assert!(entries[4]["value"].is_object());
    assert_eq!(
        bundle,
        f.call(&["read", "--task", task, "--limit", "10000"])
    );
    assert_eq!(before, fs::read(f.root.join("state.json")).unwrap());
    assert_eq!(
        object_count,
        fs::read_dir(f.root.join("objects")).unwrap().count()
    );
}

#[test]
fn a_reader_that_names_the_contract_it_read_gets_markers_for_instructions_and_schema() {
    let f = Fixture::new();
    let next = f.call(&["next"]);
    let task = next["next"]["task_ref"].as_str().unwrap();
    let text = |page: &Value, pointer: &str| -> String {
        page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["pointer"] == pointer)
            .map(|e| e["value"].as_str().unwrap_or_default())
            .collect()
    };
    let full = f.call(&["read", "--task", task]);
    let instructions = text(&full, "/instructions");
    let contract = instructions
        .rsplit_once(
            "
Contract ",
        )
        .unwrap()
        .1
        .split(':')
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(contract.len(), 12);
    let known = f.call(&["read", "--task", task, "--known-contract", &contract]);
    assert!(text(&known, "/instructions").starts_with("Unchanged: "));
    assert!(text(&known, "/reply_schema").starts_with("Unchanged: "));
    assert!(text(&known, "/instructions").contains(&contract));
    let rest = |page: &Value| -> Vec<Value> {
        page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| {
                e["pointer"] != "/instructions"
                    && !e["pointer"].as_str().unwrap().starts_with("/reply_schema")
            })
            .cloned()
            .collect()
    };
    // Only the contract is left out; the material of the task is all there.
    assert_eq!(rest(&known), rest(&full));
    assert_ne!(known["page"]["revision"], full["page"]["revision"]);
    // A reference to anything else is not a reason to leave the contract out.
    assert_eq!(
        f.call(&["read", "--task", task, "--known-contract", "000000000000"]),
        full
    );
    // A reader names every contract it has read; the one of this task counts.
    assert_eq!(
        f.call(&[
            "read",
            "--task",
            task,
            "--known-contract",
            "000000000000",
            "--known-contract",
            &contract,
        ]),
        known
    );
    // Later pages of the shortened read stay shortened.
    let first = f.call(&[
        "read",
        "--task",
        task,
        "--known-contract",
        &contract,
        "--max-bytes",
        "4096",
        "--limit",
        "1",
    ]);
    for shell in ["bash", "powershell"] {
        assert!(
            first["page"]["next_command"][shell]
                .as_str()
                .unwrap()
                .ends_with(&format!(" --known-contract {contract}"))
        );
    }
}

#[test]
fn interactive_read_continuation_commands_preserve_delivery_and_finish_all_sections() {
    let f = Fixture::new();
    let next = f.call(&["next"]);
    let task = next["next"]["task_ref"].as_str().unwrap();
    let before = fs::read(f.root.join("state.json")).unwrap();
    let mut page = f.call(&[
        "read",
        "--task",
        task,
        "--max-bytes",
        "4096",
        "--limit",
        "1",
    ]);
    let revision = page["page"]["revision"].clone();
    let mut sections = std::collections::BTreeSet::new();
    let mut count = 0;
    loop {
        assert!(serde_json::to_vec(&page).unwrap().len() < 4096);
        assert_eq!(page["page"]["revision"], revision);
        let entries = page["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        let pointer = entries[0]["pointer"].as_str().unwrap();
        sections.insert(pointer.split('/').nth(1).unwrap().to_owned());
        count += 1;
        assert!(count < 200);
        if page["page"]["complete"] == true {
            assert!(page["page"]["next_command"].is_null());
            assert!(page["page"]["next_offset"].is_null());
            assert_eq!(page["page"]["total"], count);
            break;
        }
        assert_eq!(page["page"]["next_offset"], count);
        let command = page["page"]["next_command"]["powershell"].as_str().unwrap();
        assert_eq!(page["page"]["next_command"]["bash"], command);
        // The full-task command has only literal ASCII tokens. Execute the
        // returned subcommand with the fixture's unchanged executable/root/run-id.
        page = f.call(&command.split_whitespace().collect::<Vec<_>>());
    }
    assert_eq!(sections.len(), 11);
    assert_eq!(before, fs::read(f.root.join("state.json")).unwrap());
}

#[test]
fn targeted_continuation_runs_in_native_shell_with_literal_pointer() {
    let f = Fixture::new();
    let mut state = f.state();
    let task = state["tasks"][0]["id"].as_str().unwrap().to_owned();
    let key = "日本語 'quoted' $value; `echo`";
    let mut packet = f.object(&state["tasks"][0]["packet"]);
    packet[key] = json!("条件と例外".repeat(3000));
    let bytes = serde_json::to_vec(&packet).unwrap();
    let digest = hash(&bytes);
    fs::write(f.root.join(format!("objects/{digest}.json")), bytes).unwrap();
    state["tasks"][0]["packet"] = json!(digest);
    write(&f.root.join("state.json"), &state);
    let pointer = format!("packet/{key}");
    let first = f.call(&[
        "read",
        "--task",
        &task,
        "--pointer",
        &pointer,
        "--max-bytes",
        "4096",
    ]);
    let expected = f.call(&[
        "read",
        "--task",
        &task,
        "--pointer",
        &pointer,
        "--max-bytes",
        "4096",
        "--offset",
        &first["page"]["next_offset"].to_string(),
        "--revision",
        first["page"]["revision"].as_str().unwrap(),
    ]);
    #[cfg(windows)]
    let output = {
        let script = f.temp.path().join("continue.ps1");
        // Windows PowerShell reads UTF-8 scripts reliably with a BOM.
        fs::write(&script, format!("\u{feff}& $args[0] spec workflow --root $args[1] --run-id current {}\nexit $LASTEXITCODE\n", first["page"]["next_command"]["powershell"].as_str().unwrap())).unwrap();
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(script)
            .arg(env!("CARGO_BIN_EXE_arp4"))
            .arg(f.temp.path())
            .output()
            .unwrap()
    };
    #[cfg(not(windows))]
    let output = Command::new("bash")
        .arg("-c")
        .arg(format!(
            "exec \"$1\" spec workflow --root \"$2\" --run-id current {}",
            first["page"]["next_command"]["bash"].as_str().unwrap()
        ))
        .arg("continuation")
        .arg(env!("CARGO_BIN_EXE_arp4"))
        .arg(f.temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        expected
    );
}

#[test]
fn interactive_task_pages_preserve_nested_data_and_long_escaped_unicode() {
    use std::collections::BTreeMap;
    fn leaves(pointer: &str, value: &Value, out: &mut BTreeMap<String, Value>) {
        match value {
            Value::Object(values) if !values.is_empty() => {
                for (key, value) in values {
                    leaves(
                        &format!("{pointer}/{}", key.replace('~', "~0").replace('/', "~1")),
                        value,
                        out,
                    );
                }
            }
            Value::Array(values) if !values.is_empty() => {
                for (index, value) in values.iter().enumerate() {
                    leaves(&format!("{pointer}/{index}"), value, out);
                }
            }
            _ => {
                assert!(out.insert(pointer.to_owned(), value.clone()).is_none());
            }
        }
    }
    let f = Fixture::new();
    let mut state = f.state();
    let task = state["tasks"][0]["id"].as_str().unwrap().to_owned();
    let mut packet = f.object(&state["tasks"][0]["packet"]);
    packet["sources"]["rows"][0][4] =
        json!("日本語😀\"\\\n\r\t\u{0000}\u{0008}\u{000c}".repeat(6000));
    packet["a/b~c"] = json!({"empty_array":[],"empty_object":{},"null":null,
        "rows":(0..350).map(|i| json!({"index":i,"text":"source".repeat(20)})).collect::<Vec<_>>()});
    let bytes = serde_json::to_vec(&packet).unwrap();
    let digest = hash(&bytes);
    fs::write(f.root.join(format!("objects/{digest}.json")), bytes).unwrap();
    state["tasks"][0]["packet"] = json!(digest);
    write(&f.root.join("state.json"), &state);
    let before = fs::read(f.root.join("state.json")).unwrap();
    let mut expected = BTreeMap::new();
    leaves("/packet", &f.wire(packet.clone()), &mut expected);
    // Both full-task and targeted reads use the same automatic traversal.
    for (pointer, max_bytes) in [("", 48000), ("packet", 48000), ("packet", 8192)] {
        let mut actual = BTreeMap::new();
        let mut strings: BTreeMap<String, String> = BTreeMap::new();
        let mut offset = 0;
        let mut pages = 0;
        let mut total = None;
        loop {
            let output = f.command(&[
                "read",
                "--task",
                &task,
                "--pointer",
                pointer,
                "--offset",
                &offset.to_string(),
                "--max-bytes",
                &max_bytes.to_string(),
            ]);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(output.stdout.len() <= max_bytes, "{}", output.stdout.len());
            let page: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(page["page"]["unit"], "fragments");
            let count = page["page"]["total"].as_u64().unwrap();
            assert_eq!(*total.get_or_insert(count), count);
            let entries = page["entries"].as_array().unwrap();
            for entry in entries {
                assert!(entry.get("needs_read").is_none());
                let path = entry["pointer"].as_str().unwrap();
                if !path.starts_with("/packet/") && path != "/packet" {
                    continue;
                }
                if let Some(start) = entry["string_offset"].as_u64() {
                    let text = strings.entry(path.to_owned()).or_default();
                    assert_eq!(start as usize, text.len());
                    text.push_str(entry["value"].as_str().unwrap());
                    assert_eq!(
                        entry["string_total_bytes"].as_u64().unwrap() as usize,
                        expected[path].as_str().unwrap().len()
                    );
                } else if let Some(start) = entry["array_offset"].as_u64() {
                    for (index, row) in entry["value"].as_array().unwrap().iter().enumerate() {
                        leaves(
                            &format!("{path}/{}", start as usize + index),
                            row,
                            &mut actual,
                        );
                    }
                } else {
                    leaves(path, &entry["value"], &mut actual);
                }
            }
            pages += 1;
            let end = offset + entries.len() as u64;
            match page["page"]["next_offset"].as_u64() {
                Some(next) => {
                    assert_eq!(next, end);
                    assert!(next > offset);
                    offset = next;
                }
                None => {
                    assert_eq!(end, count);
                    break;
                }
            }
        }
        assert!(pages > 1 && pages < 200, "{pages}");
        for (path, text) in strings {
            assert!(actual.insert(path, json!(text)).is_none());
        }
        assert_eq!(actual, expected);
    }
    assert_eq!(before, fs::read(f.root.join("state.json")).unwrap());
}

#[test]
fn interactive_read_revision_detects_changed_context_and_delivery_budget() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0]["id"].as_str().unwrap().to_owned();
    let first = f.call(&["read", "--task", &task, "--max-bytes", "4096"]);
    let revision = first["page"]["revision"].as_str().unwrap();
    let offset = first["page"]["next_offset"].as_u64().unwrap().to_string();
    f.call(&[
        "read",
        "--task",
        &task,
        "--max-bytes",
        "4096",
        "--offset",
        &offset,
        "--revision",
        revision,
    ]);
    let changed_budget = f.command(&[
        "read",
        "--task",
        &task,
        "--max-bytes",
        "8192",
        "--offset",
        &offset,
        "--revision",
        revision,
    ]);
    assert!(!changed_budget.status.success());
    let mut state = f.state();
    state["modules"]["new-module"] = json!("New vocabulary");
    write(&f.root.join("state.json"), &state);
    let changed = f.command(&[
        "read",
        "--task",
        &task,
        "--max-bytes",
        "4096",
        "--offset",
        &offset,
        "--revision",
        revision,
    ]);
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stdout).contains("restart at offset 0"));
    let restarted = f.call(&["read", "--task", &task, "--max-bytes", "4096"]);
    assert_ne!(first["page"]["revision"], restarted["page"]["revision"]);
    let inspect = f.call(&["inspect", "--task", &task]);
    assert!(inspect["section_bytes"]["/instructions"].as_u64().unwrap() > 0);
}

#[test]
fn interactive_long_unicode_sources_are_read_without_truncation() {
    let f = Fixture::new();
    let mut input = read(&f.temp.path().join("input.json"));
    let original = "日本語😀".repeat(900);
    input["sources"][0]["text"] = json!(original);
    let path = f.temp.path().join("long-input.json");
    write(&path, &input);
    let f = Fixture {
        root: f.temp.path().join(".arp/work/workflow/long"),
        temp: f.temp,
        previewed: RefCell::default(),
    };
    f.call(&["init", "--input", path.to_str().unwrap()]);
    let next = f.call(&["next"]);
    let task = next["next"]["task_ref"].as_str().unwrap();
    assert!(!f.command(&["next", "--full"]).status.success());
    assert!(
        !f.command(&["inspect", "--task", task, "--full"])
            .status
            .success()
    );
    let rows = f.call(&["read", "--task", task, "--pointer", "/packet/sources/rows"]);
    assert_eq!(rows["entries"][0]["value"][4], original);
    assert_eq!(rows["entries"][0]["pointer"], "/packet/sources/rows/0");
    let mut text = String::new();
    let mut offset = 0;
    loop {
        let page = f.call(&[
            "read",
            "--task",
            task,
            "--pointer",
            "/packet/sources/rows/0/4",
            "--offset",
            &offset.to_string(),
        ]);
        text.push_str(page["value"].as_str().unwrap());
        match page["page"]["next_offset"].as_u64() {
            Some(n) => offset = n,
            None => break,
        }
    }
    assert_eq!(text, original);
}

#[test]
fn interactive_views_and_inline_replies_need_no_external_processing() {
    let f = Fixture::new();
    let before = fs::read(f.root.join("state.json")).unwrap();
    let next = f.call(&["next"]);
    let task = next["next"]["task_ref"].as_str().unwrap();
    assert!(next["next"].get("task").is_none());
    assert!(next["next"].get("packet").is_none());
    // next is the compact summary; inspect repeats it with the usage guidance once.
    for key in [
        "cli_usage",
        "configuration",
        "workflow",
        "sections",
        "working_root",
    ] {
        assert!(next["next"].get(key).is_none(), "{key}");
    }
    let inspect = f.call(&["inspect", "--task", task]);
    for (key, value) in next["next"].as_object().unwrap() {
        assert_eq!(&inspect[key], value, "{key}");
    }
    assert!(inspect["sections"].is_array());
    assert!(inspect["cli_usage"].is_string());
    assert_eq!(inspect["task_id"], f.state()["tasks"][0]["id"]);
    assert_eq!(inspect["working_root"], ".arp/work/workflow/current");
    let rows = f.call(&[
        "read",
        "--task",
        task,
        "--pointer",
        "/packet/sources/rows",
        "--limit",
        "1",
    ]);
    // Keep the packet's compact columns/rows representation intact.
    assert_eq!(rows["entries"][0]["value"][4], "A enabled");
    assert_eq!(rows["entries"][0]["pointer"], "/packet/sources/rows/0");
    assert_eq!(rows["task_ref"], task);
    assert_eq!(rows["page"]["next_offset"], 1);
    let rows = f.call(&[
        "read",
        "--task",
        task,
        "--pointer",
        "/packet/sources/rows",
        "--offset",
        "1",
    ]);
    assert_eq!(rows["entries"][0]["value"][4], "B enabled");
    assert!(rows["page"]["next_offset"].is_null());
    let mut instructions = String::new();
    let mut offset = 0;
    let mut pages = 0;
    loop {
        let page = f.call(&[
            "read",
            "--task",
            task,
            "--pointer",
            "/instructions",
            "--offset",
            &offset.to_string(),
        ]);
        if let Some(value) = page["value"].as_str() {
            instructions.push_str(value);
        } else {
            for fragment in page["entries"].as_array().unwrap() {
                instructions.push_str(fragment["value"].as_str().unwrap());
            }
        }
        pages += 1;
        match page["page"]["next_offset"].as_u64() {
            Some(n) => offset = n,
            None => break,
        }
    }
    assert!(instructions.starts_with(&semantic_prompt(
        &f.object(&f.state()["tasks"][0]["packet"])
    )));
    // The reply schema is its own section; its tables are not repeated here.
    assert!(!instructions.contains("Generated contract"));
    // One read per model round trip: the whole protocol fits a single page.
    assert_eq!(pages, 1);
    let template = f.call(&["read", "--task", task, "--pointer", "/reply_template"]);
    assert_eq!(template["value"]["packet"], f.extraction(false)["packet"]);
    assert!(
        !f.command(&["read", "--task", task, "--pointer", "/missing"])
            .status
            .success()
    );
    assert!(
        !f.command(&[
            "read",
            "--task",
            task,
            "--pointer",
            "/packet/sources/rows",
            "--offset",
            "999"
        ])
        .status
        .success()
    );
    let mut response = f.extraction(false);
    for item in response["items"].as_array_mut().unwrap() {
        item.as_object_mut().unwrap().remove("statement");
        item["classification"]
            .as_object_mut()
            .unwrap()
            .remove("reason");
    }
    let reply = response.to_string();
    let mut numeric = response.clone();
    numeric["items"][0]["value"] = json!({"kind":"quantity","amount":1,"unit":"件","comparison":"eq","interpretation":{"kind":"canonical"},"basis":"s1"});
    let preview = f.call(&[
        "validate-reply",
        "--task",
        task,
        "--json",
        &numeric.to_string(),
    ]);
    assert_eq!(preview["valid"], true);
    assert_eq!(preview["quality_check"]["quantity"]["passed"], false);
    assert_eq!(
        preview["quality_check"]["quantity"]["diagnostics"][0]["repair"]["action"],
        "validator_support"
    );
    assert_eq!(
        f.call(&["validate-reply", "--task", task, "--json", &reply])["valid"],
        true
    );
    assert_eq!(before, fs::read(f.root.join("state.json")).unwrap());
    f.call(&[
        "submit",
        "--task",
        task,
        "--json",
        &reply,
        "--origin",
        "interactive-agent",
        "--actor",
        "extractor",
    ]);
    assert_eq!(f.call(&["history"])["interactive_agent_submissions"], 1);
    let next = f.call(&["next"]);
    let review_assignment = f.call(&[
        "handoff",
        "--task",
        next["next"]["task_ref"].as_str().unwrap(),
    ]);
    assert_eq!(review_assignment["agent"], "arp4-reviewer");
    assert!(
        next["next"]["independent_review_required"]
            .as_bool()
            .unwrap()
    );
    fn semantic_prompt(packet: &Value) -> String {
        arp4_cli::semantic::guidance_for(arp4_cli::semantic::Material::of(packet, false))
    }
}

#[test]
fn interactive_next_validate_and_stdin_submission_share_the_engine() {
    use std::io::Write;
    use std::process::Stdio;
    fn snapshot(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.extend(snapshot(&path));
            } else if path.file_name().unwrap() != ".rust-workflow.lock" {
                files.push((path.clone(), fs::read(path).unwrap()));
            }
        }
        files.sort();
        files
    }
    let f = Fixture::new();
    let before = snapshot(&f.root);
    let next = f.call(&["next"]);
    let task = next["next"]["task_ref"].as_str().unwrap();
    assert!(
        f.state()["tasks"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with(task)
    );
    assert!(next["next"]["read"].is_object());
    assert_eq!(before, snapshot(&f.root));
    let reply = f.extraction(false);
    let path = f.temp.path().join("candidate.json");
    write(&path, &reply);
    assert_eq!(
        f.call(&[
            "validate-reply",
            "--task",
            task,
            "--reply",
            path.to_str().unwrap()
        ])["valid"],
        true
    );
    assert_eq!(before, snapshot(&f.root));
    let mut bad = reply.clone();
    bad["packet"] = json!("stale");
    write(&path, &bad);
    assert!(
        !f.command(&[
            "validate-reply",
            "--task",
            task,
            "--reply",
            path.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(before, snapshot(&f.root));
    let mut child = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args([
            "spec",
            "workflow",
            "--root",
            f.temp.path().to_str().unwrap(),
            "submit",
            "--task",
            task,
            "--reply",
            "-",
            "--origin",
            "interactive-agent",
            "--actor",
            "test-agent",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&encoded(&reply))
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(f.call(&["history"])["interactive_agent_submissions"], 1);
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let reply = f.review(&task, json!([]));
        write(&path, &reply);
        let before = snapshot(&f.root);
        f.call(&[
            "validate-reply",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap(),
        ]);
        assert_eq!(before, snapshot(&f.root));
        f.submit(&task, &reply);
    }
    assert_eq!(f.call(&["next"])["next"], Value::Null);
    assert_eq!(f.state()["status"], "complete");
}

#[test]
fn omitted_relationships_are_completed_after_extraction_and_before_review() {
    let f = Fixture::new();
    let mut extraction = f.extraction(false);
    extraction["items"][0]["classification"]["category"] = json!("requirement");
    for item in extraction["items"].as_array_mut().unwrap() {
        item.as_object_mut().unwrap().remove("verification");
        for field in ["reason", "requirements", "related"] {
            item["classification"]
                .as_object_mut()
                .unwrap()
                .remove(field);
        }
    }
    f.submit(&f.state()["tasks"][0], &extraction);
    let before = f.state();
    let task = &before["tasks"][0];
    assert_eq!(task["stage"], "link");
    let packet = f.object(&task["packet"]);
    let visible = f.call(&[
        "read",
        "--task",
        task["id"].as_str().unwrap(),
        "--pointer",
        "context",
    ]);
    assert!(visible["value"].is_null());
    assert!(task["context"].is_null());
    assert_eq!(packet["pending"], json!(["doc/a", "doc/b"]));
    let valid = json!({"packet":packet["packet"],"links":[
        {"item":"doc/a","requirements":[],"related":[]},
        {"item":"doc/b","requirements":["doc/a"],"related":[]}],"open_issues":[]});
    for error in [
        "stale",
        "missing",
        "unknown",
        "self",
        "category",
        "duplicate",
        "edit",
        "empty",
    ] {
        let mut invalid = valid.clone();
        match error {
            "stale" => invalid["packet"] = json!("old"),
            "missing" => {
                invalid["links"].as_array_mut().unwrap().pop();
            }
            "unknown" => invalid["links"][1]["requirements"] = json!(["other/missing"]),
            "self" => invalid["links"][1]["requirements"] = json!(["doc/b"]),
            "category" => invalid["links"][0]["requirements"] = json!(["doc/b"]),
            "duplicate" => invalid["links"][1]["related"] = json!(["doc/a"]),
            "edit" => invalid["links"][1]["statement"] = json!("unauthorized edit"),
            "empty" => invalid["links"] = json!([]),
            _ => unreachable!(),
        }
        let path = f.temp.path().join("bad-links.json");
        write(&path, &f.wire(invalid.clone()));
        assert!(
            !f.command(&[
                "submit",
                "--task",
                task["id"].as_str().unwrap(),
                "--reply",
                path.to_str().unwrap()
            ])
            .status
            .success(),
            "{error}"
        );
        assert_eq!(f.state()["replies"], before["replies"]);
    }
    f.submit(task, &valid);
    let state = f.state();
    assert!(
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["stage"] == "review" || t["stage"] == "global-review")
    );
    let adopted = f.object(&state["replies"]["doc"]);
    assert_eq!(
        adopted["items"][1]["classification"]["requirements"],
        json!(["doc/a"])
    );
    assert!(adopted["items"][0].get("verification").is_none());
    assert!(
        adopted["items"][0]["classification"]
            .get("reason")
            .is_none()
    );
    for task in state["tasks"].as_array().unwrap() {
        f.submit(task, &f.review(task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
}

#[test]
fn retained_tables_publish_without_synthetic_verification() {
    let f = Fixture::new();
    let mut extraction = f.extraction(false);
    for item in extraction["items"].as_array_mut().unwrap() {
        item["value"] =
            json!({"kind":"table","title":[],"description":[],"cells":item["evidence"],"notes":[]});
        item["classification"] = json!({"category":"reference","module":"app"});
        item.as_object_mut().unwrap().remove("verification");
    }
    f.submit(&f.state()["tasks"][0], &extraction);
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "link");
    let packet = f.object(&task["packet"]);
    f.submit(
        &task,
        &json!({"packet":packet["packet"],"links":[
        {"item":"doc/a","requirements":[],"related":[]},
        {"item":"doc/b","requirements":[],"related":[]}],"open_issues":[]}),
    );
    let state = f.state();
    for task in state["tasks"].as_array().unwrap() {
        assert!(task["stage"] == "review" || task["stage"] == "global-review");
        f.submit(task, &f.review(task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
    let model = f.object(&f.state()["bundle"]["model.json"]);
    assert_eq!(model["items"][0]["value"]["kind"], "table");
    assert!(model["items"][0].get("verification").is_none());
    let markdown = fs::read_to_string(f.root.join("latest/design.md")).unwrap();
    assert!(markdown.contains("| 行 | 列1 |"));
    assert!(markdown.contains("A enabled"));
}

#[test]
fn deferred_links_wait_for_all_documents_and_accept_cross_document_targets() {
    let mut f = Fixture::new();
    let input_path = f.temp.path().join("input.json");
    let mut input = read(&input_path);
    input["sources"][1]["document"] = json!("other");
    input["sources"][1]["id"] = json!(hash(&encoded(&json!([
        "other",
        input["sources"][1]["location"]
    ]))));
    input["revisions"]["other"] = json!("b".repeat(64));
    input["structure_requirements"]["other"] = json!([]);
    write(&input_path, &input);
    f.root = f.temp.path().join(".arp/work/workflow/cross-doc");
    f.call(&["init", "--input", input_path.to_str().unwrap()]);
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 2);
    for (index, task) in tasks.iter().enumerate() {
        let mut reply = f.extraction(false);
        let packet = f.object(&task["packet"]);
        reply["packet"] = packet["packet"].clone();
        reply["document"] = packet["document"].clone();
        let mut item = reply["items"][index].clone();
        item["evidence"] = json!(["s1"]);
        item["classification"] =
            json!({"category":if index == 0 {"requirement"} else {"specification"},"module":"app"});
        reply["items"] = json!([item]);
        f.submit(task, &reply);
        if index == 0 {
            assert!(
                f.state()["tasks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|t| t["stage"] == "extract")
            );
        }
    }
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "link");
    let packet = f.object(&task["packet"]);
    assert_eq!(packet["pending"], json!(["doc/a", "other/b"]));
    f.submit(
        &task,
        &json!({"packet":packet["packet"],"links":[
        {"item":"doc/a","requirements":[],"related":[]},
        {"item":"other/b","requirements":["doc/a"],"related":[]}],"open_issues":[]}),
    );
    assert_eq!(
        f.object(&f.state()["replies"]["other"])["items"][0]["classification"]["requirements"],
        json!(["doc/a"])
    );
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
}

#[test]
fn invalid_replies_are_diagnosed_together_without_adopting_them() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let mut bad = f.extraction(false);
    bad["items"][0]["classification"]
        .as_object_mut()
        .unwrap()
        .remove("category");
    bad["items"][1]["value"] = json!({"kind":"quantity","amount":5,"comparison":"eq"});
    let path = f.temp.path().join("bad.json");
    write(&path, &bad);
    let out = f.command(&[
        "submit",
        "--task",
        task["id"].as_str().unwrap(),
        "--reply",
        path.to_str().unwrap(),
        "--actor",
        "test-agent",
        "--reason",
        "Regression case",
    ]);
    assert!(!out.status.success());
    let state = f.state();
    assert_eq!(state["replies"], json!({}));
    assert_eq!(state["tasks"][0]["state"], "pending");
    assert!(
        state["tasks"][0]["error"]
            .as_str()
            .unwrap()
            .contains("/items/0/classification")
    );
    assert!(
        state["tasks"][0]["error"]
            .as_str()
            .unwrap()
            .contains("/items/1/value")
    );
    assert_eq!(state["submissions"][0]["accepted"], false);
    assert_eq!(state["submissions"][0]["actor"], "test-agent");
    let inspection = f.call(&[
        "read",
        "--task",
        task["id"].as_str().unwrap(),
        "--pointer",
        "/previous_reply",
    ]);
    assert_eq!(inspection["value"], bad);
    assert!(
        f.call(&[
            "read",
            "--task",
            task["id"].as_str().unwrap(),
            "--pointer",
            "/reply_schema"
        ])["value"]
            .is_object()
    );
    f.submit(&task, &f.extraction(false));
    assert!(f.state()["replies"]["doc"].is_string());
}

#[test]
fn malformed_repair_and_update_leave_accepted_base_intact() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(true));
    let before = f.state();
    let task = &before["tasks"][0];
    let scope = f.wire(f.object(&task["scope"]));
    let path = f.temp.path().join("bad.json");
    write(
        &path,
        &json!({"base":scope["base"],"changes":[{"key":"a","set":{"value":{"kind":"quantity","amount":5,"comparison":"eq"}}}]}),
    );
    assert!(
        !f.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(f.state()["replies"], before["replies"]);
    assert_eq!(f.state()["tasks"][0]["state"], "pending");
    let mut bad = f.extraction(false);
    bad["items"][0]["evidence"] = json!([{"source":"s1","quote":"invented"}]);
    bad["items"][1]["evidence"] = json!([{"source":"s2","quote":"also invented"}]);
    write(&path, &bad);
    let bytes = fs::read(f.root.join("state.json")).unwrap();
    let out = f.command(&["update", "--reply", path.to_str().unwrap()]);
    assert!(!out.status.success());
    assert_eq!(fs::read(f.root.join("state.json")).unwrap(), bytes);
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(output.contains("doc/a") && output.contains("doc/b"));
    f.submit(task,&json!({"base":scope["base"],"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"},"/value/text":"enabled"}}]}));
}

#[test]
fn partitioned_extraction_keeps_completed_work_and_merges_namespaced_keys() {
    let mut f = Fixture::new();
    f.root = f.temp.path().join(".arp/work/workflow/partitioned");
    f.call(&[
        "init",
        "--input",
        f.temp.path().join("input.json").to_str().unwrap(),
        "--extract-max-sources",
        "1",
    ]);
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 2);
    for (index, task) in tasks.iter().enumerate() {
        let packet = f.object(&task["packet"]);
        let mut reply = f.extraction(false);
        reply["packet"] = packet["packet"].clone();
        reply["items"] = json!([reply["items"][index]]);
        f.submit(task, &reply);
        if index == 0 {
            assert_eq!(f.state()["tasks"][0]["state"], "complete");
            f.call(&["advance"]);
            assert_eq!(f.state()["tasks"][0]["state"], "complete");
        }
    }
    let merged = f.object(&f.state()["replies"]["doc"]);
    assert_eq!(merged["items"][0]["key"], "p0_a");
    assert_eq!(merged["items"][1]["key"], "p1_b");
    assert_eq!(f.state()["extraction_cache"].as_object().unwrap().len(), 2);
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
    let provenance = read(&f.root.join("latest/provenance.json"));
    assert_eq!(provenance["submissions"].as_array().unwrap().len(), 4);
}

#[test]
fn partition_merge_preserves_missing_links_and_rejects_module_drift_early() {
    let mut f = Fixture::new();
    f.root = f.temp.path().join(".arp/work/workflow/partition-contract");
    f.call(&[
        "init",
        "--input",
        f.temp.path().join("input.json").to_str().unwrap(),
        "--extract-max-sources",
        "1",
    ]);
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    for (index, task) in tasks.iter().enumerate() {
        let mut reply = f.extraction(false);
        reply["packet"] = f.wire(f.object(&task["packet"]))["packet"].clone();
        reply["items"] = json!([reply["items"][index]]);
        for field in ["requirements", "related"] {
            let mut linked = reply.clone();
            linked["items"][0]["classification"][field] = json!(["a"]);
            let before = fs::read(f.root.join("state.json")).unwrap();
            let validation = f.command(&[
                "validate-reply",
                "--task",
                task["id"].as_str().unwrap(),
                "--json",
                &linked.to_string(),
            ]);
            assert!(!validation.status.success());
            assert_eq!(fs::read(f.root.join("state.json")).unwrap(), before);
            reply["items"][0]["classification"]
                .as_object_mut()
                .unwrap()
                .remove(field);
        }
        if index == 1 {
            let mut invalid = reply.clone();
            invalid["modules"]["app"] = json!("Another name");
            let path = f.temp.path().join("drift.json");
            write(&path, &f.wire(invalid.clone()));
            assert!(
                !f.command(&[
                    "submit",
                    "--task",
                    task["id"].as_str().unwrap(),
                    "--reply",
                    path.to_str().unwrap()
                ])
                .status
                .success()
            );
            assert!(
                f.state()["tasks"][1]["error"]
                    .as_str()
                    .unwrap()
                    .contains("module_vocabulary_mismatch")
            );
            assert_eq!(f.state()["tasks"][0]["state"], "complete");
        }
        f.submit(task, &reply);
    }
    let state = f.state();
    assert_eq!(state["tasks"][0]["stage"], "link");
    let merged = f.object(&state["replies"]["doc"]);
    for item in merged["items"].as_array().unwrap() {
        assert!(item["classification"].get("requirements").is_none());
        assert!(item["classification"].get("related").is_none());
    }
}

#[test]
fn completed_reply_recovery_advances_without_provider_or_duplicate_submission() {
    let f = Fixture::new();
    let mut state = f.state();
    let response = f.internal(f.extraction(false));
    let bytes = serde_json::to_vec(&response).unwrap();
    let digest = hash(&bytes);
    fs::write(f.root.join(format!("objects/{digest}.json")), bytes).unwrap();
    let id = state["tasks"][0]["id"].as_str().unwrap().to_owned();
    state["tasks"][0]["reply"] = json!(digest);
    state["tasks"][0]["state"] = json!("complete");
    write(&f.root.join("state.json"), &state);
    let status = f.call(&["status"]);
    assert!(
        status["next_actions"][0]["action"]
            .as_str()
            .unwrap()
            .starts_with("advance")
    );
    f.call(&["recover", "--task", &id]);
    assert_eq!(f.state()["tasks"][0]["stage"], "review");
    assert!(f.state()["runs"].as_array().unwrap().is_empty());
    assert!(f.state()["submissions"].as_array().unwrap().is_empty());
}

#[test]
fn successful_recovery_clears_errors_and_resumes_partial_staging_cleanup() {
    let f = Fixture::new();
    let mut state = f.state();
    let id = state["tasks"][0]["id"].as_str().unwrap().to_owned();
    state["tasks"][0]["state"] = json!("running");
    for field in ["error", "failure_class", "diagnostics"] {
        state["tasks"][0][field] = json!("old failure");
    }
    write(&f.root.join("state.json"), &state);
    let dir = f.root.join("work").join(&id);
    fs::create_dir_all(&dir).unwrap();
    let reply = serde_json::to_vec(&f.extraction(false)).unwrap();
    fs::write(dir.join("call.reply.json"), &reply).unwrap();
    write(
        &dir.join("call.run.json"),
        &json!({"state":"complete","reply_sha256":hash(&reply),"provider":"fixture","model":"offline","token_totals":{},"reported_cost_usd":0}),
    );
    f.call(&["recover", "--task", &id]);
    let recovered = f.state();
    assert_eq!(recovered["runs"].as_array().unwrap().len(), 1);
    assert_eq!(recovered["runs"][0]["accepted"], true);
    assert!(recovered["runs"][0]["validation_elapsed_seconds"].is_number());
    assert!(!dir.exists());
    // Simulate a crash after the completion marker and part of staging cleanup.
    state["tasks"][0]["state"] = json!("complete");
    let accepted = f.internal(f.extraction(false));
    let bytes = serde_json::to_vec(&accepted).unwrap();
    let digest = hash(&bytes);
    fs::write(f.root.join(format!("objects/{digest}.json")), bytes).unwrap();
    state["tasks"][0]["reply"] = json!(digest);
    for field in ["error", "failure_class", "diagnostics"] {
        state["tasks"][0].as_object_mut().unwrap().remove(field);
    }
    state["runs"] = recovered["runs"].clone();
    state["submissions"] = recovered["submissions"].clone();
    write(&f.root.join("state.json"), &state);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("call.reply.json"), b"corrupted").unwrap();
    assert!(!f.command(&["recover", "--task", &id]).status.success());
    assert!(dir.join("call.reply.json").exists());
    fs::write(dir.join("call.reply.json"), reply).unwrap();
    f.call(&["recover", "--task", &id[..8]]);
    assert!(!dir.exists());
    assert_eq!(f.state()["runs"], recovered["runs"]);
    assert_eq!(f.state()["submissions"], recovered["submissions"]);
}

#[test]
#[ignore = "set ARP4_REPLAY_ROOT; imports saved replies into a temporary workflow, no provider"]
fn replay_saved_restructure_in_isolated_workflow() {
    let original = PathBuf::from(std::env::var_os("ARP4_REPLAY_ROOT").expect("ARP4_REPLAY_ROOT"));
    let state_bytes = fs::read(original.join("state.json")).unwrap();
    let saved: Value = serde_json::from_slice(&state_bytes).unwrap();
    let object_path =
        |digest: &Value| original.join(format!("objects/{}.json", digest.as_str().unwrap()));
    let mut f = Fixture::new();
    f.root = f.temp.path().join(".arp/work/workflow/replay");
    let mut args = vec![
        "init".to_owned(),
        "--input".into(),
        object_path(&saved["input"]).to_str().unwrap().to_owned(),
        "--reply".into(),
    ];
    args.extend(
        saved["replies"]
            .as_object()
            .unwrap()
            .values()
            .map(|d| object_path(d).to_str().unwrap().to_owned()),
    );
    let start = std::time::Instant::now();
    let output = f.command(&args.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "restructure");
    let reply = read(&object_path(&saved["tasks"][0]["reply"]));
    let path = f.temp.path().join("restructure.json");
    write(&path, &reply);
    let _output = f.command(&[
        "submit",
        "--task",
        task["id"].as_str().unwrap(),
        "--reply",
        path.to_str().unwrap(),
    ]);
    let state = f.state();
    assert!(
        state["submissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["stage"] == "restructure" && s["accepted"] == true)
    );
    assert_ne!(state["replies"], saved["replies"]);
    assert!(state["runs"].as_array().unwrap().is_empty());
    assert_ne!(
        state["status"], "complete",
        "unresolved findings must not be bypassed"
    );
    eprintln!(
        "isolated import + restructure: {:?}; status={}",
        start.elapsed(),
        state["status"]
    );
    assert_eq!(fs::read(original.join("state.json")).unwrap(), state_bytes);
}

#[test]
fn extraction_can_request_missing_context_without_reextracting_other_partitions() {
    let mut f = Fixture::new();
    f.root = f.temp.path().join(".arp/work/workflow/context");
    f.call(&[
        "init",
        "--input",
        f.temp.path().join("input.json").to_str().unwrap(),
        "--extract-max-sources",
        "1",
    ]);
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    let packet = f.object(&tasks[0]["packet"]);
    f.submit(&tasks[0],&json!({"packet":packet["packet"],"document":"doc","request_tables":[1],"reason":"Need the other sheet to interpret the condition"}));
    let mut reply = f.extraction(false);
    reply["packet"] = f.object(&tasks[1]["packet"])["packet"].clone();
    reply["items"] = json!([reply["items"][1]]);
    f.submit(&tasks[1], &reply);
    let expanded = f.state();
    assert_eq!(expanded["tasks"][1]["state"], "complete");
    assert_eq!(expanded["tasks"][1]["id"], tasks[1]["id"]);
    let packet = f.object(&expanded["tasks"][0]["packet"]);
    assert_eq!(packet["scope"]["context"], json!(["s2"]));
    let mut reply = f.extraction(false);
    reply["packet"] = packet["packet"].clone();
    reply["items"] = json!([reply["items"][0]]);
    f.submit(&expanded["tasks"][0], &reply);
    assert!(f.state()["replies"]["doc"].is_string());
}

#[test]
fn missing_claims_are_restructured_atomically_with_explicit_identity_mapping() {
    let f = Fixture::new();
    let mut reply = f.extraction(false);
    reply["items"].as_array_mut().unwrap().pop();
    f.submit(&f.state()["tasks"][0], &reply);
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "restructure");
    let replacement = f.extraction(false);
    let mut patch = json!({"bases":task["bases"],"replacements":[replacement],"mapping":[]});
    let path = f.temp.path().join("restructure.json");
    write(&path, &patch);
    assert!(
        !f.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(
        f.object(&f.state()["replies"]["doc"])["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    patch["mapping"] =
        json!([{"from":[],"to":["doc/b"],"reason":"Source s2 states B enabled and was missing"}]);
    let added = patch["replacements"][0]["items"][1].clone();
    patch.as_object_mut().unwrap().remove("replacements");
    patch["edits"] = json!([{"document":"doc","add":[added],"remove":[],"changes":[]}]);
    f.submit(&task, &patch);
    assert_eq!(
        f.object(&f.state()["replies"]["doc"])["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        f.state()["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["stage"] == "review" || t["stage"] == "global-review")
    );
}

#[cfg(windows)]
#[test]
fn bounded_retry_passes_rejected_reply_and_diagnostics_to_the_adapter() {
    let f = Fixture::new();
    let expected = f.temp.path().join("expected.json");
    write(&expected, &f.extraction(false));
    let marker = f.temp.path().join("attempt.txt");
    let script = f.temp.path().join("adapter.ps1");
    fs::write(&script,r#"param([string]$Expected, [string]$Marker)
[Console]::InputEncoding = New-Object Text.UTF8Encoding($false)
[Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)
$request = [Console]::In.ReadToEnd() | ConvertFrom-Json
$reply = [IO.File]::ReadAllText($Expected) | ConvertFrom-Json
if (-not (Test-Path -LiteralPath $Marker)) {
    [IO.File]::WriteAllText($Marker, 'first')
    $reply.items[0].classification.PSObject.Properties.Remove('category')
} else {
    if (-not $request.previous_error -or -not $request.previous_reply -or -not $request.reply_schema -or -not $request.draft.revision) { exit 3 }
    $reply = @{ draft=$request.draft.revision; set=@{ '/items/0/classification/category'='specification' } }
    [IO.File]::WriteAllText($Marker, 'corrected')
}
@{ protocol=1; task_id=$request.task_id; reply=$reply; reported_cost_usd=0.01 } | ConvertTo-Json -Depth 30 -Compress | Write-Output
"#).unwrap();
    let shell = PathBuf::from(std::env::var("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let a = format!("--arg={}", script.display());
    let b = format!("--arg={}", expected.display());
    let c = format!("--arg={}", marker.display());
    f.call(&[
        "run",
        "--provider",
        "command",
        "--executable",
        shell.to_str().unwrap(),
        "--model",
        "fixture",
        "--max-calls",
        "2",
        "--max-retries",
        "1",
        "--arg=-NoProfile",
        "--arg=-NonInteractive",
        "--arg=-ExecutionPolicy",
        "--arg=Bypass",
        "--arg=-File",
        &a,
        &b,
        &c,
    ]);
    assert_eq!(fs::read_to_string(marker).unwrap(), "corrected");
    assert!(!f.root.join("work").exists());
    let state = f.state();
    assert_eq!(state["runs"].as_array().unwrap().len(), 2);
    assert_eq!(state["runs"][0]["accepted"], false);
    assert_eq!(state["runs"][1]["accepted"], true);
    assert!(state["replies"]["doc"].is_string());
    let history = f.call(&["history"]);
    assert_eq!(history["external_interventions"], 0);
    assert_eq!(history["first_response_acceptance"]["accepted"], 0);
    assert_eq!(history["failed_provider_calls"], 1);
}

#[test]
fn unchanged_diagnostics_escalate_wording_only_repairs_to_review() {
    let f = Fixture::new();
    let mut state = f.state();
    state["max_rounds"] = json!(8);
    write(&f.root.join("state.json"), &state);
    f.submit(&f.state()["tasks"][0], &f.extraction(true));
    for round in 0..3 {
        let task = f.state()["tasks"][0].clone();
        assert_eq!(task["stage"], "repair");
        let scope = f.wire(f.object(&task["scope"]));
        let path = f.temp.path().join("wording.json");
        write(
            &path,
            &json!({"base":scope["base"],"changes":[{"key":"a","set":{"name":format!("Renamed {round}")}}]}),
        );
        f.call(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap(),
        ]);
    }
    let state = f.state();
    assert_eq!(state["status"], "awaiting_replies");
    assert_eq!(state["escalation"]["reason"], "stalled_diagnostics");
    assert_eq!(state["repair_rounds"]["doc"], 3);
    let tasks = state["tasks"].as_array().unwrap().clone();
    assert!(tasks.iter().all(|t| t["stage"] != "repair"));
    for task in &tasks {
        let context = f.object(&task["context"]);
        assert_eq!(
            context["escalation"]["concerns"][0]["diagnostic"]["code"],
            "assumed_condition"
        );
        assert!(context["escalation"]["guidance"].is_string());
    }
    for task in tasks {
        f.submit(&task, &f.review(&task, json!([])));
    }
    let state = f.state();
    assert_eq!(state["status"], "needs_decision");
    assert_eq!(state["blocked"], json!([]));
    let open = read(&f.root.join("draft/open-issues.json"));
    assert_eq!(open["reviewed"], true);
    assert_eq!(
        open["concerns"][0]["diagnostic"]["code"],
        "assumed_condition"
    );
    let draft = fs::read_to_string(f.root.join("draft/design.draft.md")).unwrap();
    assert!(draft.contains("（草稿）"));
    assert!(!f.command(&["export"]).status.success());
    assert_eq!(f.call(&["advance"])["status"], "needs_decision");
}

#[test]
fn configured_module_names_are_given_to_agents_and_enforced() {
    let mut f = Fixture::new();
    f.root = f.temp.path().join(".arp/work/workflow/vocabulary");
    let modules = f.temp.path().join("modules.json");
    write(&modules, &json!({"app":"Application"}));
    f.call(&[
        "init",
        "--input",
        f.temp.path().join("input.json").to_str().unwrap(),
        "--modules",
        modules.to_str().unwrap(),
    ]);
    let task = f.state()["tasks"][0].clone();
    let inspected = f.call(&[
        "read",
        "--task",
        task["id"].as_str().unwrap(),
        "--pointer",
        "/module_vocabulary",
    ]);
    assert_eq!(inspected["value"]["app"], "Application");
    let mut reply = f.extraction(false);
    reply["modules"]["app"] = json!("Different name");
    reply["items"][0]["classification"]["related"] = json!(["missing-item"]);
    let path = f.temp.path().join("bad.json");
    write(&path, &reply);
    assert!(
        !f.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert!(
        f.state()["tasks"][0]["diagnostics"]
            .to_string()
            .contains("module_vocabulary_mismatch")
    );
    assert!(
        f.state()["tasks"][0]["diagnostics"]
            .to_string()
            .contains("unknown or self relationship")
    );
    let mut reply = f.extraction(false);
    reply["modules"] = json!({});
    f.submit(&task, &reply);
}

#[test]
fn merge_rejects_dangling_links_and_lost_coverage_before_adoption() {
    let f = Fixture::new();
    let mut reply = f.extraction(false);
    reply["items"][1]["subject"] = json!("a");
    reply["items"][0]["classification"]["related"] = json!(["b"]);
    f.submit(&f.state()["tasks"][0], &reply);
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "restructure");
    let before = f.state()["replies"].clone();
    reply["items"].as_array_mut().unwrap().pop();
    reply["items"][0]["evidence"] = json!(["s1", "s2"]);
    let mut change = json!({"bases":task["bases"],"replacements":[reply],"mapping":[{"from":["doc/a","doc/b"],"to":["doc/a"],"reason":"Same claim repeated in two sheets; preserve both citations"}]});
    let path = f.temp.path().join("merge.json");
    write(&path, &change);
    assert!(
        !f.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(f.state()["replies"], before);
    change["replacements"][0]["items"][0]["classification"]["related"] = json!([]);
    change["replacements"][0]["items"][0]["evidence"] = json!(["s1"]);
    write(&path, &change);
    assert!(
        !f.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap()
        ])
        .status
        .success()
    );
    assert_eq!(f.state()["replies"], before);
    change["replacements"][0]["items"][0]["evidence"] = json!(["s1", "s2"]);
    f.submit(&task, &change);
    assert_eq!(
        f.object(&f.state()["replies"]["doc"])["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn restructuring_does_not_discard_unhandled_review_findings() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    let manual =
        json!({"message":"Original diagram must be inspected","items":[],"action":"manual_triage"});
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let findings = if task["stage"] == "review" {
            json!([{"message":"Clarify the claim structure","items":["doc/a"],"action":"scoped_restructure"},manual])
        } else {
            json!([])
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "restructure");
    let mut replacement = f.extraction(false);
    replacement["items"][0]["name"] = json!("Clarified claim");
    let path = f.temp.path().join("structure.json");
    write(
        &path,
        &f.wire(json!({"bases":task["bases"],"replacements":[replacement],"mapping":[]})),
    );
    f.call(&[
        "submit",
        "--task",
        task["id"].as_str().unwrap(),
        "--reply",
        path.to_str().unwrap(),
    ]);
    let state = f.state();
    assert_eq!(state["status"], "awaiting_replies");
    assert_eq!(state["findings"], json!([manual]));
    assert_eq!(state["escalation"]["reason"], "unrepairable");
    let tasks = state["tasks"].as_array().unwrap().clone();
    for task in &tasks {
        assert!(
            f.object(&task["context"])["escalation"]["concerns"]
                .to_string()
                .contains("Original diagram")
        );
    }
    for task in tasks {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "needs_decision");
    let open = read(&f.root.join("draft/open-issues.json"));
    assert_eq!(open["concerns"][0]["finding"], manual);
    assert_eq!(open["concerns"][0]["status"], "needs_decision");
}

#[test]
fn extraction_repair_review_reuse_finalize_and_export_integrity() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(true));
    let state = f.state();
    let task = &state["tasks"][0];
    assert_eq!(task["stage"], "repair");
    let scope = f.wire(f.object(&task["scope"]));
    let context = f.object(&task["context"]);
    assert_eq!(context["sources"]["rows"].as_array().unwrap().len(), 1);
    let visible = f.call(&[
        "read",
        "--task",
        task["id"].as_str().unwrap(),
        "--pointer",
        "packet",
    ]);
    assert!(visible["value"].get("sources").is_none());
    assert_eq!(visible["value"]["document"], "doc");
    assert_eq!(
        f.object(&task["packet"])["sources"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    f.submit(task,&json!({"base":scope["base"],"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]}));
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 2);
    for task in tasks {
        let packet = f.object(&task["packet"]);
        let findings = if packet["document"] == "doc" {
            json!([{"message":"clarify name","items":["doc/a"],"action":"field_repair"}])
        } else {
            json!([])
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "repair");
    let scope = f.wire(f.object(&task["scope"]));
    assert_eq!(scope["allowed_keys"], json!(["a"]));
    f.submit(
        &task,
        &json!({"base":scope["base"],"changes":[{"key":"a","set":{"name":"Alpha state"}}]}),
    );
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| f.object(&t["packet"])["sheet"] != "B"));
    let document_review = tasks.iter().find(|t| t["stage"] == "review").unwrap();
    let confirmation = f.object(&document_review["context"])["confirmation"].clone();
    assert_eq!(confirmation["required_sources"], json!(["s1"]));
    assert_eq!(confirmation["carried_audits"][0]["sources"], json!(["s2"]));
    let delivered = f.call(&["read", "--task", document_review["id"].as_str().unwrap()]);
    assert_eq!(delivered["page"]["complete"], true);
    let packet = &delivered["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["pointer"] == "/packet")
        .unwrap()["value"];
    assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(packet["sources"]["rows"][0][0], "s1");
    assert_eq!(
        f.object(&document_review["packet"])["sources"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let mut invalid = f.review(document_review, json!([]));
    invalid["audits"] = json!([]);
    assert!(
        !f.command(&[
            "validate-reply",
            "--task",
            document_review["id"].as_str().unwrap(),
            "--json",
            &invalid.to_string()
        ])
        .status
        .success()
    );

    for task in tasks {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
    let design = f.temp.path().join(".arp/cache/output/design.md");
    let content = fs::read(&design).unwrap();
    assert!(String::from_utf8_lossy(&content).contains("Alpha state"));
    f.call(&["export"]);
    f.call(&["compact"]);
    f.call(&["advance"]);
    assert_eq!(fs::read(&design).unwrap(), content);
    assert!(f.root.join("archive.zip").exists());
    // Only the current state is kept, not a copy of each earlier one.
    assert!(f.state().get("previous").is_none());
    fs::write(&design, b"user modified").unwrap();
    assert!(!f.command(&["export"]).status.success());
    assert_eq!(fs::read(design).unwrap(), b"user modified");
    assert!(!f.command(&["update"]).status.success());
}
#[test]
fn exhausted_run_keeps_all_document_findings_and_does_not_restart() {
    let f = two_documents("exhausted", false, &["--max-rounds", "1"]);
    let mut state = f.state();
    state["repair_rounds"]["doc"] = json!(1);
    state["round"] = json!(1);
    write(&f.root.join("state.json"), &state);
    for task in state["tasks"].as_array().unwrap() {
        let findings = match task["document"].as_str() {
            Some(doc) => {
                json!([{"message":"wrong condition affects execution", "items":[format!("{doc}/a")], "action":"field_repair"}])
            }
            None => json!([]),
        };
        f.submit(task, &f.review(task, findings));
    }
    let state = f.state();
    assert_eq!(state["status"], "needs_decision");
    assert_eq!(state["escalation"]["reason"], "round_limit");
    assert!(state["tasks"].as_array().unwrap().is_empty());
    let open = read(&f.root.join("draft/open-issues.json"));
    assert_eq!(open["concerns"].as_array().unwrap().len(), 2);
    assert_eq!(f.call(&["advance"])["status"], "needs_decision");
    assert_eq!(f.state()["submissions"], state["submissions"]);
}

#[test]
fn no_op_repairs_and_unscoped_findings_end_in_a_draft_for_decision() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(true));
    let task = f.state()["tasks"][0].clone();
    let scope = f.wire(f.object(&task["scope"]));
    let path = f.temp.path().join("noop.json");
    write(&path, &json!({"base":scope["base"],"changes":[]}));
    f.call(&[
        "submit",
        "--task",
        task["id"].as_str().unwrap(),
        "--reply",
        path.to_str().unwrap(),
    ]);
    let state = f.state();
    assert_eq!(state["escalation"]["reason"], "repair_no_progress");
    assert_eq!(state["repair_rounds"], json!({}));
    for task in state["tasks"].as_array().unwrap().clone() {
        assert_ne!(task["stage"], "repair");
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "needs_decision");
    assert!(f.root.join("draft/design.draft.md").exists());
    // A corrected extraction voids the escalation and resumes normally.
    let corrected = f.temp.path().join("corrected.json");
    write(&corrected, &f.extraction(false));
    f.call(&["update", "--reply", corrected.to_str().unwrap()]);
    let state = f.state();
    assert_eq!(state["status"], "awaiting_replies");
    assert!(state.get("escalation").is_none());
    for task in state["tasks"].as_array().unwrap().clone() {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
    let g = Fixture::new();
    g.submit(&g.state()["tasks"][0], &g.extraction(false));
    let tasks = g.state()["tasks"].as_array().unwrap().clone();
    for task in tasks {
        let value = g.review(
            &task,
            if task["stage"] == "global-review" {
                json!([{"message":"ambiguous finding","items":[],"action":"manual_triage"}])
            } else {
                json!([])
            },
        );
        let path = g.temp.path().join("reply.json");
        write(&path, &value);
        g.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap(),
        ]);
    }
    let state = g.state();
    assert_eq!(state["status"], "needs_decision");
    assert_eq!(state["escalation"]["reason"], "unrepairable");
    let open = read(&g.root.join("draft/open-issues.json"));
    assert_eq!(open["reviewed"], false);
    assert_eq!(
        open["concerns"][0]["finding"]["message"],
        "ambiguous finding"
    );
    assert_eq!(open["concerns"][0]["status"], "needs_decision");
}
#[test]
fn scoped_reviews_reject_context_as_audited_source_and_stale_replies() {
    let f = Fixture::new();
    let packet = f.object(&f.state()["packets"]["doc"]);
    let path = f.temp.path().join("regions.json");
    write(
        &path,
        &json!({"doc":{"packet":packet["packet"],"regions":[{"sources":["s1"],"context":["s2"]},{"sources":["s2"],"context":[]}]}}),
    );
    let reply = f.temp.path().join("reply.json");
    write(&reply, &f.extraction(false));
    f.call(&[
        "update",
        "--regions",
        path.to_str().unwrap(),
        "--reply",
        reply.to_str().unwrap(),
    ]);
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 3);
    let task = tasks
        .iter()
        .find(|t| f.object(&t["packet"])["scope"]["sources"] == json!(["s1"]))
        .unwrap();
    let mut bad = f.review(task, json!([]));
    bad["audits"][0]["sources"]
        .as_array_mut()
        .unwrap()
        .push(json!("s2"));
    write(&reply, &bad);
    assert!(
        !f.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            reply.to_str().unwrap()
        ])
        .status
        .success()
    );
    bad = f.review(task, json!([]));
    bad["packet"] = json!("stale");
    write(&reply, &bad);
    assert!(
        !f.command(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            reply.to_str().unwrap()
        ])
        .status
        .success()
    );
    for task in tasks {
        f.submit(&task, &f.review(&task, json!([])));
    }
    assert_eq!(f.state()["status"], "complete");
}
#[test]
fn recovery_retains_failed_logs_rejects_implicit_retry_and_locks_other_processes() {
    let f = Fixture::new();
    let mut state = f.state();
    let id = state["tasks"][0]["id"].as_str().unwrap().to_owned();
    state["tasks"][0]["state"] = json!("running");
    let old_reply = serde_json::to_vec(&f.extraction(false)).unwrap();
    let old_digest = hash(&old_reply);
    fs::write(f.root.join(format!("objects/{old_digest}.json")), old_reply).unwrap();
    state["tasks"][0]["rejected_reply"] = json!(old_digest);
    write(&f.root.join("state.json"), &state);
    let dir = f.root.join("work").join(&id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("call.run.json"), b"{invalid").unwrap();
    fs::write(dir.join("call.stderr"), b"interrupted call").unwrap();
    assert!(!f.command(&["recover", "--task", &id]).status.success());
    assert_eq!(f.state()["tasks"][0]["state"], "failed");
    assert!(
        f.state()["submissions"].as_array().unwrap().is_empty(),
        "transport failure must not resubmit a previous response"
    );
    assert!(!dir.exists());
    assert!(!f.command(&["update"]).status.success());
    assert!(!f.command(&["advance"]).status.success());
    f.call(&["compact"]);
    let log = f.state()["runs"][0]["artifacts"]["call.stderr"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut archive =
        zip::ZipArchive::new(fs::File::open(f.root.join("archive.zip")).unwrap()).unwrap();
    let mut bytes = Vec::new();
    archive
        .by_name(&log)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"interrupted call");
    f.call(&["retry", "--task", &id, "--reason", "connection restored"]);
    assert_eq!(f.state()["tasks"][0]["state"], "pending");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.root.join(".rust-workflow.lock"))
        .unwrap();
    lock.lock().unwrap();
    // The other process waits for the lock rather than reading the state.
    let mut waiting = f
        .process(&["status"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(waiting.try_wait().unwrap().is_none());
    drop(lock);
    assert!(waiting.wait_with_output().unwrap().status.success());
}
#[test]
fn unsupported_state_and_binary_changes_are_rejected_without_rewriting() {
    let f = Fixture::new();
    let path = f.root.join("state.json");
    let mut state = f.state();
    state["version"] = json!(99);
    write(&path, &state);
    let before = fs::read(&path).unwrap();
    assert!(!f.command(&["advance"]).status.success());
    assert_eq!(fs::read(&path).unwrap(), before);
    state["version"] = json!(1);
    state["binary_hash"] = json!("changed");
    write(&path, &state);
    assert!(!f.command(&["advance"]).status.success());
}

#[test]
fn the_program_is_hashed_again_only_when_its_description_changes() {
    let f = Fixture::new();
    let cache = f.root.join("status-cache/binary.json");
    let kept = read(&cache);
    let program = hash(&fs::read(env!("CARGO_BIN_EXE_arp4")).unwrap());
    assert_eq!(kept["hash"], program);
    assert_eq!(f.state()["binary_hash"], program);
    // A hash kept for this program is used as it is, without reading the program.
    write(&cache, &json!({"program":kept["program"],"hash":"changed"}));
    let refused = f.command(&["advance"]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stdout).contains("CLI binary changed"));
    // One kept for another program, or none, is made again from the program.
    write(
        &cache,
        &json!({"program":"another program","hash":"changed"}),
    );
    f.call(&["advance"]);
    assert_eq!(read(&cache), kept);
    fs::remove_file(&cache).unwrap();
    f.call(&["advance"]);
    assert_eq!(read(&cache), kept);
}

#[test]
fn malformed_control_state_is_rejected_before_mutation() {
    let f = Fixture::new();
    let path = f.root.join("state.json");
    let original = f.state();
    for (pointer, invalid) in [
        ("/tasks/0/stage", json!("unknown-stage")),
        ("/tasks/0/state", json!("unknown-state")),
        ("/tasks/0/packet", json!(42)),
        ("/status", json!("unknown-status")),
        ("/round", json!("1")),
        ("/repair_rounds", json!([])),
        ("/review_granularity", json!("unknown-granularity")),
        ("/replies", json!([])),
        ("/exports", json!({"design.md":42})),
    ] {
        let mut state = original.clone();
        *state.pointer_mut(pointer).unwrap() = invalid;
        write(&path, &state);
        let before = fs::read(&path).unwrap();
        let output = f.command(&["status"]);
        assert!(!output.status.success(), "accepted invalid {pointer}");
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(response["ok"], false);
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    for field in ["repair_rounds", "review_granularity", "extract_max_bytes"] {
        let mut state = original.clone();
        state.as_object_mut().unwrap().remove(field);
        write(&path, &state);
        let before = fs::read(&path).unwrap();
        assert!(
            !f.command(&["advance"]).status.success(),
            "defaulted missing {field}"
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn workflow_can_initialize_through_library_without_a_cli_subprocess() {
    use arp4_cli::workflow::{ReviewGranularity, WorkflowCommand, execute};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("run");
    let input = temp.path().join("input.json");
    write(
        &input,
        &json!({"schema_version":1,"structure_requirements":{"doc":[]},"revisions":{"doc":"a".repeat(64)},"warnings":[],"sources":[{
        "id":hash(&encoded(&json!(["doc","/value"]))),"document":"doc","location":"/value","text":"enabled"}]}),
    );
    // current_exe() here is the Rust test executable, which cannot run ARP CLI commands.
    let result = execute(
        &root,
        WorkflowCommand::Init {
            review_plan: None,
            input: input.clone(),
            reply: Vec::new(),
            regions: None,
            max_rounds: 8,
            review_granularity: ReviewGranularity::Adaptive,
            modules: None,
            extract_max_chars: 0,
            extract_max_sources: 0,
            extract_max_bytes: 98304,
            reference: Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(result["status"], "awaiting_replies");
    let next = execute(&root, WorkflowCommand::Next).unwrap();
    assert_eq!(next["next"]["stage"], "extract");
    let state_path = root.join("state.json");
    let before = fs::read(&state_path).unwrap();
    let mut invalid = read(&input);
    invalid["sources"][0]["id"] = json!("invalid-identity");
    write(&input, &invalid);
    assert!(
        execute(
            &root,
            WorkflowCommand::Update {
                input: Some(input.clone()),
                reply: Vec::new(),
                regions: None,
                reference: Vec::new(),
            }
        )
        .is_err()
    );
    assert_eq!(fs::read(&state_path).unwrap(), before);
    // The initial extraction path must perform the same input validation as the CLI.
    let invalid_run = temp.path().join("invalid-run");
    let blocked = execute(
        &invalid_run,
        WorkflowCommand::Init {
            review_plan: None,
            input,
            reply: Vec::new(),
            regions: None,
            max_rounds: 8,
            review_granularity: ReviewGranularity::Adaptive,
            modules: None,
            extract_max_chars: 0,
            extract_max_sources: 0,
            extract_max_bytes: 98304,
            reference: Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(blocked["status"], "blocked");
    assert_eq!(blocked["tasks"], json!([]));
    assert!(
        blocked["blocked"][0]["message"]
            .as_str()
            .unwrap()
            .contains("source identity mismatch")
    );
}
#[cfg(windows)]
#[test]
fn command_provider_executes_once_and_rejects_unsupported_budget() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let response = f.temp.path().join("response.json");
    write(
        &response,
        &json!({"protocol":1,"task_id":task["id"],"reply":f.extraction(false),"usage":{"inputTokens":123},"reported_cost_usd":0.01}),
    );
    let shell = PathBuf::from(std::env::var("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let script = f.temp.path().join("provider.ps1");
    fs::write(&script,"param([string]$Response)\n[Console]::InputEncoding = New-Object Text.UTF8Encoding($false)\n[Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)\n$request = [Console]::In.ReadToEnd() | ConvertFrom-Json\nif ($request.protocol -ne 1 -or -not $request.task -or -not $request.system) { exit 2 }\n[Console]::Out.Write([IO.File]::ReadAllText($Response))\n").unwrap();
    let a = format!("--arg={}", script.display());
    let b = format!("--arg={}", response.display());
    let arguments = [
        "run",
        "--provider",
        "command",
        "--executable",
        shell.to_str().unwrap(),
        "--model",
        "fixture",
        "--max-calls",
        "1",
        "--arg=-NoProfile",
        "--arg=-NonInteractive",
        "--arg=-ExecutionPolicy",
        "--arg=Bypass",
        "--arg=-File",
        &a,
        &b,
    ];
    let mut invalid = arguments.to_vec();
    invalid.extend(["--max-budget-usd", "1"]);
    assert!(!f.command(&invalid).status.success());
    assert_eq!(f.state()["runs"], json!([]));
    let result = f.call(&arguments);
    assert_eq!(result["status"], "awaiting_replies");
    assert_eq!(result["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(f.state()["runs"].as_array().unwrap().len(), 1);
    assert_eq!(f.state()["runs"][0]["usage"]["inputTokens"], 123);
    let request = f.object(&f.state()["runs"][0]["artifacts"]["request.json"]);
    let packet = f.object(&task["packet"]);
    let prompt = request["task"].as_str().unwrap();
    assert!(!prompt.contains(packet["packet"].as_str().unwrap()));
    assert!(!prompt.contains(packet["contract"].as_str().unwrap()));
    assert!(prompt.contains(f.wire(packet.clone())["packet"].as_str().unwrap()));
    assert!(prompt.contains("A enabled"));
    let actual = f.object(&f.state()["replies"]["doc"]);
    assert_eq!(actual["packet"], packet["packet"]);
    assert!(!f.root.join("work").exists());
}

/// The command provider is started with what a program needs to start and
/// the variables --pass-env names, not the rest of the caller's environment;
/// the run command is written to the operation log with the run it resumed.
#[cfg(windows)]
#[test]
fn command_provider_gets_only_the_environment_named_and_the_run_is_logged() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let response = f.temp.path().join("response.json");
    write(
        &response,
        &json!({"protocol":1,"task_id":task["id"],"reply":f.extraction(false),"reported_cost_usd":0.01}),
    );
    let seen = f.temp.path().join("seen.txt");
    let shell = PathBuf::from(std::env::var("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let script = f.temp.path().join("provider.ps1");
    fs::write(&script,"param([string]$Response,[string]$Seen)\n[Console]::InputEncoding = New-Object Text.UTF8Encoding($false)\n[Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)\n$null = [Console]::In.ReadToEnd()\n[IO.File]::WriteAllText($Seen, \"secret=$env:ARP4_TEST_SECRET;named=$env:ARP4_TEST_NAMED;system=$([bool]$env:SystemRoot)\")\n[Console]::Out.Write([IO.File]::ReadAllText($Response))\n").unwrap();
    let a = format!("--arg={}", script.display());
    let b = format!("--arg={}", response.display());
    let c = format!("--arg={}", seen.display());
    let output = f
        .process(&[
            "run",
            "--provider",
            "command",
            "--executable",
            shell.to_str().unwrap(),
            "--model",
            "fixture",
            "--max-calls",
            "1",
            "--pass-env",
            "ARP4_TEST_NAMED",
            "--arg=-NoProfile",
            "--arg=-NonInteractive",
            "--arg=-ExecutionPolicy",
            "--arg=Bypass",
            "--arg=-File",
            &a,
            &b,
            &c,
        ])
        .env("ARP4_TEST_SECRET", "s3cret")
        .env("ARP4_TEST_NAMED", "named")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        "secret=;named=named;system=True"
    );

    let log = f.temp.path().join(".arp/log");
    let records: Vec<Value> = fs::read_dir(&log)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .flat_map(|path| {
            fs::read_to_string(path)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect::<Vec<Value>>()
        })
        .collect();
    let run = records
        .iter()
        .find(|record| record["command"] == "spec workflow run")
        .unwrap_or_else(|| panic!("{records:?}"));
    assert_eq!(run["outcome"], "done", "{run}");
    assert_eq!(
        run["run"],
        f.root.file_name().unwrap().to_str().unwrap(),
        "{run}"
    );
    arp4_cli::data::validate("operation-record", run).unwrap();
}

#[cfg(windows)]
#[test]
fn command_timeout_and_bad_reply_preserve_logs_without_implicit_retries() {
    for (script_text, timeout) in [
        (
            "[Console]::Error.Write('started'); Start-Sleep -Seconds 30",
            "1",
        ),
        (
            "[Console]::Out.Write('{\"protocol\":1,\"task_id\":\"wrong\",\"reply\":{}}')",
            "20",
        ),
    ] {
        let f = Fixture::new();
        let script = f.temp.path().join("provider.ps1");
        fs::write(&script, script_text).unwrap();
        let shell = PathBuf::from(std::env::var("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let a = format!("--arg={}", script.display());
        let args = [
            "run",
            "--provider",
            "command",
            "--executable",
            shell.to_str().unwrap(),
            "--model",
            "fixture",
            "--max-calls",
            "3",
            "--timeout",
            timeout,
            "--arg=-NoProfile",
            "--arg=-NonInteractive",
            "--arg=-ExecutionPolicy",
            "--arg=Bypass",
            "--arg=-File",
            &a,
        ];
        assert!(!f.command(&args).status.success());
        let state = f.state();
        assert_eq!(state["status"], "blocked");
        assert_eq!(state["runs"].as_array().unwrap().len(), 1);
        let metadata = f.object(&state["runs"][0]["artifacts"]["call.run.json"]);
        let error = metadata["error"].as_str().unwrap();
        assert!(
            error.contains(if timeout == "1" {
                "timed out"
            } else {
                "task mismatch"
            }),
            "{error}"
        );
        assert!(!f.command(&args).status.success());
        assert_eq!(f.state()["runs"].as_array().unwrap().len(), 1);
        assert!(!f.root.join("work").exists());
        f.call(&["compact"]);
    }
}

#[cfg(windows)]
#[test]
fn declared_cost_of_a_failed_run_lets_a_total_budget_count_it() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    let script = f.temp.path().join("provider.ps1");
    fs::write(
        &script,
        "[Console]::Out.Write('{\"protocol\":1,\"task_id\":\"wrong\",\"reply\":{}}')",
    )
    .unwrap();
    let shell = PathBuf::from(std::env::var("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let a = format!("--arg={}", script.display());
    let failing = [
        "run",
        "--provider",
        "command",
        "--executable",
        shell.to_str().unwrap(),
        "--model",
        "fixture",
        "--arg=-NoProfile",
        "--arg=-NonInteractive",
        "--arg=-ExecutionPolicy",
        "--arg=Bypass",
        "--arg=-File",
        &a,
    ];
    assert!(!f.command(&failing).status.success());
    assert!(f.state()["runs"][0]["reported_cost_usd"].is_null());
    f.call(&["retry", "--task", id, "--reason", "Fixture provider fixed"]);
    let budgeted = [
        "run",
        "--provider",
        "claude-code",
        "--executable",
        shell.to_str().unwrap(),
        "--model",
        "fixture",
        "--total-budget-usd",
        "1",
    ];
    let refused = f.command(&budgeted);
    assert!(!refused.status.success());
    let text = String::from_utf8_lossy(&refused.stdout).to_string();
    assert!(text.contains("record-usage --run"), "{text}");
    let usage = f.temp.path().join("cost.json");
    write(&usage, &json!({"reported_cost_usd":5.0}));
    let declare = |cost: &str| {
        let mut args = vec![
            "record-usage",
            "--task",
            id,
            "--run",
            "1",
            "--usage-file",
            usage.to_str().unwrap(),
            "--actor",
            "operator",
        ];
        if !cost.is_empty() {
            args.extend(["--reason", cost]);
        }
        f.command(&args)
    };
    assert!(!declare("").status.success());
    assert!(f.state()["runs"][0]["reported_cost_usd"].is_null());
    let history: Value = serde_json::from_slice(&declare("Billing console charge").stdout).unwrap();
    assert_eq!(history["runs"][0]["run"], 1, "{history}");
    assert_eq!(history["runs"][0]["reported_cost_usd"], 5.0);
    assert_eq!(
        history["runs"][0]["cost_declaration"],
        json!({"actor":"operator","reason":"Billing console charge"})
    );
    // Repeating the declaration changes nothing; another cost is refused.
    assert!(declare("Billing console charge").status.success());
    write(&usage, &json!({"reported_cost_usd":4.0}));
    assert!(!declare("Billing console charge").status.success());
    assert_eq!(f.state()["runs"][0]["reported_cost_usd"], 5.0);
    // The declared cost already exceeds the budget, so no provider is called.
    let blocked = f.command(&budgeted);
    assert!(!blocked.status.success());
    let state = f.state();
    assert_eq!(
        state["blocked"][0]["code"], "total_budget_exhausted",
        "{state}"
    );
    assert_eq!(state["blocked"][0]["spent"], 5.0);
    assert_eq!(state["runs"].as_array().unwrap().len(), 1);
}

#[test]
fn rejected_replies_return_structured_diagnostics_that_are_never_cut() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    let bad_item = |i: usize| {
        json!({"key":format!("k{i}"),"name":"n","section":"data","subject":"s","property":"p",
            "condition":{"basis":"unspecified"},"value":{"kind":"quantity","amount":1},
            "evidence":["s1"],"classification":{"category":"specification","module":"app"}})
    };
    // Small rejection: every diagnostic is returned as JSON, not as escaped text.
    let mut reply = f.extraction(false);
    reply["items"] = json!([bad_item(0), bad_item(1), {
        "key":"k2","name":"n","section":"bogus","subject":"s","property":"p",
        "condition":{"basis":"unspecified"},"value":{"kind":"text","text":"x"},
        "evidence":["s1"],"classification":{"category":"specification","module":"app"}}]);
    let output = f.command(&["validate-reply", "--task", id, "--json", &reply.to_string()]);
    assert!(!output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["ok"], false);
    let error = &response["error"];
    assert_eq!(error["code"], "reply_validation_failed");
    assert!(error.get("message").is_none(), "{error}");
    assert!(error.get("truncated").is_none());
    assert!(error.get("diagnostics_omitted").is_none());
    let diagnostics = error["diagnostics"].as_array().unwrap();
    assert!(diagnostics.len() >= 3, "{error}");
    for diagnostic in diagnostics {
        assert_eq!(diagnostic["code"], "schema_violation");
        assert!(diagnostic["path"].as_str().unwrap().starts_with("/items/"));
        // Messages name the rule; the offending object is not dumped into them.
        assert!(!diagnostic["message"].as_str().unwrap().contains("amount"));
    }
    let section = diagnostics
        .iter()
        .find(|d| d["path"] == "/items/2/section")
        .unwrap();
    assert_eq!(section["value"], "bogus");
    assert!(
        diagnostics
            .iter()
            .all(|d| d["path"] != "/items/0/value" || d.get("value").is_none())
    );

    // Large rejection: whole diagnostics are dropped from the end and counted.
    let mut large = f.extraction(false);
    large["items"] = json!((0..400).map(bad_item).collect::<Vec<_>>());
    let large_path = f.temp.path().join("large.json");
    write(&large_path, &large);
    let large_path = large_path.to_str().unwrap();
    let output = f.command(&["validate-reply", "--task", id, "--reply", large_path]);
    assert!(!output.status.success());
    assert!(output.stdout.len() < 16 * 1024, "{}", output.stdout.len());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    let error = &response["error"];
    let kept = error["diagnostics"].as_array().unwrap();
    let omitted = error["diagnostics_omitted"].as_u64().unwrap();
    assert!(!kept.is_empty() && omitted > 0, "{error}");
    assert!(kept.len() as u64 + omitted >= 400);
    for (i, diagnostic) in kept.iter().enumerate() {
        assert_eq!(diagnostic["path"], format!("/items/{i}/value"));
    }
    assert_eq!(f.state()["tasks"][0]["state"], "pending");
    assert!(f.state()["tasks"][0].get("diagnostics").is_none());

    // A rejected submit keeps the complete diagnostics in state; views page them.
    let output = f.command(&["submit", "--task", id, "--reply", large_path]);
    assert!(!output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "reply_validation_failed");
    let stored = f.state()["tasks"][0]["diagnostics"].clone();
    assert_eq!(stored["code"], "reply_validation_failed");
    let total = stored["diagnostics"].as_array().unwrap().len();
    assert_eq!(total as u64, kept.len() as u64 + omitted);
    let status = f.call(&["status"]);
    let rendered = status.to_string();
    assert!(rendered.len() < 16 * 1024, "{}", rendered.len());
    let row = &status["tasks"][0];
    assert_eq!(row["task_ref"], f.call(&["next"])["next"]["task_ref"]);
    for absent in ["id", "packet", "task", "error", "rejected_reply", "reply"] {
        assert!(row.get(absent).is_none(), "{absent}: {row}");
    }
    // Too large for a row: omitted explicitly, never silently.
    assert_eq!(row["omitted_fields"], json!(["diagnostics"]));
    assert_eq!(row["index"], 0);
    let action = &status["next_actions"][0];
    assert_eq!(action["tasks"], json!([row["task_ref"]]));
    assert_eq!(action["count"], 1);
    assert!(action.get("error").is_none() && action.get("diagnostics").is_none());
    let mut seen = 0;
    let mut offset = 0;
    loop {
        let page = f.call(&[
            "read",
            "--task",
            id,
            "--pointer",
            "previous_error/diagnostics",
            "--limit",
            "100",
            "--offset",
            &offset.to_string(),
        ]);
        for entry in page["entries"].as_array().unwrap() {
            assert_eq!(entry["value"]["path"], format!("/items/{seen}/value"));
            seen += 1;
        }
        match page["page"]["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(seen, total);
    // The entire diagnostics object is obtained by continuing the same read.
    // No child-pointer discovery is necessary.
    let mut offset = 0;
    let mut diagnostics = Vec::new();
    loop {
        let page = f.call(&[
            "read",
            "--task",
            id,
            "--pointer",
            "previous_error",
            "--offset",
            &offset.to_string(),
        ]);
        if let Some(value) = page.get("value") {
            assert_eq!(value, &stored);
            diagnostics = value["diagnostics"].as_array().unwrap().clone();
        } else {
            for entry in page["entries"].as_array().unwrap() {
                let pointer = entry["pointer"].as_str().unwrap();
                assert!(entry.get("needs_read").is_none());
                if pointer == "/previous_error/diagnostics" {
                    diagnostics.extend(entry["value"].as_array().unwrap().iter().cloned());
                } else if pointer.starts_with("/previous_error/diagnostics/") {
                    diagnostics.push(entry["value"].clone());
                }
            }
        }
        match page["page"]["next_offset"].as_u64() {
            Some(next) => {
                assert!(next > offset);
                offset = next;
            }
            None => break,
        }
    }
    assert_eq!(
        diagnostics,
        stored["diagnostics"].as_array().unwrap().clone()
    );
}

#[test]
fn status_pages_tasks_and_omits_empty_fields() {
    let f = Fixture::new();
    let mut state = f.state();
    let template = state["tasks"][0].clone();
    let tasks: Vec<_> = (0..45)
        .map(|i| {
            let mut task = template.clone();
            task["id"] = json!(format!("{i:02x}{}", &template["id"].as_str().unwrap()[2..]));
            task["document"] = json!(format!("doc{i}"));
            task
        })
        .collect();
    state["tasks"] = json!(tasks);
    write(&f.root.join("state.json"), &state);
    let first = f.call(&["status"]);
    // A page that is not the last names the command reading the next.
    let mut page = first["page"].clone();
    let next = page.as_object_mut().unwrap().remove("next").unwrap();
    assert!(
        next.as_str()
            .is_some_and(|next| next.starts_with("arp4 spec workflow")
                && next.ends_with("status --offset 20")),
        "{next}"
    );
    assert_eq!(
        page,
        json!({"total":45,"offset":0,"returned":20,"next_offset":20})
    );
    assert_eq!(first["tasks"].as_array().unwrap().len(), 20);
    for absent in [
        "blocked",
        "deferred",
        "exports",
        "drafts",
        "escalation",
        "quality",
        "repair_rounds",
    ] {
        assert!(first.get(absent).is_none(), "{absent}");
    }
    assert_eq!(
        first["provenance"],
        json!({"details_command":"history","provider_calls":0,"failed_provider_calls":0,
            "external_interventions":0,"interactive_agent_submissions":0,
            "reported_cost_usd":null,"cost_complete":false,"unmeasured_calls":0,
            "token_usage_complete":false,"unmeasured_token_calls":0})
    );
    assert_eq!(first["run_id"], "current");
    assert!(first.get("command_prefix").is_none());
    assert_eq!(first["next_actions"].as_array().unwrap().len(), 1);
    assert_eq!(first["next_actions"][0]["count"], 45);
    assert_eq!(
        first["next_actions"][0]["tasks"].as_array().unwrap().len(),
        20
    );
    let mut refs = Vec::new();
    let mut offset = 0;
    loop {
        let page = f.call(&["status", "--limit", "10", "--offset", &offset.to_string()]);
        assert!(page.to_string().len() < 16 * 1024);
        for task in page["tasks"].as_array().unwrap() {
            assert_eq!(task["stage"], "extract");
            refs.push(task["task_ref"].as_str().unwrap().to_owned());
        }
        match page["page"]["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(refs.len(), 45);
    refs.sort();
    refs.dedup();
    assert_eq!(refs.len(), 45);
    let last = f.call(&["status", "--offset", "40"]);
    assert_eq!(last["tasks"].as_array().unwrap().len(), 5);
    assert_eq!(last["page"]["next_offset"], Value::Null);
    let next = f.command(&["next", "--limit", "5"]);
    assert!(next.status.success());
    let next: Value = serde_json::from_slice(&next.stdout).unwrap();
    assert_eq!(next["ignored_options"][0]["option"], "--limit");
    assert!(!f.command(&["next", "--offset", "5"]).status.success());
    assert!(!f.command(&["status", "--full"]).status.success());
}

#[test]
fn notices_group_repeated_source_findings_by_document() {
    let f = Fixture::new();
    let mut input = read(&f.temp.path().join("input.json"));
    let finding = r#"{"code":"R001","level":"warning","message":"図形は未抽出"}"#;
    input["sources"][1]["document"] = json!("other");
    input["sources"][1]["id"] = json!(hash(&encoded(&json!([
        "other",
        input["sources"][1]["location"]
    ]))));
    input["revisions"]["other"] = json!("b".repeat(64));
    input["structure_requirements"]["other"] = json!([]);
    input["warnings"] = json!([
        format!("doc: {finding}"),
        format!("other: {finding}"),
        "other: {\"code\":\"R002\",\"level\":\"warning\",\"message\":\"別件\"}"
    ]);
    let path = f.temp.path().join("warned-input.json");
    write(&path, &input);
    let f = Fixture {
        root: f.temp.path().join(".arp/work/workflow/warned"),
        temp: f.temp,
        previewed: RefCell::default(),
    };
    f.call(&["init", "--input", path.to_str().unwrap()]);
    let expected = json!([
        {"code":"R001","level":"warning","message":"図形は未抽出","documents":["doc","other"]},
        {"code":"R002","level":"warning","message":"別件","documents":["other"]}
    ]);
    assert_eq!(f.call(&["status"])["notices"], expected);
    assert_eq!(f.call(&["history"])["notices"], expected);
    // Persisted evidence keeps the original per-document strings.
    assert_eq!(f.state()["notices"].as_array().unwrap().len(), 3);
}

#[test]
fn status_tells_what_a_note_says_of_its_document_beyond_its_format() {
    let f = Fixture::new();
    let mut input = read(&f.temp.path().join("input.json"));
    let base = arp4_cli::document_source::base_note("xlsx");
    let note =
        |message: &str| json!({"code":"R001","level":"warning","message":message}).to_string();
    input["sources"][1]["document"] = json!("other");
    input["sources"][1]["id"] = json!(hash(&encoded(&json!([
        "other",
        input["sources"][1]["location"]
    ]))));
    input["revisions"]["other"] = json!("b".repeat(64));
    input["structure_requirements"]["other"] = json!([]);
    input["warnings"] = json!([
        format!("doc: {}", note(base)),
        format!(
            "other: {}",
            note(&format!("{base}次のシートは抽出していません: グラフ。"))
        )
    ]);
    let path = f.temp.path().join("noted-input.json");
    write(&path, &input);
    let f = Fixture {
        root: f.temp.path().join(".arp/work/workflow/noted"),
        temp: f.temp,
        previewed: RefCell::default(),
    };
    f.call(&["init", "--input", path.to_str().unwrap()]);
    // The note of a document that says only what its format fixes is left
    // out; the other tells what it adds.
    let expected = json!([
        {"code":"R001","level":"warning","message":"次のシートは抽出していません: グラフ。","documents":["other"]}
    ]);
    assert_eq!(f.call(&["status"])["notices"], expected);
    assert_eq!(f.call(&["status", "--summary"])["notices"], expected);
    assert_eq!(f.call(&["history"])["notices"], expected);
    // The state keeps the whole notes.
    let stored = f.state()["notices"].clone();
    assert_eq!(stored.as_array().unwrap().len(), 2);
    assert!(stored[0].as_str().unwrap().contains(base));
}

#[test]
fn history_lists_compact_submissions_and_pages_them() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    let mut bad = f.extraction(false);
    bad["items"][0]["section"] = json!("bogus");
    let output = f.command(&["submit", "--task", id, "--json", &bad.to_string()]);
    assert!(!output.status.success());
    f.submit(&task, &f.extraction(false));
    let history = f.call(&["history"]);
    let submissions = history["submissions"].as_array().unwrap();
    assert_eq!(submissions.len(), 2);
    let rejected = &submissions[0];
    assert!(id.starts_with(rejected["task_ref"].as_str().unwrap()));
    assert_eq!(rejected["accepted"], false);
    assert_eq!(rejected["origin"], "external");
    assert_eq!(rejected["diagnostics"]["code"], "reply_validation_failed");
    assert_eq!(
        rejected["diagnostics"]["diagnostics"][0]["path"],
        "/items/0/section"
    );
    for absent in ["task", "reply", "base", "error"] {
        assert!(rejected.get(absent).is_none(), "{absent}: {rejected}");
    }
    assert_eq!(submissions[1]["accepted"], true);
    assert!(submissions[1].get("diagnostics").is_none());
    assert_eq!(history["runs"], json!([]));
    assert_eq!(history["page"]["total"], 2);
    for absent in ["binary_hash", "input"] {
        assert!(history.get(absent).is_none(), "{absent}");
    }
    assert_eq!(history["notices"], json!([]));
    // Evidence stays complete in state.json.
    let stored = &f.state()["submissions"][0];
    assert_eq!(stored["task"], id);
    assert!(stored["reply"].is_string() && stored["error"].is_string());
    let first = f.call(&["history", "--limit", "1"]);
    assert_eq!(first["submissions"].as_array().unwrap().len(), 1);
    assert_eq!(first["submissions"][0]["accepted"], false);
    assert_eq!(first["page"]["next_offset"], 1);
    let second = f.call(&["history", "--limit", "1", "--offset", "1"]);
    assert_eq!(second["submissions"][0]["accepted"], true);
    assert_eq!(second["page"]["next_offset"], Value::Null);
}

#[test]
fn cli_known_reply_fields_are_filled_from_the_task() {
    let f = Fixture::new();
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    let full = f.extraction(false);
    let mut short = full.clone();
    for key in ["packet", "document"] {
        short.as_object_mut().unwrap().remove(key);
    }
    let preview = f.call(&["validate-reply", "--task", id, "--json", &short.to_string()]);
    assert_eq!(preview["valid"], true);
    // A supplied fingerprint is still checked; only absence is filled.
    let mut stale = short.clone();
    stale["packet"] = json!("stale");
    let output = f.command(&["validate-reply", "--task", id, "--json", &stale.to_string()]);
    assert!(!output.status.success());
    // Work fields are never defaulted.
    let mut missing = short.clone();
    missing.as_object_mut().unwrap().remove("items");
    let output = f.command(&[
        "validate-reply",
        "--task",
        id,
        "--json",
        &missing.to_string(),
    ]);
    assert!(!output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["error"]["code"], "reply_validation_failed");
    assert!(
        response["error"]["diagnostics"]
            .to_string()
            .contains("\\\"items\\\" is a required property"),
        "{response}"
    );
    // The stored reply is the completed one, so later stages see the fingerprint.
    f.call(&["submit", "--task", id, "--json", &short.to_string()]);
    let stored = f.object(&f.state()["submissions"][0]["reply"]);
    assert_eq!(stored, f.internal(full));
    // The review stage fills packet, document and its sheet/scope selectors too.
    let review = f.state()["tasks"][0].clone();
    assert_eq!(review["stage"], "review");
    let full_review = f.review(&review, json!([]));
    let mut short_review = full_review.clone();
    for key in ["packet", "document", "sheet", "scope"] {
        short_review.as_object_mut().unwrap().remove(key);
    }
    f.call(&[
        "submit",
        "--task",
        review["id"].as_str().unwrap(),
        "--json",
        &short_review.to_string(),
    ]);
    let stored = f.object(&f.state()["submissions"][1]["reply"]);
    assert_eq!(stored, f.internal(full_review));
}

/// Two documents (`doc`, `other`) with the same two cells each, both extracted.
/// `assumed` puts an assumed condition on item `a` of every document so the
/// first wave is a repair task per document.
fn two_documents(run_id: &str, assumed: bool, extra: &[&str]) -> Fixture {
    let mut f = Fixture::new();
    let input_path = f.temp.path().join("input.json");
    let mut input = read(&input_path);
    input["revisions"]["other"] = json!("b".repeat(64));
    input["structure_requirements"]["other"] = json!([]);
    let extra_sources: Vec<_> = input["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| {
            let mut source = source.clone();
            source["document"] = json!("other");
            source["id"] = json!(hash(&encoded(&json!(["other", source["location"]]))));
            source
        })
        .collect();
    input["sources"]
        .as_array_mut()
        .unwrap()
        .extend(extra_sources);
    write(&input_path, &input);
    f.root = f.temp.path().join(format!(".arp/work/workflow/{run_id}"));
    let mut args = vec!["init", "--input", input_path.to_str().unwrap()];
    args.extend_from_slice(extra);
    f.call(&args);
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let doc = task["document"].as_str().unwrap();
        let mut reply = f.extraction(assumed);
        reply["document"] = json!(doc);
        for item in reply["items"].as_array_mut().unwrap() {
            item["subject"] = json!(format!("{doc} {}", item["key"].as_str().unwrap()));
        }
        reply["packet"] = f.object(&f.state()["packets"][doc])["packet"].clone();
        f.submit(&task, &reply);
    }
    f
}

#[test]
fn declined_repairs_stay_unresolved_until_their_items_change() {
    let f = two_documents("declined", true, &["--max-rounds", "8"]);
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| t["stage"] == "repair"));
    for task in &tasks {
        let scope = f.wire(f.object(&task["scope"]));
        let path = f.temp.path().join("repair.json");
        if task["document"] == "doc" {
            // Nothing changes: the reason travels with the declined finding.
            write(&path, &json!({"base":scope["base"],"changes":[]}));
            f.call(&[
                "submit",
                "--task",
                task["id"].as_str().unwrap(),
                "--reply",
                path.to_str().unwrap(),
                "--reason",
                "module not declared in this document",
            ]);
        } else {
            f.submit(
                task,
                &json!({"base":scope["base"],"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]}),
            );
        }
    }
    let state = f.state();
    // Partial progress used to drop the declined finding and reissue it next round.
    assert_eq!(state["repair_rounds"], json!({"other":1}));
    let unresolved = f.unresolved();
    let unresolved = unresolved.as_array().unwrap();
    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0]["code"], "assumed_condition");
    assert_eq!(unresolved[0]["document"], "doc");
    assert_eq!(unresolved[0]["item"], "doc/a");
    assert_eq!(
        unresolved[0]["reason"],
        "module not declared in this document"
    );
    assert!(unresolved[0]["fingerprints"]["doc/a"].is_string());
    let status = f.call(&["status"]);
    assert_eq!(status["concerns"].as_array().unwrap().len(), 1);
    assert_eq!(status["concerns"][0]["status"], "needs_decision");
    assert_eq!(status["rounds_remaining"], 7);
    let file = read(&f.root.join("unresolved.json"));
    assert_eq!(file["unresolved"][0]["item"], "doc/a");
    // The open diagnostic is deferred instead of becoming a repair task again.
    let tasks = state["tasks"].as_array().unwrap().clone();
    assert!(tasks.iter().all(|t| t["stage"] != "repair"));
    assert_eq!(state["escalation"]["reason"], "unrepairable");
    let declined: Vec<_> = state["deferred"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["declined"] == true)
        .collect();
    assert_eq!(declined.len(), 1);
    assert_eq!(declined[0]["code"], "assumed_condition");
    assert_eq!(declined[0]["repair"]["action"], "manual_triage");
    // Reviewers of that document see the declined record with its reason.
    let review = tasks
        .iter()
        .find(|t| t["document"] == "doc")
        .expect("document review");
    let context = f.object(&review["context"]);
    assert_eq!(
        context["escalation"]["concerns"][0]["reasons"][0],
        "module not declared in this document"
    );
    assert!(
        context["escalation"]["guidance"]
            .as_str()
            .unwrap()
            .contains("folded")
    );
    let other = tasks.iter().find(|t| t["document"] == "other").unwrap();
    assert_eq!(
        f.object(&other["context"])["escalation"]["concerns"],
        json!([])
    );
    // A different finding on the same item is still repaired; once the item
    // changes, the declined record is void and the diagnostic is reissued.
    for task in tasks {
        let findings = if task["document"] == "doc" {
            json!([{"message":"clarify name","items":["doc/a"],"action":"field_repair"}])
        } else {
            json!([])
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let task = f.state()["tasks"][0].clone();
    assert_eq!(task["stage"], "repair");
    let scope = f.wire(f.object(&task["scope"]));
    assert_eq!(scope["findings"].as_array().unwrap().len(), 1);
    assert_eq!(scope["findings"][0]["code"], "review_finding");
    f.submit(
        &task,
        &json!({"base":scope["base"],"changes":[{"key":"a","set":{"name":"Clarified"}}]}),
    );
    let state = f.state();
    assert_eq!(f.unresolved(), json!([]));
    assert!(!f.root.join("unresolved.json").exists());
    let task = &state["tasks"][0];
    assert_eq!(task["stage"], "repair");
    assert_eq!(task["document"], "doc");
    assert_eq!(
        f.object(&task["scope"])["findings"][0]["code"],
        "assumed_condition"
    );
}

#[test]
fn declined_repairs_end_in_a_draft_that_lists_them() {
    let f = two_documents("declined-draft", true, &[]);
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let scope = f.wire(f.object(&task["scope"]));
        let path = f.temp.path().join("repair.json");
        let reply = if task["document"] == "doc" {
            json!({"base":scope["base"],"changes":[]})
        } else {
            json!({"base":scope["base"],"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]})
        };
        write(&path, &reply);
        f.call(&[
            "submit",
            "--task",
            task["id"].as_str().unwrap(),
            "--reply",
            path.to_str().unwrap(),
            "--reason",
            "cannot be fixed faithfully",
        ]);
    }
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        f.submit(&task, &f.review(&task, json!([])));
    }
    let state = f.state();
    assert_eq!(state["status"], "needs_decision");
    assert_eq!(f.unresolved().as_array().unwrap().len(), 1);
    let open = read(&f.root.join("draft/open-issues.json"));
    assert_eq!(
        open["concerns"][0]["reasons"][0],
        "cannot be fixed faithfully"
    );
    assert_eq!(open["reviewed"], true);
    // A corrected extraction clears the declined records with the escalation.
    let corrected = f.temp.path().join("corrected.json");
    let mut reply = f.extraction(false);
    for item in reply["items"].as_array_mut().unwrap() {
        item["subject"] = json!(format!("doc {}", item["key"].as_str().unwrap()));
    }
    write(&corrected, &reply);
    f.call(&["update", "--reply", corrected.to_str().unwrap()]);
    let state = f.state();
    assert!(state.get("unresolved").is_none());
    assert!(!f.root.join("unresolved.json").exists());
}

#[test]
fn cross_document_findings_are_restructured_not_field_repaired() {
    let f = two_documents("cross-document", false, &[]);
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 3);
    for task in &tasks {
        let findings = if task["stage"] == "global-review" {
            json!([{"message":"Cover items use synonymous modules across documents; unify them","items":["doc/b","other/b"],"action":"field_repair"}])
        } else {
            json!([])
        };
        f.submit(task, &f.review(task, findings));
    }
    let state = f.state();
    // A field repair cannot declare a module or edit another document, so the
    // finding is not split into per-document repair tasks that can only decline.
    let task = &state["tasks"][0];
    assert_eq!(state["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(task["stage"], "restructure");
    assert_eq!(
        task["bases"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        vec!["doc", "other"]
    );
    let context = f.object(&task["context"]);
    assert_eq!(context["findings"][0]["code"], "cross_document_finding");
    assert_eq!(
        context["findings"][0]["repair"]["action"],
        "scoped_restructure"
    );
    assert_eq!(
        context["findings"][0]["finding"]["items"],
        json!(["doc/b", "other/b"])
    );
    assert_eq!(state["deferred"][0]["code"], "cross_document_finding");
    let mut replacements = Vec::new();
    for doc in ["doc", "other"] {
        let mut reply = f.object(&state["replies"][doc]);
        reply["modules"]["meta"] = json!("Document metadata");
        reply["items"][1]["classification"]["module"] = json!("meta");
        replacements.push(reply);
    }
    f.submit(
        task,
        &json!({"bases":task["bases"],"replacements":replacements,"mapping":[]}),
    );
    let state = f.state();
    assert_eq!(state["findings"], json!([]));
    assert_eq!(state["round"], 1);
    assert!(
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["stage"] == "review" || t["stage"] == "global-review")
    );
    for doc in ["doc", "other"] {
        assert_eq!(
            f.object(&state["replies"][doc])["items"][1]["classification"]["module"],
            "meta"
        );
    }
}

#[test]
fn open_findings_survive_repairs_and_unchanged_packets_are_not_reviewed_again() {
    let f = two_documents("open-findings", false, &[]);
    let inspection = json!({"message":"Org chart lines are shapes; check the original","items":["doc/a"],"action":"original_inspection"});
    for task in f.state()["tasks"].as_array().unwrap().clone() {
        let findings = match task["document"].as_str() {
            Some("doc") => json!([inspection]),
            Some("other") => {
                json!([{"message":"clarify name","items":["other/a"],"action":"field_repair"}])
            }
            _ => json!([]),
        };
        f.submit(&task, &f.review(&task, findings));
    }
    let state = f.state();
    let task = &state["tasks"][0];
    assert_eq!(task["stage"], "repair");
    assert_eq!(task["document"], "other");
    // The human-decision finding stays recorded while the other document is repaired.
    assert_eq!(state["findings"], json!([inspection]));
    let scope = f.wire(f.object(&task["scope"]));
    f.submit(
        task,
        &json!({"base":scope["base"],"changes":[{"key":"a","set":{"name":"Clarified"}}]}),
    );
    let state = f.state();
    assert_eq!(state["findings"], json!([inspection]));
    let tasks = state["tasks"].as_array().unwrap().clone();
    // doc's packet is unchanged and its only finding is still open: no new review
    // of it. The changed document and the global view are reviewed again.
    let documents: Vec<_> = tasks.iter().map(|t| t["document"].clone()).collect();
    assert_eq!(documents, vec![json!("other"), Value::Null]);
    let global = tasks
        .iter()
        .find(|t| t["stage"] == "global-review")
        .unwrap();
    let context = f.object(&global["context"]);
    assert_eq!(context["escalation"]["concerns"][0]["finding"], inspection);
    for task in &tasks {
        // Another reviewer words the same finding differently: it folds into
        // the existing record instead of voiding the escalation.
        let findings = if task["stage"] == "global-review" {
            json!([{"message":"The org chart connectors were not extracted","items":["doc/a"],"action":"original_inspection"}])
        } else {
            json!([])
        };
        f.submit(task, &f.review(task, findings));
    }
    let state = f.state();
    assert_eq!(state["findings"], json!([inspection]));
    assert_eq!(state["status"], "needs_decision");
    let open = read(&f.root.join("draft/open-issues.json"));
    assert_eq!(
        open["concerns"][0]["finding"]["action"],
        "original_inspection"
    );
}

#[test]
fn references_are_readable_context_and_never_evidence() {
    let mut f = Fixture::new();
    let refs = f.temp.path().join("refs");
    fs::create_dir_all(&refs).unwrap();
    let note = refs.join("adr-008.md");
    fs::write(&note, "# ADR-008\n\n単価は翌月に決める。\n").unwrap();
    let binary = refs.join("image.bin");
    fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
    f.root = f.temp.path().join(".arp/work/workflow/references");
    let input = f.temp.path().join("input.json");
    assert!(
        !f.command(&[
            "init",
            "--input",
            input.to_str().unwrap(),
            "--reference",
            binary.to_str().unwrap()
        ])
        .status
        .success()
    );
    f.call(&[
        "init",
        "--input",
        input.to_str().unwrap(),
        "--reference",
        note.to_str().unwrap(),
    ]);
    let task = f.state()["tasks"][0].clone();
    let id = task["id"].as_str().unwrap();
    assert_eq!(f.call(&["status"])["references"]["count"], json!(1));
    let inspect = f.call(&["inspect", "--task", id]);
    assert!(
        inspect["sections"]
            .as_array()
            .unwrap()
            .contains(&json!("/references"))
    );
    let references = f.call(&["read", "--task", id, "--pointer", "references"]);
    assert_eq!(references["entries"][0]["value"]["path"], "refs/adr-008.md");
    assert!(
        references["entries"][0]["value"]["text"]
            .as_str()
            .unwrap()
            .contains("翌月")
    );
    let instructions = f.call(&["read", "--task", id, "--pointer", "instructions"]);
    assert_eq!(instructions["page"]["complete"], true);
    let text = instructions["value"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            instructions["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["value"].as_str().unwrap())
                .collect::<String>()
        });
    assert!(text.contains("ref:<path>"));
    // A reference is not a source: citing it as evidence is rejected.
    let mut reply = f.extraction(false);
    reply["items"][0]["evidence"] = json!(["refs/adr-008.md"]);
    let output = f.command(&["validate-reply", "--task", id, "--json", &reply.to_string()]);
    assert!(!output.status.success());
    f.submit(&task, &f.extraction(false));
    // Review tasks carry the reference text in their context for any runner.
    let review = f.state()["tasks"][0].clone();
    let context = f.object(&review["context"]);
    assert_eq!(
        context["references"]["documents"][0]["path"],
        "refs/adr-008.md"
    );
    assert!(context["references"]["guidance"].is_string());
    f.call(&["compact"]);
    let read_back = f.call(&[
        "read",
        "--task",
        review["id"].as_str().unwrap(),
        "--pointer",
        "references",
    ]);
    assert_eq!(read_back["entries"][0]["value"]["path"], "refs/adr-008.md");
    // Replacing the references is an update like any other input change.
    let other = refs.join("oncall.txt");
    fs::write(&other, "夜間・休日は委託先が一次受け\n").unwrap();
    f.call(&["update", "--reference", other.to_str().unwrap()]);
    assert_eq!(f.call(&["status"])["references"]["count"], json!(1));
    assert!(
        !f.command(&["update", "--reference", other.to_str().unwrap()])
            .status
            .success()
    );
}

#[test]
fn partition_links_are_refused_by_the_schema_the_task_shows() {
    let mut f = Fixture::new();
    f.root = f.temp.path().join(".arp/work/workflow/partition-schema");
    f.call(&[
        "init",
        "--input",
        f.temp.path().join("input.json").to_str().unwrap(),
        "--extract-max-sources",
        "1",
    ]);
    let task = f.state()["tasks"][0].clone();
    let shown = f.call(&[
        "read",
        "--task",
        task["id"].as_str().unwrap(),
        "--pointer",
        "/reply_schema",
    ]);
    let related =
        |shown: &Value| shown["value"]["$defs"]["classification"]["properties"]["related"].clone();
    assert_eq!(related(&shown)["maxItems"], 0, "{shown}");
    // A whole document may give its local links, and its schema says so.
    let whole = Fixture::new();
    let task = whole.state()["tasks"][0].clone();
    let shown = whole.call(&[
        "read",
        "--task",
        task["id"].as_str().unwrap(),
        "--pointer",
        "/reply_schema",
    ]);
    assert!(related(&shown).is_object(), "{shown}");
    assert!(related(&shown).get("maxItems").is_none(), "{shown}");
    let task = f.state()["tasks"][0].clone();
    let mut reply = f.extraction(false);
    reply["packet"] = f.wire(f.object(&task["packet"]))["packet"].clone();
    reply["items"] = json!([reply["items"][0]]);
    reply["items"][0]["classification"]["related"] = json!(["a"]);
    let path = f.temp.path().join("linked.json");
    write(&path, &reply);
    let output = f.command(&[
        "submit",
        "--task",
        task["id"].as_str().unwrap(),
        "--reply",
        path.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        response["error"]["code"], "reply_validation_failed",
        "{response}"
    );
    assert!(
        response["error"]["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["path"] == "/items/0/classification/related"),
        "{response}"
    );
}

#[test]
fn update_keeps_completed_reviews_with_only_improvements() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    let review = tasks.iter().find(|t| t["stage"] == "review").unwrap();
    assert!(tasks.iter().any(|t| t["stage"] == "global-review"));
    f.submit(
        review,
        &f.review(
            review,
            json!([{"message":"Optional finer naming; reconsider for independent references", "items":["doc/a"], "action":"improvement"}]),
        ),
    );
    // The update interrupts the batch before the global review is submitted.
    let refs = f.temp.path().join("refs");
    fs::create_dir_all(&refs).unwrap();
    let reference = refs.join("note.md");
    fs::write(&reference, "補足\n").unwrap();
    f.call(&["update", "--reference", reference.to_str().unwrap()]);
    let state = f.state();
    let stages: Vec<_> = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["stage"].clone())
        .collect();
    assert_eq!(stages, [json!("global-review")], "{state}");
}

#[test]
fn improvements_complete_without_repairs_but_require_source_coverage() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    let tasks = f.state()["tasks"].as_array().unwrap().clone();
    for task in &tasks {
        let mut reply = f.review(task, json!([{"message":"Optional finer naming; reconsider for independent references", "items":["doc/a"], "action":"improvement"}]));
        if task["stage"] == "review" {
            let complete = reply.clone();
            reply["audits"] = json!([]);
            assert!(
                !f.command(&[
                    "validate-reply",
                    "--task",
                    task["id"].as_str().unwrap(),
                    "--json",
                    &reply.to_string()
                ])
                .status
                .success()
            );
            reply = complete;
        }
        f.submit(task, &reply);
    }
    let state = f.state();
    assert_eq!(state["status"], "complete");
    assert_eq!(state["round"], 0);
    let improvements = f.object(&state["exports"]["improvements.json"]);
    assert_eq!(improvements["findings"].as_array().unwrap().len(), 1);
    let model = f.object(&state["exports"]["model.json"]);
    assert!(
        model["review"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["action"] == "improvement")
    );
}

#[test]
fn default_budget_confirms_two_repairs_then_emits_remaining_findings() {
    let f = Fixture::new();
    f.submit(&f.state()["tasks"][0], &f.extraction(false));
    for wave in 0..=2 {
        let tasks = f.state()["tasks"].as_array().unwrap().clone();
        assert!(
            tasks
                .iter()
                .all(|t| t["stage"] == "review" || t["stage"] == "global-review")
        );
        for task in tasks {
            let findings = if task["stage"] == "review" {
                json!([{"message":format!("Incorrect meaning at revision {wave}"), "items":["doc/a"], "action":"field_repair"}])
            } else if wave == 0 {
                json!([{"message":"Optional separate references; defer until independent maintenance is needed", "items":["doc/b"], "action":"improvement"}])
            } else {
                json!([])
            };
            f.submit(&task, &f.review(&task, findings));
        }
        if wave < 2 {
            let task = f.state()["tasks"][0].clone();
            assert_eq!(task["stage"], "repair");
            let scope = f.wire(f.object(&task["scope"]));
            f.submit(&task, &json!({"base":scope["base"],"changes":[{"key":"a","set":{"name":format!("Revision {wave}")}}]}));
        }
    }
    let state = f.state();
    assert_eq!(state["round"], 2);
    assert_eq!(state["status"], "needs_decision");
    assert!(state["tasks"].as_array().unwrap().is_empty());
    let open = read(&f.root.join("draft/open-issues.json"));
    assert_eq!(open["reason"], "round_limit");
    assert!(
        open["concerns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["status"] == "improvement")
    );
    assert!(
        open["concerns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["finding"]["message"] == "Incorrect meaning at revision 2")
    );
    f.call(&["advance"]);
    assert_eq!(f.state(), state);
}
