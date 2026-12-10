//! Scripted agents use only public CLI responses; no workflow state/object reads.
use arp4_cli::data::{encoded, hash};
use serde_json::{Value, json};
use std::{cell::Cell, fs, path::Path, process::Command};

struct Agent<'a> {
    root: &'a Path,
    /// Whether a read was paged and a preview checked to leave the run as it
    /// was. Each check starts the CLI several times, so an agent makes it once.
    paged: Cell<bool>,
    previewed: Cell<bool>,
}

impl<'a> Agent<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            paged: Cell::new(false),
            previewed: Cell::new(false),
        }
    }
    fn invoke(&self, args: &[&str], success: bool) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
            .env("PATH", "")
            .current_dir(self.root)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{args:?}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn workflow(&self, args: &[&str], success: bool) -> Value {
        let mut command = vec!["spec", "workflow"];
        command.extend_from_slice(args);
        self.invoke(&command, success)
    }

    fn call(&self, args: &[&str]) -> Value {
        self.workflow(args, true)
    }

    fn next(&self, stage: &str) -> String {
        let next = self.call(&["next"])["next"].clone();
        assert_eq!(next["stage"], stage, "{next}");
        let task = next["task_ref"].as_str().unwrap();
        let inspect = self.call(&["inspect", "--task", task]);
        assert_eq!(inspect["stage"], stage);
        assert_eq!(inspect["state"], "pending");
        task.to_owned()
    }

    fn read(&self, task: &str) -> Vec<Value> {
        let mut entries = Vec::new();
        let mut offset = 0;
        // Force pagination even for this small fixture on the first read; later
        // reads take the default page. Bound a broken cursor loop.
        let paged = !self.paged.replace(true);
        let limit = if paged { "2" } else { "20" };
        for _ in 0..64 {
            let page = self.call(&[
                "read",
                "--task",
                task,
                "--limit",
                limit,
                "--offset",
                &offset.to_string(),
            ]);
            assert_eq!(page["task_ref"], task);
            entries.extend(page["entries"].as_array().unwrap().iter().cloned());
            match page["page"]["next_offset"].as_u64() {
                Some(next) => {
                    assert!(next > offset);
                    offset = next;
                }
                None => {
                    assert!(
                        !paged || offset > 0,
                        "fixture must exercise page continuation"
                    );
                    return entries;
                }
            }
        }
        panic!("read did not terminate");
    }

    fn submit(&self, task: &str, reply: &Value) {
        let reply = reply.to_string();
        let validate = || {
            assert_eq!(
                self.call(&["validate-reply", "--task", task, "--json", &reply])["valid"],
                true
            );
        };
        if self.previewed.replace(true) {
            validate();
        } else {
            let before = self.call(&["status"]);
            let history = self.call(&["history"]);
            validate();
            assert_eq!(self.call(&["status"]), before);
            assert_eq!(self.call(&["history"]), history);
        }
        self.call(&[
            "submit",
            "--task",
            task,
            "--json",
            &reply,
            "--origin",
            "interactive-agent",
            "--actor",
            "scripted-agent",
            "--reason",
            "fixed scenario response",
        ]);
    }

    fn reviews(&self) {
        for stage in ["review", "global-review"] {
            let task = self.next(stage);
            let entries = self.read(&task);
            let packet = section(&entries, "/packet");
            let mut reply = section(&entries, "/reply_template").clone();
            if stage == "review" {
                let columns = packet["sources"]["columns"].as_array().unwrap();
                let source_column = columns.iter().position(|v| v == "ref").unwrap();
                let sources: Vec<_> = packet["sources"]["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| row[source_column].clone())
                    .collect();
                assert!(!sources.is_empty());
                reply["audits"] = json!([{"sources":sources,"rationale":"Fixed fixture: A enabled is fully represented."}]);
            }
            self.submit(&task, &reply);
        }
        assert!(self.call(&["next"])["next"].is_null());
    }

    // A wave is checked as a set before any reply can change the next tasks.
    // Include the global review explicitly, so missing or redundant work fails.
    fn review_wave(&self, expected: &[(&str, &str)], finding_sheet: Option<&str>) {
        let status = self.call(&["status"]);
        let tasks = status["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), expected.len(), "{status}");
        let mut actual = Vec::new();
        let mut replies = Vec::new();
        for task in tasks {
            let id = task["task_ref"].as_str().unwrap();
            assert!(task["stage"] == "review" || task["stage"] == "global-review");
            let entries = self.read(id);
            let packet = section(&entries, "/packet");
            let document = packet["document"].as_str().unwrap_or("*").to_owned();
            let sheet = packet["sheet"].as_str().unwrap_or("*").to_owned();
            actual.push((document, sheet.clone()));
            let mut reply = section(&entries, "/reply_template").clone();
            if task["stage"] == "review" {
                let sources = &packet["sources"];
                let column = sources["columns"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .position(|v| v == "ref")
                    .unwrap();
                let refs: Vec<_> = sources["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|row| row[column].clone())
                    .collect();
                assert!(!refs.is_empty());
                reply["audits"] = json!([{"sources":refs,"rationale":"Scripted reviewer checked all fixture claims and sources."}]);
            }
            if finding_sheet == Some(sheet.as_str()) {
                reply["findings"] = json!([{"message":"Clarify A's display name","items":["doc/a"],"action":"field_repair"}]);
            }
            replies.push((id.to_owned(), reply));
        }
        actual.sort();
        let mut expected: Vec<_> = expected
            .iter()
            .map(|(d, s)| (d.to_string(), s.to_string()))
            .collect();
        expected.sort();
        assert_eq!(actual, expected);
        for (task, reply) in replies {
            self.submit(&task, &reply);
        }
    }

    fn reject_preview(&self, task: &str, reply: &Value) {
        let status = self.call(&["status"]);
        let history = self.call(&["history"]);
        let result = self.workflow(
            &[
                "validate-reply",
                "--task",
                task,
                "--json",
                &reply.to_string(),
            ],
            false,
        );
        assert!(!result["error"].is_null(), "{result}");
        assert_eq!(self.call(&["status"]), status);
        assert_eq!(self.call(&["history"]), history);
    }

    fn output(&self) -> Value {
        serde_json::from_slice(&fs::read(self.root.join(".arp/cache/output/model.json")).unwrap())
            .unwrap()
    }

    fn assert_history(&self, accepted: usize, rejected: usize) {
        let history = self.call(&["history"]);
        let submissions = history["submissions"].as_array().unwrap();
        assert_eq!(submissions.len(), accepted + rejected);
        assert_eq!(
            submissions.iter().filter(|s| s["accepted"] == true).count(),
            accepted
        );
        assert_eq!(self.call(&["status"])["runs"], 0);
    }
}

fn section<'a>(entries: &'a [Value], pointer: &str) -> &'a Value {
    entries
        .iter()
        .find(|entry| entry["pointer"] == pointer)
        .unwrap_or_else(|| panic!("missing section {pointer}"))
        .get("value")
        .unwrap()
}

fn project() -> tempfile::TempDir {
    project_with_input(&scenario_input(&[("doc", "A", "A enabled")]))
}

fn scenario_input(rows: &[(&str, &str, &str)]) -> Value {
    let mut revisions = serde_json::Map::new();
    let sources: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(index, (document, sheet, text))| {
            revisions.insert(document.to_string(), json!("a".repeat(64)));
            let location = format!("/sheets/{index}/cells/0/value");
            json!({"id":hash(&encoded(&json!([document,location]))),"document":document,
            "location":location,"text":text,"context":{"sheet":sheet,"row":1,
            "column":1,"cell":"A1","number_format":"General"}})
        })
        .collect();
    let requirements: serde_json::Map<String, Value> =
        revisions.keys().map(|d| (d.clone(), json!([]))).collect();
    json!({"schema_version":1,"structure_requirements":requirements,"revisions":revisions,"sources":sources,"warnings":[]})
}

