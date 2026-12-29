//! Current canonical records; Git owns previous versions.
mod validation;
use validation::{Snapshots, cited, conflicts, validate_with};
pub use validation::{fingerprint, validate};
mod persistence;
use persistence::refresh;
pub use persistence::{absent, load, save, save_with, update};
mod mutation;
use mutation::apply_with;
pub use mutation::{TOLD_KEYS, apply, import, preflight, told_preflight};
mod render;
pub use render::{render, summary};
mod relocation;
pub use relocation::{Moved, citing, relocate};

use crate::{
    data::{encoded, hash, read},
    specification_ids::Ledger,
    specifications::{self as spec, AtomicValue, Condition, Span},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Requirement,
    Specification,
    Observation,
    Estimate,
    Reference,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Proposed,
    Approved,
    Retired,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub snapshot: String,
    pub span: Span,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub actor: String,
    pub reason: String,
    pub revision: u64,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub category: Category,
    pub module: String,
    pub status: Status,
    pub subject: String,
    pub property: String,
    pub condition: Condition,
    pub value: AtomicValue,
    pub statement: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<String>,
    pub acceptance: Vec<String>,
    pub requirements: Vec<String>,
    pub related: Vec<String>,
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    pub approval: Option<Approval>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Classification {
    pub category: Category,
    pub module: String,
    #[serde(default)]
    pub requirements: Vec<String>,
    #[serde(default)]
    pub related: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub actor: String,
    pub reason: String,
    pub modules: BTreeMap<String, String>,
    pub open_issues: Vec<String>,
    /// Explicit issue scope; an empty document set denotes a project-wide issue.
    pub open_issue_documents: BTreeMap<String, BTreeSet<String>>,
    pub entries: BTreeMap<String, Classification>,
}

impl Catalog {
    pub fn validate_issue_documents(&self, input: &spec::Input) -> Result<()> {
        let issues: BTreeSet<_> = self.open_issues.iter().collect();
        ensure!(
            issues.len() == self.open_issues.len(),
            "open_issues names an issue twice"
        );
        let scoped: BTreeSet<_> = self.open_issue_documents.keys().collect();
        if let Some(issue) = issues.symmetric_difference(&scoped).next() {
            anyhow::bail!(
                "each open issue requires an explicit document scope, and each scope its issue: open_issues and the names of open_issue_documents differ in {issue:?} (its documents as a list, empty for an issue of the whole project)"
            );
        }
        for (issue, documents) in &self.open_issue_documents {
            nonempty(issue)?;
            for document in documents {
                ensure!(
                    input.revisions.contains_key(document),
                    "unknown open issue document {document:?} of {issue:?}"
                );
            }
        }
        Ok(())
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRecord {
    pub revision: u64,
    pub parent: Option<String>,
    pub actor: String,
    pub reason: String,
    pub changed: Vec<String>,
    pub impacted: Vec<String>,
    pub approved: Vec<String>,
    pub aliases: BTreeMap<String, String>,
    pub resolved_issues: BTreeMap<String, String>,
    /// The records whose evidence now cites a snapshot the change added in
    /// place of an earlier one holding the same sources.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repointed: Vec<String>,
    /// The documents `documents move` moved, by their earlier IDs: the
    /// records citing them were re-pointed (`repointed`) at the same capture
    /// of each at its new ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moved_documents: BTreeMap<String, String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub project: String,
    pub revision: u64,
    pub parent: Option<String>,
    pub modules: BTreeMap<String, String>,
    pub open_issues: Vec<String>,
    pub records: BTreeMap<String, String>,
    pub evidence: BTreeSet<String>,
    pub archives: BTreeMap<String, String>,
    pub issued: BTreeSet<String>,
    pub last_change: ChangeRecord,
}
pub struct Registry {
    pub manifest: Manifest,
    pub entries: BTreeMap<String, Entry>,
    pub inputs: BTreeMap<String, Value>,
    pub archives: BTreeMap<String, Value>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    pub id: String,
    pub reason: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub base_hash: String,
    pub actor: String,
    pub reason: String,
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub retire: Vec<String>,
    #[serde(default)]
    pub approve: Vec<Approve>,
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
    /// Keys are exact existing issue descriptions, values are documented resolutions.
    #[serde(default)]
    pub resolve_issues: BTreeMap<String, String>,
    #[serde(default)]
    pub add_issues: Vec<String>,
}
/// The form of a [`Change`], one of each member that may be given.
pub const CHANGE_FORM: &str = r#"{"base_hash":"...","actor":"...","reason":"...","entries":[],"retire":["REQ-000001"],"approve":[{"id":"SPEC-000001","reason":"..."}],"modules":{"backup":"..."},"resolve_issues":{"<open issue>":"<resolution>"},"add_issues":["..."]}"#;
impl Change {
    /// The change a file gives, refused with the place of each member that
    /// does not have its form.
    pub fn read(value: Value) -> Result<Self> {
        let error = match Self::deserialize(&value) {
            Ok(change) => return Ok(change),
            Err(error) => error,
        };
        fn check<'v, T: Deserialize<'v>>(path: String, value: &'v Value, faults: &mut Vec<Value>) {
            if let Some((within, message)) = crate::data::fault::<T>(value) {
                faults.push(json!({"path":path + &within,"message":message}));
            }
        }
        fn each<'v, T: Deserialize<'v>>(path: String, value: &'v Value, faults: &mut Vec<Value>) {
            match value.as_array() {
                Some(items) => {
                    for (n, item) in items.iter().enumerate() {
                        check::<T>(format!("{path}/{n}"), item, faults);
                    }
                }
                None => faults.push(json!({"path":path,"message":"a list is expected"})),
            }
        }
        let mut faults = vec![];
        let Some(members) = value.as_object() else {
            return Err(Self::misformed(vec![
                json!({"path":"","message":"an object is expected"}),
            ]));
        };
        for name in ["base_hash", "actor", "reason"] {
            if !members.contains_key(name) {
                faults.push(json!({"path":"","message":format!("missing field `{name}`")}));
            }
        }
        for (name, member) in members {
            let path = format!("/{name}");
            match name.as_str() {
                "base_hash" | "actor" | "reason" => check::<String>(path, member, &mut faults),
                "entries" => each::<Entry>(path, member, &mut faults),
                "approve" => each::<Approve>(path, member, &mut faults),
                "retire" | "add_issues" => each::<String>(path, member, &mut faults),
                "modules" | "resolve_issues" => {
                    check::<BTreeMap<String, String>>(path, member, &mut faults)
                }
                _ => faults.push(json!({"path":path,"message":"no member of a change"})),
            }
        }
        if faults.is_empty() {
            faults.push(json!({"path":"","message":error.to_string()}));
        }
        Err(Self::misformed(faults))
    }
    fn misformed(faults: Vec<Value>) -> anyhow::Error {
        crate::data::Rejection(json!({"code":"invalid_change",
            "message":format!("the change file does not have the form of a change, {CHANGE_FORM}: base_hash is summary.base_hash of spec registry check, a member that is not used is left out, and each of entries has all members of a record, as .arp/registry/records/<ID>.json"),
            "diagnostics":faults}))
        .into()
    }
}
fn nonempty(s: &str) -> Result<()> {
    ensure!(!crate::data::blank(s), "empty required text");
    Ok(())
}
fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}
fn valid_id(s: &str) -> bool {
    s.split_once('-').is_some_and(|(p, n)| {
        ["REQ", "SPEC", "OBS", "EST", "REF"].contains(&p)
            && n.len() >= 6
            && n.bytes().all(|c| c.is_ascii_digit())
            && n.parse::<u64>().is_ok_and(|n| n > 0)
    })
}
fn bytes<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    Ok(encoded(&serde_json::to_value(v)?))
}

/// Registries and changes the tests of the registry's modules share.
#[cfg(test)]
mod tests {
    use super::*;

    /// The ID a capture gives the source at `location` of `document`.
    pub(super) fn source_id(document: &str, location: &str) -> String {
        hash(&encoded(&json!([document, location])))
    }

    /// A capture of `document` holding one source, "7世代" at `/cell`.
    pub(super) fn capture(document: &str) -> Value {
        json!({"schema_version":1,"structure_requirements":{document:[]},
            "revisions":{document:"b".repeat(64)},
            "sources":[{"id":source_id(document,"/cell"),"document":document,"location":"/cell","text":"7世代"}],
            "warnings":[]})
    }

    /// A quantity specification quoting the source of [`capture`] of
    /// `document`, as an extraction model item.
    fn item(document: &str) -> Value {
        let span = json!({"source":source_id(document,"/cell"),"start":0,"end":3,"quote":"7世代"});
        json!({"id":"tmp","name":"保管世代","kind":"specification","subject":"バックアップ","property":"保管世代",
            "condition":{"basis":"unspecified"},
            "value":{"kind":"quantity","amount":7,"unit":"世代","comparison":"eq","interpretation":{"kind":"canonical"},"basis":span},
            "statement":"7世代を保管する","verification":"原文を照合","requirements":[],"evidence":[span]})
    }

    pub(super) fn model(input: &spec::Input) -> spec::Model {
        serde_json::from_value(json!({"schema_version":1,"input_hash":hash(&bytes(input).unwrap()),
            "items":[item("doc")],"exclusions":[],
            "audits":[{"source":source_id("doc","/cell"),"reviewer":"test","rationale":"保管世代を確認"}],
            "decisions":[]}))
        .unwrap()
    }

    pub(super) fn catalog(entries: Value) -> Catalog {
        serde_json::from_value(
            json!({"actor":"test","reason":"classify","modules":{"backup":"バックアップ"},
            "open_issues":[],"open_issue_documents":{},"entries":entries}),
        )
        .unwrap()
    }

    pub(super) fn classification() -> Value {
        json!({"SPEC-000001":{"category":"specification","module":"backup","requirements":[],"related":[],
            "reason":"原資料は仕様のみ。対応要件の登録が必要"}})
    }

    /// The extraction model, identity ledger and catalog of [`fixture`].
    pub(super) fn imported() -> (spec::Input, spec::Model, Ledger, Catalog) {
        let input: spec::Input = serde_json::from_value(capture("doc")).unwrap();
        let (model, ledger) = crate::specification_ids::assign(
            model(&input),
            serde_json::from_value(
                json!({"reviewer":"test","items":{"tmp":{"action":"new","reason":"initial"}}}),
            )
            .unwrap(),
            None,
        )
        .unwrap();
        (input, model, ledger, catalog(classification()))
    }

    /// A registry of one proposed specification, SPEC-000001, quoting
    /// "7世代" from the only source of document `doc`.
    pub(super) fn fixture() -> Registry {
        let (input, model, ledger, catalog) = imported();
        import(input, model, ledger, catalog, "example".into()).unwrap()
    }

    /// An authored proposal of `category` in module `backup`, without evidence.
    pub(super) fn authored(id: &str, category: &str) -> Value {
        json!({"id":id,"name":"復元確認","category":category,"module":"backup","status":"proposed",
            "subject":"復元","property":"確認方式","condition":{"basis":"unspecified"},
            "value":{"kind":"text","text":"リストア試験"},"statement":"リストア試験で復元可能性を確認する",
            "verification":"復元試験結果を確認","acceptance":["保存データと復元結果の一致を確認する"],
            "requirements":[],"related":[],"evidence":[],
            "rationale":"新規の設計判断。変更履歴の確認者が根拠を記録","approval":null})
    }

    /// A change of `r` by `reviewer` with the members of `body`.
    pub(super) fn change(r: &Registry, body: Value) -> Change {
        let mut v = json!({"base_hash":fingerprint(r).unwrap(),"actor":"reviewer","reason":"reviewed change"});
        v.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        serde_json::from_value(v).unwrap()
    }

    /// `r` with the change of `body` applied.
    pub(super) fn applied(r: Registry, body: Value) -> Registry {
        let c = change(&r, body);
        apply(r, c, vec![]).unwrap()
    }

    /// The fixture with an authored requirement REQ-000001 and a
    /// specification SPEC-000002 implementing it, both proposed.
    pub(super) fn with_authored() -> Registry {
        let mut spec = authored("new:spec", "specification");
        spec["property"] = json!("試験方式");
        spec["requirements"] = json!(["new:req"]);
        applied(
            fixture(),
            json!({"entries":[authored("new:req","requirement"), spec]}),
        )
    }

    /// The message of an error with its causes.
    pub(super) fn message<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(error) => format!("{error:#}"),
        }
    }

    #[test]
    fn record_ids_carry_a_known_prefix_and_a_positive_number_of_six_or_more_digits() {
        for id in [
            "REQ-000001",
            "SPEC-000010",
            "OBS-1234567",
            "EST-999999",
            "REF-000002",
        ] {
            assert!(valid_id(id), "{id}");
        }
        for id in [
            "REQ-00001",
            "REQ-000000",
            "req-000001",
            "ABC-000001",
            "REQ000001",
            "REQ-00000a",
            "REQ-+00001",
            "REQ-",
            "",
        ] {
            assert!(!valid_id(id), "{id}");
        }
    }

    /// Module slugs and archive names become file names, so only lowercase
    /// ASCII letters, digits and hyphens pass.
    #[test]
    fn slugs_admit_only_names_safe_as_file_names() {
        for name in ["backup", "a-1", "0"] {
            assert!(slug(name), "{name}");
        }
        for name in [
            "",
            "Backup",
            "../escape",
            "a_b",
            "a b",
            "モジュール",
            "a.json",
        ] {
            assert!(!slug(name), "{name}");
        }
    }

    #[test]
    fn digests_are_sixty_four_lowercase_hexadecimal_digits() {
        assert!(digest(&"0123456789abcdef".repeat(4)));
        assert!(!digest(&"A".repeat(64)));
        assert!(!digest(&"a".repeat(63)));
        assert!(!digest(&"a".repeat(65)));
        assert!(!digest(&"g".repeat(64)));
        assert!(!digest(&format!("../{}", "a".repeat(61))));
    }

    #[test]
    fn required_text_of_white_space_only_is_empty() {
        assert!(nonempty("x").is_ok());
        assert!(nonempty(" \t\n　").is_err());
        assert!(nonempty("").is_err());
    }

    #[test]
    fn each_open_issue_needs_a_scope_of_known_documents() {
        let input: spec::Input = serde_json::from_value(capture("doc")).unwrap();
        let scoped = |issues: Value, documents: Value| {
            let mut catalog = catalog(json!({}));
            catalog.open_issues = serde_json::from_value(issues).unwrap();
            catalog.open_issue_documents = serde_json::from_value(documents).unwrap();
            catalog.validate_issue_documents(&input)
        };
        // An empty scope is a project-wide issue.
        scoped(json!(["a", "b"]), json!({"a":["doc"],"b":[]})).unwrap();
        assert!(
            message(scoped(json!(["a", "b"]), json!({"a":["doc"]})))
                .contains("explicit document scope")
        );
        assert!(
            message(scoped(json!(["a"]), json!({"a":[],"b":[]})))
                .contains("explicit document scope")
        );
        assert!(
            message(scoped(json!(["a", "a"]), json!({"a":[]}))).contains("names an issue twice"),
            "a repeated issue"
        );
        assert!(
            message(scoped(json!(["a"]), json!({"a":["other"]})))
                .contains("unknown open issue document")
        );
        assert!(message(scoped(json!([" "]), json!({" ":[]}))).contains("empty required text"));
    }

    /// A manifest written before records were re-pointed or documents moved
    /// reads with both empty, and writing one leaves them out again, so a
    /// change that did neither keeps the manifest's bytes.
    #[test]
    fn a_change_record_leaves_out_empty_repointed_records_and_moved_documents() {
        let record: ChangeRecord = serde_json::from_value(json!({"revision":1,"parent":null,
            "actor":"a","reason":"r","changed":[],"impacted":[],"approved":[],"aliases":{},
            "resolved_issues":{}}))
        .unwrap();
        assert!(record.repointed.is_empty() && record.moved_documents.is_empty());
        let written = serde_json::to_value(&record).unwrap();
        assert!(written.get("repointed").is_none());
        assert!(written.get("moved_documents").is_none());
    }

    #[test]
    fn records_and_changes_refuse_members_they_do_not_define() {
        let mut entry = authored("REQ-000001", "requirement");
        serde_json::from_value::<Entry>(entry.clone()).unwrap();
        entry["history"] = json!([]);
        assert!(serde_json::from_value::<Entry>(entry).is_err());
        let r = fixture();
        let mut c = serde_json::to_value(change(&r, json!({}))).unwrap();
        c["approvals"] = json!([]);
        assert!(serde_json::from_value::<Change>(c).is_err());
    }

    #[test]
    fn a_change_of_another_form_is_refused_with_the_place_of_each_fault() {
        let form = Change::read(serde_json::from_str(CHANGE_FORM).unwrap()).unwrap();
        assert_eq!(form.approve[0].id, "SPEC-000001");
        let faults = |mut members: Value| {
            let mut value = json!({"base_hash":"a".repeat(64),"actor":"a","reason":"r"});
            value
                .as_object_mut()
                .unwrap()
                .append(members.as_object_mut().unwrap());
            let error = Change::read(value).err().unwrap();
            let refusal = crate::data::rejection(&error).unwrap().clone();
            assert_eq!(refusal["code"], "invalid_change");
            assert!(refusal["message"].as_str().unwrap().contains(CHANGE_FORM));
            refusal["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .map(|fault| fault["path"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        let mut incomplete = authored("new:req", "requirement");
        incomplete.as_object_mut().unwrap().remove("condition");
        let mut misplaced = authored("new:other", "requirement");
        misplaced["acceptance"] = json!([1]);
        assert_eq!(
            faults(
                json!({"approve":["REQ-000001"],"resolve_issues":["x"],"add_issues":{"x":"y"},
                "entries":[authored("new:ok", "requirement"), incomplete, misplaced],"approvals":[]})
            ),
            [
                "/add_issues",
                "/approvals",
                "/approve/0",
                "/entries/1",
                "/entries/2/acceptance/0",
                "/resolve_issues"
            ]
        );
        // What is missing is told beside what is wrong, and a file that is no
        // object as that.
        let refusal = |value: Value| {
            let error = Change::read(value).err().unwrap();
            crate::data::rejection(&error).unwrap()["diagnostics"].clone()
        };
        let missing = refusal(json!({"actor":"a","retire":"x"}));
        assert_eq!(missing.as_array().unwrap().len(), 3, "{missing}");
        assert!(
            missing[0]["message"]
                .as_str()
                .unwrap()
                .contains("base_hash")
        );
        assert_eq!(missing[2]["path"], "/retire");
        assert_eq!(refusal(json!([1]))[0]["message"], "an object is expected");
    }

    #[test]
    fn the_fixture_is_a_valid_registry_of_one_proposed_specification() {
        let r = with_authored();
        validate(&r).unwrap();
        assert_eq!(
            r.entries.keys().collect::<Vec<_>>(),
            ["REQ-000001", "SPEC-000001", "SPEC-000002"]
        );
        assert_eq!(r.entries["SPEC-000002"].requirements, ["REQ-000001"]);
        assert!(r.entries.values().all(|e| e.status == Status::Proposed));
    }
}
