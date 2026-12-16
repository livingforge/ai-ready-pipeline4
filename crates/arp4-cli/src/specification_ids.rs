//! Explicit identity assignment. A ledger is scoped to one project and must be carried forward.
use crate::{
    data::{encoded, hash},
    specifications::{Kind, Model},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub reviewer: String,
    pub items: BTreeMap<String, Action>,
    #[serde(default)]
    pub retire: BTreeMap<String, String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    New {
        reason: String,
    },
    Retain {
        id: String,
        reason: String,
    },
    Replace {
        predecessors: Vec<String>,
        reason: String,
    },
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub kind: Kind,
    pub predecessors: Vec<String>,
    pub reviewer: String,
    pub reason: String,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ledger {
    pub schema_version: u32,
    pub model_hash: String,
    pub entries: BTreeMap<String, Entry>,
    pub active: BTreeSet<String>,
    pub history: Vec<Assignment>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub model_hash: String,
    pub plan: Plan,
    pub aliases: BTreeMap<String, String>,
}
fn prefix(kind: &Kind) -> &'static str {
    match kind {
        Kind::Requirement => "REQ",
        Kind::Specification => "SPEC",
        Kind::Observation => "OBS",
        Kind::Estimate => "EST",
        Kind::Reference => "REF",
    }
}
fn text(s: &str) -> Result<()> {
    ensure!(
        !s.trim().is_empty() && s.trim() == s,
        "empty or untrimmed identity text"
    );
    Ok(())
}
fn fingerprint(model: &Model) -> Result<String> {
    Ok(hash(&encoded(&serde_json::to_value(model)?)))
}
impl Ledger {
    pub fn verify(&self, model: &Model) -> Result<()> {
        ensure!(
            self.schema_version == 1 && self.model_hash == fingerprint(model)?,
            "identity ledger/model mismatch"
        );
        let ids: BTreeSet<_> = model.items.iter().map(|i| i.id.clone()).collect();
        ensure!(
            ids.len() == model.items.len() && ids == self.active,
            "identity active set mismatch"
        );
        for (id, entry) in &self.entries {
            let suffix = id
                .strip_prefix(&format!("{}-", prefix(&entry.kind)))
                .context("invalid issued ID prefix")?;
            let number: u64 = suffix.parse()?;
            ensure!(
                number > 0 && *id == format!("{}-{number:06}", prefix(&entry.kind)),
                "invalid issued ID"
            );
            text(&entry.reviewer)?;
            text(&entry.reason)?;
            for predecessor in &entry.predecessors {
                ensure!(
                    predecessor != id && self.entries.contains_key(predecessor),
                    "unknown identity predecessor"
                );
            }
        }
        for item in &model.items {
            ensure!(
                self.entries
                    .get(&item.id)
                    .is_some_and(|e| e.kind == item.kind),
                "unknown ID or changed kind"
            );
            text(
                item.name
                    .as_deref()
                    .context("assigned item requires name")?,
            )?;
        }
        Ok(())
    }
}