fn project_with_input(input: &Value) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let agent = Agent::new(temp.path());
    agent.invoke(&["documents", "init"], true);
    // This scripted agent parses machine-readable JSON views.
    let config_path = (agent.root).join(".arp/config.yml");
    let mut config = arp4_cli::data::read(&config_path, None).unwrap();
    config["agent_read_format"] = json!("json");
    arp4_cli::data::write(&config_path, &config).unwrap();
    fs::write(temp.path().join("input.json"), encoded(input)).unwrap();
    agent.call(&[
        "init",
        "--input",
        "input.json",
        "--review-granularity",
        "sheet",
    ]);
    temp
}

// Only the fixed fixture vocabulary is interpreted; this is not an extractor.
fn state_claims(entries: &[Value], category: &str, defer_links: bool) -> Value {
    let packet = section(entries, "/packet");
    let columns = packet["sources"]["columns"].as_array().unwrap();
    let text_column = columns.iter().position(|v| v == "text").unwrap();
    let ref_column = columns.iter().position(|v| v == "ref").unwrap();
    let items: Vec<_> = packet["sources"]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            let text = row[text_column].as_str().unwrap();
            let (subject, value) = match text {
                "A enabled" => ("A", "enabled"),
                "B enabled" => ("B", "enabled"),
                "A disabled" => ("A", "disabled"),
                "Service available" => ("Service", "available"),
                "Endpoint enabled" => ("Endpoint", "enabled"),
                _ => panic!("unexpected scenario source: {text}"),
            };
            let mut item = json!({"key":subject.to_lowercase(),"name":format!("{subject} state"),
            "section":"process","subject":subject,"property":"state",
            "condition":{"basis":"unspecified"},"value":{"kind":"text","text":value},
            "evidence":[row[ref_column]],"classification":{"category":category,"module":"app"}});
            if !defer_links {
                item["classification"]["requirements"] = json!([]);
                item["classification"]["related"] = json!([]);
            }
            item
        })
        .collect();
    let mut reply = section(entries, "/reply_template").clone();
    reply["modules"] = json!({"app":"Application"});
    reply["items"] = json!(items);
    reply
}

