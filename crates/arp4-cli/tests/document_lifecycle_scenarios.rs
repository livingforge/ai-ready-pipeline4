//! Real documents and public CLI, with deterministic semantic judgments and no runner.
use crate::support::document_fixture;
use crate::support::export_confirmation;
use arp4_cli::data;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::Command,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn workbook(path: &Path, claims: &[&str]) {
    let rows: String = claims
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let row = i + 1;
            format!(
                r#"<row r="{row}"><c r="A{row}" t="inlineStr"><is><t>{text}</t></is></c></row>"#
            )
        })
        .collect();
    let sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
        ),
        (
            "xl/workbook.xml",
            r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="仕様" sheetId="1" r:id="r1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        ("xl/worksheets/sheet1.xml", sheet.as_str()),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    fs::write(path, zip.finish().unwrap().into_inner()).unwrap();
}

fn parts(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut zip = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut part = zip.by_index(i).unwrap();
            let name = part.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            part.read_to_end(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect()
}

struct Scenario {
    _temp: tempfile::TempDir,
    root: PathBuf,
}
impl Scenario {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let s = Self { _temp: temp, root };
        s.cli(&["documents", "init"], true);
        // This scripted agent parses machine-readable JSON views.
        let config_path = s.root.join(".arp/config.yml");
        let mut config = document_fixture::read(&config_path, None).unwrap();
        config["agent_read_format"] = json!("json");
        document_fixture::write(&config_path, &config).unwrap();
        fs::write(
            s.root.join("prompt.txt"),
            "Deterministic fixture judgment; no LLM.",
        )
        .unwrap();
        for (id, claims) in [
            ("requirements", vec!["Service available"]),
            ("design", vec!["Endpoint enabled", "Timeout enabled"]),
        ] {
            workbook(&s.root.join(format!("docs/{id}.xlsx")), &claims);
            let proposal = s.cli(&["documents", "import", &format!("{id}.xlsx")], true);
            s.adopt(proposal["document_id"].as_str().unwrap());
        }
        s.capture("input.json");
        s.generate();
        s.cli(
            &[
                "spec",
                "registry",
                "init",
                "--input",
                "input.json",
                "--model",
                ".arp/cache/output/model.json",
                "--catalog",
                ".arp/cache/output/catalog.json",
                "--project",
                "lifecycle",
            ],
            true,
        );
        s
    }
    fn cli(&self, args: &[&str], success: bool) -> Value {
        let _candidate = (args.starts_with(&["documents", "apply"]) && success)
            .then(|| export_confirmation::prepare(&self.root, args[2]));
        let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
            .current_dir(&self.root)
            .env("PATH", "")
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
    fn wf(&self, args: &[&str]) -> Value {
        self.cli(&[&["spec", "workflow"][..], args].concat(), true)
    }
    fn read(&self, name: &str) -> Value {
        document_fixture::read(&self.root.join(name), None).unwrap()
    }
    fn adopt(&self, id: &str) {
        self.cli(
            &[
                "documents",
                "record",
                id,
                "--model",
                "fixture",
                "--actor",
                "fixture",
                "--prompt",
                "prompt.txt",
            ],
            true,
        );
        self.cli(&["documents", "adopt", id], true);
    }
    fn capture(&self, out: &str) {
        self.cli(
            &[
                "spec",
                "capture",
                "--extraction",
                ".arp/documents/requirements.xlsx/extraction.json",
                ".arp/documents/design.xlsx/extraction.json",
                "--out",
                out,
            ],
            true,
        );
    }
    fn packet(&self, task: &str) -> Vec<Value> {
        let mut entries = Vec::new();
        let mut offset = 0;
        for _ in 0..64 {
            let page = self.wf(&[
                "read",
                "--task",
                task,
                "--limit",
                "5",
                "--offset",
                &offset.to_string(),
            ]);
            entries.extend(page["entries"].as_array().unwrap().iter().cloned());
            match page["page"]["next_offset"].as_u64() {
                None => return entries,
                Some(next) => {
                    assert!(next > offset);
                    offset = next;
                }
            }
        }
        panic!("task pagination did not terminate");
    }
    fn generate(&self) {
        self.wf(&[
            "init",
            "--input",
            "input.json",
            "--review-granularity",
            "document",
        ]);
        let mut stages = BTreeMap::<String, usize>::new();
        for _ in 0..10 {
            let next = self.wf(&["next"])["next"].clone();
            if next.is_null() {
                break;
            }
            let stage = next["stage"].as_str().unwrap();
            *stages.entry(stage.into()).or_default() += 1;
            let task = next["task_ref"].as_str().unwrap();
            let entries = self.packet(task);
            let section = |pointer| {
                entries.iter().find(|e| e["pointer"] == pointer).unwrap()["value"].clone()
            };
            let packet = section("/packet");
            let mut reply = section("/reply_template");
            match stage {
                "extract" | "review" => {
                    let columns = packet["sources"]["columns"].as_array().unwrap();
                    let text = columns.iter().position(|v| v == "text").unwrap();
                    let source = columns.iter().position(|v| v == "ref").unwrap();
                    let mut items = Vec::new();
                    let mut refs = Vec::new();
                    for row in packet["sources"]["rows"].as_array().unwrap() {
                        let (key, subject, value, category) = match row[text].as_str().unwrap() {
                            "Service available" => {
                                ("service", "Service", "available", "requirement")
                            }
                            "Endpoint enabled" => {
                                ("endpoint", "Endpoint", "enabled", "specification")
                            }
                            "Timeout enabled" => ("timeout", "Timeout", "enabled", "specification"),
                            other => panic!("unexpected fixture source: {other}"),
                        };
                        refs.push(row[source].clone());
                        items.push(json!({"key":key,"name":format!("{subject} state"),"section":"process","subject":subject,"property":"state","condition":{"basis":"unspecified"},"value":{"kind":"text","text":value},"evidence":[row[source]],"classification":{"category":category,"module":"app"}}));
                    }
                    assert!(!refs.is_empty());
                    if stage == "extract" {
                        reply["modules"] = json!({"app":"Application"});
                        reply["items"] = json!(items);
                    } else {
                        reply["audits"] = json!([{"sources":refs,"rationale":"Checked exact fixture vocabulary and explicit relationship."}]);
                    }
                }
                "link" => {
                    assert_eq!(
                        packet["pending"],
                        json!([
                            "design.xlsx/endpoint",
                            "design.xlsx/timeout",
                            "requirements.xlsx/service"
                        ])
                    );
                    reply["links"] = json!([
                        {"item":"design.xlsx/endpoint","requirements":["requirements.xlsx/service"],"related":[]},
                        {"item":"design.xlsx/timeout","requirements":[],"related":[]},
                        {"item":"requirements.xlsx/service","requirements":[],"related":[]}
                    ]);
                }
                "global-review" => {}
                other => panic!("unexpected stage: {other}"),
            }
            self.wf(&[
                "submit",
                "--task",
                task,
                "--json",
                &reply.to_string(),
                "--origin",
                "interactive-agent",
                "--actor",
                "fixture",
                "--reason",
                "deterministic fixture judgment",
            ]);
        }
        assert_eq!(
            stages,
            BTreeMap::from([
                ("extract".into(), 2),
                ("link".into(), 1),
                ("review".into(), 2),
                ("global-review".into(), 1)
            ])
        );
        let status = self.wf(&["status"]);
        assert_eq!(status["status"], "complete");
        assert_eq!(status["runs"], 0);
        let model = self.read(".arp/cache/output/model.json");
        assert_eq!(model["items"].as_array().unwrap().len(), 3);
        for (subject, value, document, cell) in [
            ("Service", "available", "requirements.xlsx", "A1"),
            ("Endpoint", "enabled", "design.xlsx", "A1"),
            ("Timeout", "enabled", "design.xlsx", "A2"),
        ] {
            let item = model["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["subject"] == subject)
                .unwrap();
            assert_eq!(item["value"]["text"], value);
            let input = self.read("input.json");
            let source = input["sources"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == item["evidence"][0]["source"])
                .unwrap();
            assert_eq!(source["document"], document);
            assert_eq!(source["context"]["cell"], cell);
        }
    }
    fn records(&self) -> Vec<Value> {
        data::files(&self.root.join(".arp/registry/records"))
            .unwrap()
            .into_values()
            .map(|p| document_fixture::read(&p, None).unwrap())
            .collect()
    }
    fn registry_bytes(&self) -> BTreeMap<String, Vec<u8>> {
        data::files(&self.root.join(".arp/registry"))
            .unwrap()
            .into_iter()
            .map(|(name, path)| (name, fs::read(path).unwrap()))
            .collect()
    }
    fn record(&self, subject: &str) -> Value {
        self.records()
            .into_iter()
            .find(|v| v["subject"] == subject)
            .unwrap()
    }
    fn change(&self, body: Value, success: bool) -> Value {
        let check = self.cli(&["spec", "registry", "check"], true);
        let mut change = json!({"base_hash":check["summary"]["base_hash"],"actor":"fixture","reason":"explicit lifecycle change"});
        change
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        document_fixture::write(&self.root.join("change.json"), &change).unwrap();
        self.cli(
            &["spec", "registry", "apply", "--change", "change.json"],
            success,
        )
    }
    fn edit(&self, base: &str, value: &str) {
        let path = self.root.join(base).join("content/仕様.yml");
        let mut page = document_fixture::read(&path, None).unwrap();
        page["blocks"]["table-1"]["rows"]["r1"]["A"] = json!(value);
        document_fixture::write(&path, &page).unwrap();
    }
    fn apply_and_verify(&self) {
        let registry_before = self.registry_bytes();
        let endpoint_before = self.record("Endpoint");
        let path = self.root.join("docs/design.xlsx");
        let before = parts(&path);
        let requirements = fs::read(self.root.join("docs/requirements.xlsx")).unwrap();
        self.cli(
            &[
                "documents",
                "review",
                "design.xlsx",
                "--reviewer",
                "fixture",
            ],
            true,
        );
        let applied = self.cli(
            &[
                "documents",
                "apply",
                "design.xlsx",
                "--reviewer",
                "fixture",
                "--reason",
                "fixture",
                "--layout-reviewed",
            ],
            true,
        );
        assert_eq!(applied["state"], "adopted", "{applied}");
        assert_eq!(applied["report"]["summary"]["changes"], 1);
        assert!(!self.root.join(".arp/cache/export").exists());
        let after = parts(&path);
        assert_eq!(
            before.keys().collect::<Vec<_>>(),
            after.keys().collect::<Vec<_>>()
        );
        for (name, bytes) in &before {
            if name != "xl/worksheets/sheet1.xml" && name != "xl/workbook.xml" {
                assert_eq!(bytes, &after[name], "unexpected part change: {name}");
            }
        }
        let xml = std::str::from_utf8(&after["xl/worksheets/sheet1.xml"]).unwrap();
        let xml = roxmltree::Document::parse(xml).unwrap();
        for (address, text) in [("A1", "Endpoint disabled"), ("A2", "Timeout enabled")] {
            let cell = xml
                .descendants()
                .find(|n| n.has_tag_name("c") && n.attribute("r") == Some(address))
                .unwrap();
            assert_eq!(
                cell.descendants()
                    .find(|n| n.has_tag_name("t"))
                    .unwrap()
                    .text(),
                Some(text)
            );
        }
        assert_eq!(
            fs::read(self.root.join("docs/requirements.xlsx")).unwrap(),
            requirements
        );
        let fresh = self.read(".arp/documents/design.xlsx/content/仕様.yml");
        assert_eq!(
            fresh["blocks"]["table-1"]["rows"]["r1"]["A"],
            "Endpoint disabled"
        );
        let saved = fs::read(&path).unwrap();
        self.cli(
            &[
                "documents",
                "apply",
                "design.xlsx",
                "--reviewer",
                "fixture",
                "--reason",
                "fixture",
                "--layout-reviewed",
            ],
            false,
        );
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert!(!self.root.join(".arp/changes").exists());
        self.capture("updated-input.json");
        let initial = self.read("input.json");
        let updated = self.read("updated-input.json");
        assert_ne!(
            initial["revisions"]["design.xlsx"],
            updated["revisions"]["design.xlsx"]
        );
        assert_eq!(
            initial["revisions"]["requirements.xlsx"],
            updated["revisions"]["requirements.xlsx"]
        );
        let source = updated["sources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["text"] == "Endpoint disabled")
            .unwrap();
        assert_eq!(source["document"], "design.xlsx");
        assert_eq!(source["context"]["cell"], "A1");
        assert_eq!(self.registry_bytes(), registry_before);
        // Refresh evidence explicitly; documents apply cannot update registry judgments.
        let mut entry = self.record("Endpoint");
        entry["value"] = json!({"kind":"text","text":"disabled"});
        entry["statement"] = json!("Endpoint disabled");
        entry["status"] = json!("proposed");
        entry["approval"] = Value::Null;
        entry["evidence"] = json!([{"snapshot":data::hash(&data::encoded(&updated)),"span":{"source":source["id"],"start":0,"end":17,"quote":"Endpoint disabled"}}]);
        let check = self.cli(&["spec", "registry", "check"], true);
        let change = json!({"base_hash":check["summary"]["base_hash"],"actor":"fixture","reason":"reconcile applied original","entries":[entry]});
        document_fixture::write(&self.root.join("reconcile.json"), &change).unwrap();
        self.cli(
            &[
                "spec",
                "registry",
                "apply",
                "--change",
                "reconcile.json",
                "--input",
                "updated-input.json",
            ],
            true,
        );
        assert_eq!(self.record("Endpoint")["value"]["text"], "disabled");
        let reconciled = self.record("Endpoint");
        assert_eq!(reconciled["id"], endpoint_before["id"]);
        assert_eq!(reconciled["requirements"], endpoint_before["requirements"]);
        assert_eq!(reconciled["evidence"][0]["span"]["source"], source["id"]);
        assert_eq!(
            reconciled["evidence"][0]["span"]["quote"],
            "Endpoint disabled"
        );
        self.cli(&["spec", "registry", "check"], true);
        self.cli(&["spec", "registry", "render"], true);
    }
}

#[test]
fn generated_documents_model_edit_apply_and_recapture_agree() {
    let s = Scenario::new();
    let original = fs::read(s.root.join("docs/design.xlsx")).unwrap();
    let timeout = s.record("Timeout");
    let mut endpoint = s.record("Endpoint");
    assert_eq!(endpoint["requirements"], json!([s.record("Service")["id"]]));
    endpoint["value"] = json!({"kind":"text","text":"disabled"});
    endpoint["statement"] = json!("Endpoint disabled");
    endpoint["evidence"] = json!([]);
    endpoint["rationale"] = json!("Explicit new design decision to disable the endpoint.");
    s.change(json!({"entries":[endpoint]}), true);
    let registered = s.registry_bytes();
    let stale = s.cli(
        &["spec", "registry", "apply", "--change", "change.json"],
        false,
    );
    assert!(
        stale["error"]["message"]
            .as_str()
            .unwrap()
            .contains("stale base")
    );
    assert_eq!(s.registry_bytes(), registered);
    assert_eq!(fs::read(s.root.join("docs/design.xlsx")).unwrap(), original);
    s.edit(".arp/documents/design.xlsx", "Endpoint disabled");
    let error = s.cli(
        &[
            "documents",
            "apply",
            "design.xlsx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        false,
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("review")
    );
    assert_eq!(fs::read(s.root.join("docs/design.xlsx")).unwrap(), original);
    s.apply_and_verify();
    assert_eq!(s.record("Timeout"), timeout);
}

#[test]
fn dependency_change_invalidates_approval_and_recovers_before_writeback() {
    let s = Scenario::new();
    let mut records = s.records();
    for entry in &mut records {
        entry["acceptance"] = json!(["Fixture state matches the reviewed decision"]);
    }
    let approvals: Vec<_> = records
        .iter()
        .map(|e| json!({"id":e["id"],"reason":"fixture acceptance checked"}))
        .collect();
    s.change(json!({"entries":records,"approve":approvals}), true);
    let timeout = s.record("Timeout");
    let mut requirement = s.record("Service");
    requirement["status"] = json!("proposed");
    requirement["approval"] = Value::Null;
    requirement["acceptance"] = json!(["Service remains available while the endpoint is disabled"]);
    s.change(json!({"entries":[requirement]}), true);
    assert_eq!(s.record("Service")["status"], "proposed");
    assert_eq!(s.record("Endpoint")["status"], "proposed");
    assert_eq!(s.record("Timeout"), timeout);
    let before = s.registry_bytes();
    let error = s.change(
        json!({"approve":[{"id":s.record("Endpoint")["id"],"reason":"premature approval"}]}),
        false,
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("depends on unapproved")
    );
    assert_eq!(s.registry_bytes(), before);
    let mut endpoint = s.record("Endpoint");
    endpoint["value"] = json!({"kind":"text","text":"disabled"});
    endpoint["statement"] = json!("Endpoint disabled");
    endpoint["evidence"] = json!([]);
    endpoint["rationale"] = json!("Explicit design change following the revised requirement.");
    s.change(json!({"entries":[endpoint]}), true);
    let approve: Vec<_> = ["Service", "Endpoint"]
        .iter()
        .map(|subject| json!({"id":s.record(subject)["id"],"reason":"dependency reviewed"}))
        .collect();
    s.change(json!({"approve":approve}), true);
    assert_eq!(s.record("Endpoint")["status"], "approved");
    s.edit(".arp/documents/design.xlsx", "Endpoint disabled");
    s.apply_and_verify();
    assert_eq!(s.record("Endpoint")["status"], "proposed");
    assert_eq!(s.record("Timeout"), timeout);
}

#[test]
fn external_source_change_is_preserved_then_reimported_and_applied() {
    let s = Scenario::new();
    s.edit(".arp/documents/design.xlsx", "Endpoint disabled");
    s.cli(
        &[
            "documents",
            "review",
            "design.xlsx",
            "--reviewer",
            "fixture",
        ],
        true,
    );
    workbook(
        &s.root.join("docs/design.xlsx"),
        &["Endpoint externally changed", "Timeout enabled"],
    );
    let external = fs::read(s.root.join("docs/design.xlsx")).unwrap();
    let records = s.registry_bytes();
    let error = s.cli(
        &[
            "documents",
            "apply",
            "design.xlsx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        false,
    );
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("source changed")
    );
    assert_eq!(fs::read(s.root.join("docs/design.xlsx")).unwrap(), external);
    assert_eq!(s.registry_bytes(), records);
    let proposal = s.cli(&["documents", "import", "docs/design.xlsx"], true);
    let base = proposal["proposal"].as_str().unwrap();
    assert_eq!(
        s.read(&format!("{base}/content/仕様.yml"))["blocks"]["table-1"]["rows"]["r1"]["A"],
        "Endpoint externally changed"
    );
    s.edit(base, "Endpoint disabled");
    assert_eq!(proposal["document_id"], "design.xlsx");
    assert_eq!(base, ".arp/changes/design.xlsx");
    s.adopt("design.xlsx");
    s.apply_and_verify();
}