pub fn assign(
    mut model: Model,
    plan: Plan,
    previous: Option<(Model, Ledger)>,
) -> Result<(Model, Ledger)> {
    text(&plan.reviewer)?;
    let mut ledger = if let Some((previous, ledger)) = previous {
        ledger.verify(&previous)?;
        ledger
    } else {
        Ledger {
            schema_version: 1,
            model_hash: String::new(),
            entries: BTreeMap::new(),
            active: BTreeSet::new(),
            history: vec![],
        }
    };
    let keys: BTreeSet<_> = model.items.iter().map(|i| i.id.clone()).collect();
    ensure!(
        keys.len() == model.items.len() && keys == plan.items.keys().cloned().collect(),
        "plan must cover every item exactly once"
    );
    let mut aliases = BTreeMap::new();
    let mut retained = BTreeSet::new();
    let mut replaced = BTreeSet::new();
    let mut next = BTreeMap::from([
        ("REQ", 0u64),
        ("SPEC", 0u64),
        ("OBS", 0u64),
        ("EST", 0u64),
        ("REF", 0u64),
    ]);
    for (id, entry) in &ledger.entries {
        let number: u64 = id.rsplit('-').next().unwrap().parse()?;
        let counter = next.get_mut(prefix(&entry.kind)).unwrap();
        *counter = (*counter).max(number);
    }
    // Sorted temporary keys make assignment independent of the JSON array order.
    let items: BTreeMap<_, _> = model.items.iter().map(|item| (&item.id, item)).collect();
    for (key, action) in &plan.items {
        let item = items[key];
        text(
            item.name
                .as_deref()
                .context("assign-ids requires a separate name for every item")?,
        )?;
        let (existing, predecessors, reason) = match action {
            Action::New { reason } => (None, vec![], reason),
            Action::Retain { id, reason } => {
                ensure!(
                    ledger.active.contains(id) && retained.insert(id.clone()),
                    "ID is inactive, unknown, or retained twice"
                );
                ensure!(
                    ledger.entries[id].kind == item.kind,
                    "cannot retain ID across kinds"
                );
                (Some(id.clone()), vec![], reason)
            }
            Action::Replace {
                predecessors,
                reason,
            } => {
                ensure!(
                    !predecessors.is_empty()
                        && predecessors.iter().collect::<BTreeSet<_>>().len() == predecessors.len(),
                    "replacement needs distinct predecessors"
                );
                for id in predecessors {
                    ensure!(
                        ledger.active.contains(id),
                        "replacement predecessor is not active"
                    );
                    replaced.insert(id.clone());
                }
                (None, predecessors.clone(), reason)
            }
        };
        text(reason)?;
        let id = if let Some(id) = existing {
            id
        } else {
            let p = prefix(&item.kind);
            let counter = next.get_mut(p).unwrap();
            *counter = counter.checked_add(1).context("ID sequence exhausted")?;
            let id = format!("{p}-{counter:06}");
            ledger.entries.insert(
                id.clone(),
                Entry {
                    kind: match item.kind {
                        Kind::Requirement => Kind::Requirement,
                        Kind::Specification => Kind::Specification,
                        Kind::Observation => Kind::Observation,
                        Kind::Estimate => Kind::Estimate,
                        Kind::Reference => Kind::Reference,
                    },
                    predecessors,
                    reviewer: plan.reviewer.clone(),
                    reason: reason.clone(),
                },
            );
            id
        };
        aliases.insert(key.clone(), id);
    }
    ensure!(
        retained.is_disjoint(&replaced),
        "an ID cannot be both retained and replaced"
    );
    for (id, reason) in &plan.retire {
        text(reason)?;
        ensure!(
            ledger.active.contains(id) && !retained.contains(id) && !replaced.contains(id),
            "invalid retirement"
        );
    }
    ensure!(
        ledger.active.iter().all(|id| retained.contains(id)
            || replaced.contains(id)
            || plan.retire.contains_key(id)),
        "every previous active ID needs retain, replace, or explicit retire"
    );
    let review_current = model
        .review
        .as_ref()
        .is_some_and(|r| r.content_hash == crate::specifications::review_content_hash(&model));
    let resolve = |id: &str| {
        aliases
            .get(id)
            .cloned()
            .context("reference must use an input model item key")
    };
    for item in &mut model.items {
        item.id = resolve(&item.id)?;
        item.requirements = item
            .requirements
            .iter()
            .map(|s| resolve(s))
            .collect::<Result<_>>()?;
    }
    for decision in &mut model.decisions {
        decision.candidates = decision
            .candidates
            .iter()
            .map(|s| resolve(s))
            .collect::<Result<_>>()?;
        decision.selected = resolve(&decision.selected)?;
    }
    if review_current {
        let content_hash = crate::specifications::review_content_hash(&model);
        let review = model.review.as_mut().unwrap();
        review.content_hash = content_hash;
        // Packet identities refer to temporary item IDs and cannot be reused after assignment.
        review.replies.clear();
    }
    ledger.active = model.items.iter().map(|i| i.id.clone()).collect();
    ledger.model_hash = fingerprint(&model)?;
    ledger.history.push(Assignment {
        model_hash: ledger.model_hash.clone(),
        plan,
        aliases,
    });
    ledger.verify(&model)?;
    Ok((model, ledger))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::specifications::{ReviewPlan, ReviewRecord, review_content_hash};
    use serde_json::{Value, json};

    /// A model of items under temporary keys, each `(key, kind)`.
    fn model(items: &[(&str, &str)]) -> Model {
        let items: Vec<Value> = items
            .iter()
            .map(|(key, kind)| {
                json!({"id":key,"name":format!("名前{key}"),"kind":kind,"subject":"ログイン",
                    "property":format!("性質{key}"),"condition":{"basis":"unspecified"},
                    "value":{"kind":"text","text":"本文"},"statement":"文","requirements":[],"evidence":[]})
            })
            .collect();
        serde_json::from_value(json!({"schema_version":1,"input_hash":"a".repeat(64),
            "items":items,"exclusions":[],"audits":[],"decisions":[]}))
        .unwrap()
    }

    fn plan(items: Value, retire: Value) -> Plan {
        serde_json::from_value(json!({"reviewer":"審査者","items":items,"retire":retire})).unwrap()
    }

    fn new(keys: &[&str]) -> Value {
        keys.iter()
            .map(|key| (key.to_string(), json!({"action":"new","reason":"新規"})))
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    fn ids(model: &Model) -> Vec<&str> {
        model.items.iter().map(|item| item.id.as_str()).collect()
    }

    fn error(result: Result<(Model, Ledger)>) -> String {
        format!("{:#}", result.expect_err("assignment refused"))
    }

    /// The first assignment of three items, A and C requirements, B a
    /// specification, and the ledger it leaves.
    fn first() -> (Model, Ledger) {
        assign(
            model(&[
                ("a", "requirement"),
                ("b", "specification"),
                ("c", "requirement"),
            ]),
            plan(new(&["a", "b", "c"]), json!({})),
            None,
        )
        .unwrap()
    }

    #[test]
    fn a_first_assignment_numbers_each_kind_from_one_in_key_order() {
        let (model, ledger) = first();
        assert_eq!(ids(&model), ["REQ-000001", "SPEC-000001", "REQ-000002"]);
        assert_eq!(ledger.schema_version, 1);
        assert_eq!(
            ledger.active,
            BTreeSet::from(["REQ-000001", "REQ-000002", "SPEC-000001"].map(String::from))
        );
        assert_eq!(ledger.entries["SPEC-000001"].reviewer, "審査者");
        assert_eq!(ledger.history.len(), 1);
        assert_eq!(ledger.history[0].aliases["b"], "SPEC-000001");
        ledger.verify(&model).unwrap();
        // Every kind has its own prefix.
        let (model, _) = assign(
            self::model(&[("e", "estimate"), ("o", "observation"), ("r", "reference")]),
            plan(new(&["e", "o", "r"]), json!({})),
            None,
        )
        .unwrap();
        assert_eq!(ids(&model), ["EST-000001", "OBS-000001", "REF-000001"]);
    }

    /// Temporary keys are sorted, so the order of the items in the model
    /// does not decide which item gets which number.
    #[test]
    fn identities_do_not_depend_on_the_order_of_the_items() {
        let (forward, _) = first();
        let (backward, ledger) = assign(
            model(&[
                ("c", "requirement"),
                ("b", "specification"),
                ("a", "requirement"),
            ]),
            plan(new(&["a", "b", "c"]), json!({})),
            None,
        )
        .unwrap();
        assert_eq!(ids(&backward), ["REQ-000002", "SPEC-000001", "REQ-000001"]);
        assert_eq!(ledger.history[0].aliases["a"], forward.items[0].id);
    }

    #[test]
    fn a_later_assignment_retains_replaces_and_retires_without_reusing_numbers() {
        let previous = first();
        let (model, ledger) = assign(
            model(&[
                ("x", "requirement"),
                ("y", "specification"),
                ("z", "requirement"),
            ]),
            plan(
                json!({"x":{"action":"retain","id":"REQ-000001","reason":"同じ要件"},
                    "y":{"action":"replace","predecessors":["SPEC-000001"],"reason":"分割"},
                    "z":{"action":"new","reason":"追加"}}),
                json!({"REQ-000002":"廃止"}),
            ),
            Some(previous),
        )
        .unwrap();
        // The retired REQ-000002 is not issued again.
        assert_eq!(ids(&model), ["REQ-000001", "SPEC-000002", "REQ-000003"]);
        assert_eq!(
            ledger.active,
            BTreeSet::from(["REQ-000001", "REQ-000003", "SPEC-000002"].map(String::from))
        );
        assert_eq!(ledger.entries["SPEC-000002"].predecessors, ["SPEC-000001"]);
        // Inactive entries stay in the ledger as history.
        assert!(ledger.entries.contains_key("REQ-000002"));
        assert!(ledger.entries.contains_key("SPEC-000001"));
        assert_eq!(ledger.history.len(), 2);
        ledger.verify(&model).unwrap();
        // A retired ID cannot come back.
        let refused = assign(
            self::model(&[("w", "requirement")]),
            plan(
                json!({"w":{"action":"retain","id":"REQ-000002","reason":"復活"}}),
                json!({"REQ-000001":"廃止","REQ-000003":"廃止","SPEC-000002":"廃止"}),
            ),
            Some((model, ledger)),
        );
        assert!(error(refused).contains("inactive"));
    }

    #[test]
    fn every_previous_active_id_must_be_accounted_for_exactly_once() {
        let two = || model(&[("x", "requirement"), ("y", "specification")]);
        for (case, items, retire, message) in [
            (
                "forgotten",
                json!({"x":{"action":"retain","id":"REQ-000001","reason":"同じ"},
                    "y":{"action":"retain","id":"SPEC-000001","reason":"同じ"}}),
                json!({}),
                "every previous active ID needs retain, replace, or explicit retire",
            ),
            (
                "retained twice",
                json!({"x":{"action":"retain","id":"REQ-000001","reason":"同じ"},
                    "y":{"action":"retain","id":"REQ-000001","reason":"同じ"}}),
                json!({}),
                "ID is inactive, unknown, or retained twice",
            ),
            (
                "across kinds",
                json!({"x":{"action":"retain","id":"REQ-000001","reason":"同じ"},
                    "y":{"action":"retain","id":"REQ-000002","reason":"同じ"}}),
                json!({"SPEC-000001":"廃止"}),
                "cannot retain ID across kinds",
            ),
            (
                "retained and replaced",
                json!({"x":{"action":"retain","id":"REQ-000001","reason":"同じ"},
                    "y":{"action":"replace","predecessors":["REQ-000001","SPEC-000001"],"reason":"統合"}}),
                json!({"REQ-000002":"廃止"}),
                "an ID cannot be both retained and replaced",
            ),
            (
                "retained and retired",
                json!({"x":{"action":"retain","id":"REQ-000001","reason":"同じ"},
                    "y":{"action":"retain","id":"SPEC-000001","reason":"同じ"}}),
                json!({"REQ-000001":"廃止","REQ-000002":"廃止"}),
                "invalid retirement",
            ),
            (
                "unknown retirement",
                json!({"x":{"action":"retain","id":"REQ-000001","reason":"同じ"},
                    "y":{"action":"retain","id":"SPEC-000001","reason":"同じ"}}),
                json!({"REQ-000002":"廃止","REQ-000009":"廃止"}),
                "invalid retirement",
            ),
            (
                "no predecessors",
                json!({"x":{"action":"replace","predecessors":[],"reason":"置換"},
                    "y":{"action":"new","reason":"新規"}}),
                json!({"REQ-000001":"廃止","REQ-000002":"廃止","SPEC-000001":"廃止"}),
                "replacement needs distinct predecessors",
            ),
            (
                "repeated predecessor",
                json!({"x":{"action":"replace","predecessors":["REQ-000001","REQ-000001"],"reason":"置換"},
                    "y":{"action":"new","reason":"新規"}}),
                json!({"REQ-000002":"廃止","SPEC-000001":"廃止"}),
                "replacement needs distinct predecessors",
            ),
            (
                "unknown predecessor",
                json!({"x":{"action":"replace","predecessors":["REQ-000009"],"reason":"置換"},
                    "y":{"action":"new","reason":"新規"}}),
                json!({"REQ-000001":"廃止","REQ-000002":"廃止","SPEC-000001":"廃止"}),
                "replacement predecessor is not active",
            ),
        ] {
            let message_found = error(assign(two(), plan(items, retire), Some(first())));
            assert!(message_found.contains(message), "{case}: {message_found}");
        }
    }

    #[test]
    fn a_plan_must_cover_every_item_once_with_trimmed_texts() {
        let refused = |model: Model, plan: Plan| error(assign(model, plan, None));
        let one = || model(&[("a", "requirement")]);
        assert!(
            refused(one(), plan(new(&["a", "b"]), json!({})))
                .contains("plan must cover every item exactly once")
        );
        assert!(
            refused(one(), plan(new(&[]), json!({})))
                .contains("plan must cover every item exactly once")
        );
        assert!(
            refused(
                model(&[("a", "requirement"), ("a", "specification")]),
                plan(new(&["a"]), json!({}))
            )
            .contains("plan must cover every item exactly once")
        );
        for reviewer in ["", " 審査者", "審査者\n"] {
            let mut untrimmed = plan(new(&["a"]), json!({}));
            untrimmed.reviewer = reviewer.into();
            assert!(
                refused(one(), untrimmed).contains("empty or untrimmed identity text"),
                "{reviewer:?}"
            );
        }
        let blank_reason = plan(json!({"a":{"action":"new","reason":"  "}}), json!({}));
        assert!(refused(one(), blank_reason).contains("empty or untrimmed identity text"));
        let mut nameless = one();
        nameless.items[0].name = None;
        assert!(
            refused(nameless, plan(new(&["a"]), json!({})))
                .contains("requires a separate name for every item")
        );
    }

    #[test]
    fn references_between_items_and_decisions_follow_the_assigned_ids() {
        let mut input = model(&[("a", "requirement"), ("b", "specification")]);
        input.items[1].requirements = vec!["a".into()];
        input.decisions = serde_json::from_value(json!([{"candidates":["a","b"],"selected":"b",
            "reviewer":"審査者","rationale":"理由"}]))
        .unwrap();
        let (assigned, _) = assign(input, plan(new(&["a", "b"]), json!({})), None).unwrap();
        assert_eq!(assigned.items[1].requirements, ["REQ-000001"]);
        assert_eq!(
            assigned.decisions[0].candidates,
            ["REQ-000001", "SPEC-000001"]
        );
        assert_eq!(assigned.decisions[0].selected, "SPEC-000001");
        // A reference to anything other than an item key of this model is refused.
        let mut dangling = model(&[("a", "requirement")]);
        dangling.items[0].requirements = vec!["REQ-000001".into()];
        assert!(
            error(assign(dangling, plan(new(&["a"]), json!({})), None))
                .contains("reference must use an input model item key")
        );
    }

    #[test]
    fn a_ledger_only_verifies_against_the_model_it_was_assigned_to() {
        let (mut model, ledger) = first();
        model.items[0].statement = "変更".into();
        let message = format!("{:#}", ledger.verify(&model).unwrap_err());
        assert!(
            message.contains("identity ledger/model mismatch"),
            "{message}"
        );
        // Nor can it carry an assignment forward from a changed model.
        let carried = assign(
            self::model(&[("a", "requirement")]),
            plan(new(&["a"]), json!({"REQ-000001":"廃止"})),
            Some((model, ledger)),
        );
        assert!(error(carried).contains("identity ledger/model mismatch"));
    }

    #[test]
    fn issued_ids_must_have_their_kinds_prefix_and_six_digits() {
        for (id, kind, predecessors, message) in [
            ("REQ-1", Kind::Requirement, vec![], "invalid issued ID"),
            (
                "REQ-0000001",
                Kind::Requirement,
                vec![],
                "invalid issued ID",
            ),
            ("REQ-000000", Kind::Requirement, vec![], "invalid issued ID"),
            (
                "SPEC-000009",
                Kind::Requirement,
                vec![],
                "invalid issued ID prefix",
            ),
            (
                "REQ-000009",
                Kind::Requirement,
                vec!["REQ-000009"],
                "unknown identity predecessor",
            ),
            (
                "REQ-000009",
                Kind::Requirement,
                vec!["REQ-000099"],
                "unknown identity predecessor",
            ),
        ] {
            let (model, mut ledger) = first();
            ledger.entries.insert(
                id.into(),
                Entry {
                    kind,
                    predecessors: predecessors.into_iter().map(String::from).collect(),
                    reviewer: "審査者".into(),
                    reason: "理由".into(),
                },
            );
            let found = format!("{:#}", ledger.verify(&model).unwrap_err());
            assert!(found.contains(message), "{id}: {found}");
        }
        // Past six digits the number is written in full.
        let (model, mut ledger) = first();
        ledger.entries.insert(
            "REQ-1234567".into(),
            Entry {
                kind: Kind::Requirement,
                predecessors: vec!["REQ-000001".into()],
                reviewer: "審査者".into(),
                reason: "理由".into(),
            },
        );
        ledger.verify(&model).unwrap();
    }

    #[test]
    fn the_active_set_and_kinds_of_the_model_must_match_the_ledger() {
        let (model, mut ledger) = first();
        ledger.active.remove("REQ-000002");
        assert!(
            format!("{:#}", ledger.verify(&model).unwrap_err())
                .contains("identity active set mismatch")
        );
        let (model, mut ledger) = first();
        ledger.entries.get_mut("REQ-000002").unwrap().kind = Kind::Estimate;
        // The entry no longer has its kind's prefix.
        assert!(ledger.verify(&model).is_err());
        let (model, mut ledger) = first();
        ledger.entries.get_mut("SPEC-000001").unwrap().reason = " 理由".into();
        assert!(
            format!("{:#}", ledger.verify(&model).unwrap_err())
                .contains("empty or untrimmed identity text")
        );
    }

    /// A current review stays current under the new IDs, but its packet
    /// replies named the temporary keys and are dropped; a stale review is
    /// left as it was.
    #[test]
    fn a_current_review_is_rehashed_and_loses_its_replies() {
        let reviewed = |current: bool| {
            let mut model = model(&[("a", "requirement")]);
            let content_hash = if current {
                review_content_hash(&model)
            } else {
                "0".repeat(64)
            };
            model.review = Some(ReviewRecord {
                content_hash,
                plan: ReviewPlan::default(),
                global: true,
                findings: vec![],
                replies: vec![json!({"packet":"p"})],
            });
            assign(model, plan(new(&["a"]), json!({})), None).unwrap().0
        };
        let current = reviewed(true);
        let review = current.review.as_ref().unwrap();
        assert_eq!(review.content_hash, review_content_hash(&current));
        assert!(review.replies.is_empty());
        let stale = reviewed(false);
        let review = stale.review.as_ref().unwrap();
        assert_eq!(review.content_hash, "0".repeat(64));
        assert_eq!(review.replies.len(), 1);
    }
}