fn extraction(entries: &[Value]) -> Value {
    let packet = section(entries, "/packet");
    assert_eq!(packet["sources"]["rows"][0][4], "A enabled");
    let mut reply = section(entries, "/reply_template").clone();
    reply["modules"] = json!({"app":"Application"});
    reply["items"] = json!([{"key":"a","name":"A state","section":"process",
        "subject":"A","property":"state","condition":{"basis":"unspecified"},
        "value":{"kind":"text","text":"enabled"},"evidence":["s1"],
        "classification":{"category":"specification","module":"app","requirements":[],"related":[]}}]);
    reply
}

#[test]
fn public_cli_completes_after_agent_restart_without_repeating_extraction() {
    let temp = project();
    {
        let agent = Agent::new(temp.path());
        let task = agent.next("extract");
        agent.submit(&task, &extraction(&agent.read(&task)));
        assert_ne!(agent.call(&["status"])["status"], "complete");
        assert!(!temp.path().join(".arp/cache/output/design.md").exists());
    }
    // New agent retains only the repository path, no task IDs or replies.
    let resumed = Agent::new(temp.path());
    resumed.reviews();
    assert_eq!(resumed.call(&["status"])["status"], "complete");
    resumed.assert_history(3, 0);
    let path = temp.path().join(".arp/cache/output/design.md");
    let design = fs::read(&path).unwrap();
    assert!(String::from_utf8_lossy(&design).contains("A state"));
    resumed.call(&["advance"]);
    resumed.call(&["export"]);
    assert_eq!(fs::read(path).unwrap(), design);
    resumed.assert_history(3, 0);
}

#[test]
fn public_cli_repairs_rejected_draft_and_rejects_stale_revision() {
    let temp = project();
    let agent = Agent::new(temp.path());
    let task = agent.next("extract");
    let mut bad = extraction(&agent.read(&task));
    bad["items"][0]["section"] = json!("invalid");
    bad["items"][0]["extra"] = json!(true);
    let error = agent.workflow(
        &["submit", "--task", &task, "--json", &bad.to_string()],
        false,
    );
    assert_eq!(error["error"]["code"], "reply_validation_failed");
    assert_eq!(agent.next("extract"), task);
    let entries = agent.read(&task);
    let revision = section(&entries, "/draft")["revision"].clone();
    assert!(revision.is_string());
    let patch = json!({"draft":revision,"set":{"/items/0/section":"process"}});
    agent.workflow(
        &["submit", "--task", &task, "--json", &patch.to_string()],
        false,
    );
    let entries = agent.read(&task);
    let current = section(&entries, "/draft")["revision"].clone();
    assert_ne!(current, revision);
    assert_eq!(
        section(&entries, "/previous_reply")["items"][0]["name"],
        "A state"
    );
    let status = agent.call(&["status"]);
    let history = agent.call(&["history"]);
    let stale = agent.workflow(
        &["submit", "--task", &task, "--json", &patch.to_string()],
        false,
    );
    assert_eq!(stale["error"]["code"], "draft_conflict");
    assert_eq!(agent.call(&["status"]), status);
    assert_eq!(agent.call(&["history"]), history);
    assert_eq!(section(&agent.read(&task), "/draft")["revision"], current);
    agent.submit(&task, &json!({"draft":current,"remove":["/items/0/extra"]}));
    agent.reviews();
    assert_eq!(agent.call(&["status"])["status"], "complete");
    agent.assert_history(3, 2);
}

#[test]
fn public_cli_unresolved_repair_stops_without_publishing() {
    let temp = project();
    let agent = Agent::new(temp.path());
    let task = agent.next("extract");
    let mut reply = extraction(&agent.read(&task));
    reply["items"][0]["condition"] =
        json!({"basis":"assumed","text":"inferred","reason":"fixture ambiguity"});
    agent.submit(&task, &reply);
    let task = agent.next("repair");
    let entries = agent.read(&task);
    agent.submit(&task, section(&entries, "/reply_template"));
    agent.reviews();
    let status = agent.call(&["status"]);
    assert_eq!(status["status"], "needs_decision");
    assert_eq!(status["concerns"].as_array().unwrap().len(), 1);
    assert_eq!(status["concerns"][0]["status"], "needs_decision");
    assert!(!status["next_actions"].as_array().unwrap().is_empty());
    assert!(!temp.path().join(".arp/cache/output/design.md").exists());
    agent.assert_history(4, 0);
    agent.call(&["advance"]);
    assert!(agent.call(&["next"])["next"].is_null());
    assert_eq!(agent.call(&["status"])["status"], "needs_decision");
    agent.assert_history(4, 0);

    // Resolve the original ambiguity through the supported accepted-reply update.
    // The previous review is no longer sufficient to authorize publication.
    reply["items"][0]["condition"] = json!({"basis":"unspecified"});
    fs::write(temp.path().join("resolved.json"), encoded(&reply)).unwrap();
    agent.call(&["update", "--reply", "resolved.json"]);
    assert!(!temp.path().join(".arp/cache/output/design.md").exists());
    agent.review_wave(&[("doc", "A"), ("*", "*")], None);
    assert_eq!(agent.call(&["status"])["status"], "complete");
    assert!(agent.call(&["status"]).get("concerns").is_none());
    assert!(temp.path().join(".arp/cache/output/design.md").exists());
}

#[test]
fn public_cli_multiple_documents_link_only_after_all_extractions_and_recover_bad_links() {
    multiple_documents_link("requirements", "design");
}

/// Document IDs are paths of the originals, so qualified item IDs hold more than one `/`.
#[test]
fn public_cli_links_documents_whose_ids_are_nested_paths() {
    multiple_documents_link("要件/業務 要件.md", "設計/api/基本設計.xlsx");
}

fn multiple_documents_link(requirements: &str, design: &str) {
    let service = format!("{requirements}/service");
    let endpoint = format!("{design}/endpoint");
    let missing = format!("{requirements}/missing");
    let input = scenario_input(&[
        (requirements, "Needs", "Service available"),
        (design, "API", "Endpoint enabled"),
    ]);
    let temp = project_with_input(&input);
    let agent = Agent::new(temp.path());
    let initial = agent.call(&["status"]);
    let tasks = initial["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| t["stage"] == "extract"));
    // Finish the specification first, even though its requirement is not yet known.
    let design_task = tasks.iter().find(|t| t["document"] == design).unwrap();
    let id = design_task["task_ref"].as_str().unwrap();
    agent.submit(id, &state_claims(&agent.read(id), "specification", true));
    let waiting = agent.call(&["status"]);
    assert!(
        waiting["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["stage"] == "extract")
    );
    assert!(!temp.path().join(".arp/cache/output/design.md").exists());

    let resumed = Agent::new(temp.path());
    let id = resumed.next("extract");
    let entries = resumed.read(&id);
    assert_eq!(section(&entries, "/packet")["document"], requirements);
    resumed.submit(&id, &state_claims(&entries, "requirement", true));
    let id = resumed.next("link");
    let entries = resumed.read(&id);
    // Pending items are in qualified ID order.
    assert_eq!(
        section(&entries, "/packet")["pending"],
        json!(std::collections::BTreeSet::from([&endpoint, &service]))
    );
    let mut links = section(&entries, "/reply_template").clone();
    links["links"] = json!([
        {"item":endpoint,"requirements":[service],"related":[]},
        {"item":service,"requirements":[],"related":[]}
    ]);
    // Missing entries, invented targets, and self-links cannot advance the workflow.
    for invalid in [
        {
            let mut v = links.clone();
            v["links"].as_array_mut().unwrap().pop();
            v
        },
        {
            let mut v = links.clone();
            v["links"][0]["requirements"] = json!([missing]);
            v
        },
        {
            let mut v = links.clone();
            v["links"][0]["requirements"] = json!([endpoint]);
            v
        },
    ] {
        resumed.reject_preview(&id, &invalid);
        assert_eq!(resumed.next("link"), id);
    }
    let mut bad = links.clone();
    bad["links"][0]["requirements"] = json!([missing]);
    let rejected = resumed.workflow(
        &["submit", "--task", &id, "--json", &bad.to_string()],
        false,
    );
    assert_eq!(rejected["error"]["code"], "validation_or_provider_failure");
    assert_eq!(resumed.next("link"), id);
    assert!(!temp.path().join(".arp/cache/output/design.md").exists());
    resumed.submit(&id, &links);
    resumed.review_wave(
        &[(design, "API"), (requirements, "Needs"), ("*", "*")],
        None,
    );
    assert_eq!(resumed.call(&["status"])["status"], "complete");
    assert!(resumed.call(&["next"])["next"].is_null());
    resumed.assert_history(6, 1);

    // Verify the published relationship after persistent IDs have been assigned.
    let model = resumed.output();
    let items = model["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let requirement = items.iter().find(|i| i["subject"] == "Service").unwrap();
    let specification = items.iter().find(|i| i["subject"] == "Endpoint").unwrap();
    assert_eq!(specification["requirements"], json!([requirement["id"]]));
    assert_eq!(requirement["kind"], "requirement");
}

#[test]
fn public_cli_review_repair_then_source_update_reuses_only_unaffected_work() {
    let mut input = scenario_input(&[("doc", "A", "A enabled"), ("doc", "B", "B enabled")]);
    let temp = project_with_input(&input);
    let agent = Agent::new(temp.path());
    let id = agent.next("extract");
    agent.submit(&id, &state_claims(&agent.read(&id), "specification", false));
    agent.review_wave(&[("doc", "A"), ("doc", "B"), ("*", "*")], Some("A"));
    let id = agent.next("repair");
    let entries = agent.read(&id);
    assert_eq!(section(&entries, "/scope")["allowed_keys"], json!(["a"]));
    let mut repair = section(&entries, "/reply_template").clone();
    repair["changes"] = json!([{"key":"b","set":{"name":"Unauthorized B change"}}]);
    agent.reject_preview(&id, &repair);
    assert_eq!(agent.next("repair"), id);
    repair["changes"] = json!([{"key":"a","set":{"name":"Alpha state"}}]);
    agent.submit(&id, &repair);
    assert!(!temp.path().join(".arp/cache/output/design.md").exists());
    // A and the global review change; B's accepted review must be reused.
    let pending = agent.call(&["status"]);
    let tasks = pending["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    let stale_task = agent.next("review");
    let stale_entries = agent.read(&stale_task);
    assert_eq!(section(&stale_entries, "/packet")["sheet"], "A");
    assert!(tasks.iter().any(|task| task["stage"] == "global-review"));
    let mut stale_reply = section(&stale_entries, "/reply_template").clone();
    stale_reply["audits"] =
        json!([{"sources":["s1"],"rationale":"A enabled was reviewed before the source changed."}]);
    assert_eq!(
        agent.call(&[
            "validate-reply",
            "--task",
            &stale_task,
            "--json",
            &stale_reply.to_string()
        ])["valid"],
        true
    );
    agent.assert_history(5, 0);
    let design_path = temp.path().join(".arp/cache/output/design.md");

    // A new input revision invalidates A only. No partial candidate is published.
    input["sources"][0]["text"] = json!("A disabled");
    input["revisions"]["doc"] = json!("b".repeat(64));
    fs::write(temp.path().join("updated-input.json"), encoded(&input)).unwrap();
    agent.call(&["update", "--input", "updated-input.json"]);
    assert!(!design_path.exists());
    agent.reject_preview(&stale_task, &stale_reply);
    let resumed = Agent::new(temp.path());
    let id = resumed.next("extract");
    let entries = resumed.read(&id);
    let packet = section(&entries, "/packet");
    assert_eq!(packet["scope"]["sources"], json!(["s1"]));
    assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 1);
    let reply = state_claims(&entries, "specification", true);
    assert_eq!(reply["items"][0]["value"]["text"], "disabled");
    resumed.submit(&id, &reply);
    let id = resumed.next("link");
    let entries = resumed.read(&id);
    assert_eq!(section(&entries, "/packet")["pending"], json!(["doc/a"]));
    let mut links = section(&entries, "/reply_template").clone();
    links["links"] = json!([{"item":"doc/a","requirements":[],"related":[]}]);
    resumed.submit(&id, &links);
    assert!(!design_path.exists());
    resumed.review_wave(&[("doc", "A"), ("*", "*")], None);
    assert_eq!(resumed.call(&["status"])["status"], "complete");
    resumed.assert_history(9, 0);
    let updated = resumed.output();
    let items = updated["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let b = items.iter().find(|item| item["subject"] == "B").unwrap();
    assert_eq!(b["name"], "B state");
    assert_eq!(b["value"], json!({"kind":"text","text":"enabled"}));
    assert_eq!(b["evidence"][0]["source"], input["sources"][1]["id"]);
    let a = items.iter().find(|item| item["subject"] == "A").unwrap();
    assert_eq!(a["value"]["text"], "disabled");
    let published = fs::read(&design_path).unwrap();
    assert!(String::from_utf8_lossy(&published).contains("disabled"));
    let before = resumed.call(&["status"]);
    let refused = resumed.workflow(&["update", "--input", "updated-input.json"], false);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("immutable")
    );
    assert_eq!(resumed.call(&["status"]), before);
    assert_eq!(fs::read(&design_path).unwrap(), published);
    // A repeated advance/export cannot restart extraction or add submissions.
    resumed.call(&["advance"]);
    resumed.call(&["export"]);
    assert!(resumed.call(&["next"])["next"].is_null());
    assert_eq!(fs::read(&design_path).unwrap(), published);
    resumed.assert_history(9, 0);
}
