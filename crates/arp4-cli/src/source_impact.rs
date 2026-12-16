//! Conservative correspondence and review impact; never rewrites evidence or approvals.
use crate::{
    data::{array, encoded, hash, string},
    extraction::Extraction,
    registry::Registry,
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

struct Unit {
    id: String,
    text: String,
    scope: String,
    kind: String,
    position: Value,
}

fn units(extraction: &Extraction) -> Result<Vec<Unit>> {
    let mut units = vec![];
    for (si, sheet) in extraction.sheets.iter().enumerate() {
        for (ci, cell) in sheet.cells.iter().enumerate() {
            let text = cell.value().as_str().context("expected string")?;
            if text.trim().is_empty() {
                continue;
            }
            let position = cell.position();
            let position = position.as_deref().unwrap_or(&Value::Null);
            let kind = string(&position["kind"])?;
            units.push(Unit {
                id: hash(&encoded(&json!([
                    extraction["document_id"],
                    format!("/sheets/{si}/cells/{ci}/value")
                ]))),
                text: text.into(),
                kind: kind.into(),
                scope: serde_json::to_string(&json!([
                    kind,
                    position["headings"],
                    position["columns"],
                    cell.address()
                        .trim_end_matches(|c: char| c.is_ascii_digit())
                ]))?,
                position: position.clone(),
            });
        }
    }
    Ok(units)
}

fn describe(unit: &Unit) -> Value {
    json!({"source":unit.id,"text":unit.text,"position":unit.position})
}

fn change(kind: &str, old: &[&Unit], new: &[&Unit], confirmed: bool) -> Value {
    json!({"path":format!("/sources/{}",old.first().or(new.first()).unwrap().id),
        "kind":kind,"before":old.iter().map(|u| describe(u)).collect::<Vec<_>>(),
        "after":new.iter().map(|u| describe(u)).collect::<Vec<_>>(),
        "correspondence":if confirmed {"confirmed"} else {"requires_confirmation"},
        "review_required":kind != "moved","affected_entries":[]})
}

pub fn compare(
    before: &Extraction,
    after: &Extraction,
    registry: Option<&Registry>,
) -> Result<Value> {
    let old = units(before)?;
    let new = units(after)?;
    let mut matched_before = BTreeSet::new();
    let mut matched_after = BTreeSet::new();
    let mut pairs = vec![];
    let mut changes = vec![];
    if before["source"]["sha256"] != after["source"]["sha256"] {
        // Each stage narrows ambiguity; changed text is only a proposed correspondence.
        for stage in 0..3 {
            let key = |u: &Unit| match stage {
                0 => json!([u.scope, u.text]).to_string(),
                1 => json!([u.kind, u.text]).to_string(),
                _ => u.scope.clone(),
            };
            let mut left: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            let mut right: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for (i, u) in old
                .iter()
                .enumerate()
                .filter(|(i, _)| !matched_before.contains(i))
            {
                left.entry(key(u)).or_default().push(i);
            }
            for (i, u) in new
                .iter()
                .enumerate()
                .filter(|(i, _)| !matched_after.contains(i))
            {
                right.entry(key(u)).or_default().push(i);
            }
            for (key, a) in left {
                let Some(b) = right.get(&key) else {
                    continue;
                };
                matched_before.extend(a.iter().copied());
                matched_after.extend(b.iter().copied());
                if a.len() == 1 && b.len() == 1 {
                    if stage == 0 {
                        pairs.push((a[0], b[0]));
                    } else {
                        changes.push(change(
                            if stage == 1 {
                                "context_changed"
                            } else {
                                "modified_candidate"
                            },
                            &[&old[a[0]]],
                            &[&new[b[0]]],
                            stage == 1,
                        ));
                    }
                } else {
                    changes.push(change(
                        "ambiguous",
                        &a.iter().map(|i| &old[*i]).collect::<Vec<_>>(),
                        &b.iter().map(|i| &new[*i]).collect::<Vec<_>>(),
                        false,
                    ));
                }
            }
        }
        pairs.sort();
        let mut order = pairs.clone();
        order.sort_by_key(|(_, j)| *j);
        for (rank, (i, j)) in pairs.iter().enumerate() {
            let reordered = order[rank] != (*i, *j);
            if reordered || old[*i].id != new[*j].id || old[*i].position != new[*j].position {
                changes.push(change(
                    if reordered { "reordered" } else { "moved" },
                    &[&old[*i]],
                    &[&new[*j]],
                    true,
                ));
            }
        }
        for (_, u) in old
            .iter()
            .enumerate()
            .filter(|(i, _)| !matched_before.contains(i))
        {
            changes.push(change("removed", &[u], &[], true));
        }
        for (_, u) in new
            .iter()
            .enumerate()
            .filter(|(i, _)| !matched_after.contains(i))
        {
            changes.push(change("added", &[], &[u], true));
        }
    }
    if let Some(registry) = registry {
        attach_entries(&mut changes, &old, before, registry)?;
    }
    Ok(json!({"kind":"source_impact","changes":changes,
        "policy":"Correspondence is a review aid. Evidence IDs, snapshots and approvals are never rewritten or transferred automatically."}))
}

fn attach_entries(
    changes: &mut Vec<Value>,
    old: &[Unit],
    before: &Extraction,
    registry: &Registry,
) -> Result<()> {
    let revision = crate::extraction::hash(before)?;
    let document = string(&before["document_id"])?;
    let mut references: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut stale = BTreeSet::new();
    // Each referenced snapshot is indexed once for this document. Many entries
    // can cite different sources in the same snapshot.
    let mut snapshots = BTreeMap::<&str, (bool, BTreeSet<&str>)>::new();
    for (id, entry) in &registry.entries {
        if matches!(entry.status, crate::registry::Status::Retired) {
            continue;
        }
        for evidence in &entry.evidence {
            let (current, sources) = match snapshots.entry(evidence.snapshot.as_str()) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let input = &registry.inputs[&evidence.snapshot];
                    let sources = array(&input["sources"])?
                        .iter()
                        .filter(|source| source["document"] == document)
                        .filter_map(|source| source["id"].as_str())
                        .collect();
                    entry.insert((input["revisions"][document] == revision, sources))
                }
            };
            if sources.contains(evidence.span.source.as_str()) {
                if *current {
                    references
                        .entry(evidence.span.source.clone())
                        .or_default()
                        .insert(id.clone());
                } else {
                    stale.insert(id.clone());
                }
            }
        }
    }
    if !stale.is_empty() {
        changes.push(json!({"path":"/registry/evidence","kind":"stale_evidence","before":[],"after":[],
            "review_required":true,"correspondence":"requires_confirmation","affected_entries":stale}));
    }
    if changes.is_empty() {
        return Ok(());
    }
    let mut by_heading: BTreeMap<String, Vec<&Unit>> = BTreeMap::new();
    if changes.iter().any(|change| {
        change["review_required"] == true
            && (change["before"]
                .as_array()
                .is_some_and(|values| !values.is_empty())
                || change["after"]
                    .as_array()
                    .is_some_and(|values| !values.is_empty()))
    }) {
        for unit in old {
            if let Some(headings) = unit.position["headings"].as_array() {
                for length in 0..=headings.len() {
                    by_heading
                        .entry(serde_json::to_string(&headings[..length])?)
                        .or_default()
                        .push(unit);
                }
            }
        }
    }
    let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (id, entry) in &registry.entries {
        if !matches!(entry.status, crate::registry::Status::Retired) {
            for target in entry.requirements.iter().chain(&entry.related) {
                dependents.entry(target).or_default().push(id);
            }
        }
    }
    for change in changes {
        let mut affected: BTreeSet<String> = if change["kind"] == "stale_evidence" {
            array(&change["affected_entries"])?
                .iter()
                .map(|v| Ok(string(v)?.to_owned()))
                .collect::<Result<_>>()?
        } else {
            BTreeSet::new()
        };
        let mut ids: BTreeSet<String> = array(&change["before"])?
            .iter()
            .map(|u| Ok(string(&u["source"])?.to_owned()))
            .collect::<Result<_>>()?;
        if change["review_required"] == true {
            // New or changed content also calls for review of claims in the same section.
            for candidate in array(&change["after"])?
                .iter()
                .chain(array(&change["before"])?)
            {
                if let Some(scope) = candidate["position"]["headings"].as_array()
                    && let Some(units) = by_heading.get(&serde_json::to_string(scope)?)
                {
                    ids.extend(units.iter().map(|unit| unit.id.clone()));
                }
            }
        }
        for id in ids {
            if let Some(entries) = references.get(&id) {
                affected.extend(entries.iter().cloned());
            }
        }
        let direct = affected.clone();
        let mut pending: Vec<String> = affected.iter().cloned().collect();
        while let Some(id) = pending.pop() {
            if let Some(entries) = dependents.get(id.as_str()) {
                for entry in entries {
                    if affected.insert((*entry).to_owned()) {
                        pending.push((*entry).to_owned());
                    }
                }
            }
        }
        change["affected_entries"] = json!(affected);
        change["direct_entries"] = json!(direct);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Entry;

    /// A paragraph on line `line` of a text original under `headings`;
    /// empty text is a blank cell.
    fn cell(text: &str, headings: &[&str], line: usize) -> Value {
        json!({"value":text,"type":"string","address":format!("A{line}"),
            "position":{"kind":"paragraph","headings":headings,"columns":[],"line_start":line,
                "line_end":line,"byte_start":line * 100,"byte_end":line * 100 + text.len()}})
    }

    /// The extraction of document `doc` from an original of hash `original`.
    fn extraction(original: &str, cells: Vec<Value>) -> Extraction {
        Extraction::from_value(json!({"document_id":"doc","source":{"sha256":original},
            "sheets":[{"cells":cells}]}))
        .unwrap()
    }

    /// The source ID of cell `index` of the first sheet of `doc`.
    fn unit(index: usize) -> String {
        hash(&encoded(&json!([
            "doc",
            format!("/sheets/0/cells/{index}/value")
        ])))
    }

    fn changes(before: &Extraction, after: &Extraction, registry: Option<&Registry>) -> Vec<Value> {
        compare(before, after, registry).unwrap()["changes"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn kinds(changes: &[Value]) -> Vec<&str> {
        changes
            .iter()
            .map(|c| c["kind"].as_str().unwrap())
            .collect()
    }

    fn entry(
        id: &str,
        status: &str,
        quoted: &[&str],
        snapshot: &str,
        requirements: &[&str],
    ) -> Entry {
        let evidence: Vec<_> = quoted
            .iter()
            .map(|source| json!({"snapshot":snapshot,"span":{"source":source,"start":0,"end":1,"quote":"x"}}))
            .collect();
        serde_json::from_value(
            json!({"id":id,"name":id,"category":"specification","module":"test",
            "status":status,"subject":id,"property":"rule","condition":{"basis":"unspecified"},
            "value":{"kind":"text","text":"rule"},"statement":"rule","acceptance":[],
            "requirements":requirements,"related":[],"evidence":evidence,"approval":null}),
        )
        .unwrap()
    }

    /// A registry of `entries` whose one snapshot holds the sources `sources`
    /// of `doc` at the revision of the extraction `of`, and its key.
    fn registry(
        of: &Extraction,
        sources: &[String],
        entries: Vec<(&str, &str, Vec<&str>, Vec<&str>)>,
    ) -> Registry {
        let input = json!({"revisions":{"doc":crate::extraction::hash(of).unwrap()},
            "sources":sources.iter().map(|id| json!({"id":id,"document":"doc"})).collect::<Vec<_>>()});
        let snapshot = hash(&encoded(&input));
        Registry {
            manifest: serde_json::from_value(json!({"schema_version":1,"project":"test","revision":1,
                "parent":null,"modules":{},"open_issues":[],"records":{},"evidence":[],"archives":{},
                "issued":[],"last_change":{"revision":1,"parent":null,"actor":"test","reason":"test",
                "changed":[],"impacted":[],"approved":[],"aliases":{},"resolved_issues":{}}}))
            .unwrap(),
            entries: entries
                .into_iter()
                .map(|(id, status, quoted, requirements)| {
                    (id.to_owned(), entry(id, status, &quoted, &snapshot, &requirements))
                })
                .collect(),
            inputs: BTreeMap::from([(snapshot, input)]),
            archives: BTreeMap::new(),
        }
    }

    #[test]
    fn the_same_original_is_not_compared_and_the_policy_is_stated() {
        let before = extraction("one", vec![cell("first", &["A"], 1)]);
        let after = extraction("one", vec![cell("changed", &["A"], 1)]);
        let report = compare(&before, &after, None).unwrap();
        assert_eq!(report["kind"], "source_impact");
        assert_eq!(report["changes"], json!([]));
        assert!(
            report["policy"]
                .as_str()
                .unwrap()
                .contains("never rewritten or transferred automatically")
        );
    }

    #[test]
    fn text_in_the_same_place_of_another_original_is_no_change() {
        let cells = || vec![cell("first", &["A"], 1), cell("second", &["A"], 2)];
        assert!(
            changes(
                &extraction("one", cells()),
                &extraction("two", cells()),
                None
            )
            .is_empty()
        );
    }

    #[test]
    fn added_and_removed_text_is_confirmed_and_calls_for_review() {
        let short = extraction("one", vec![cell("first", &["A"], 1)]);
        let long = extraction(
            "two",
            vec![cell("first", &["A"], 1), cell("new", &["B"], 2)],
        );
        let added = changes(&short, &long, None);
        assert_eq!(kinds(&added), ["added"]);
        assert_eq!(added[0]["path"], json!(format!("/sources/{}", unit(1))));
        assert_eq!(added[0]["before"], json!([]));
        assert_eq!(added[0]["after"][0]["text"], "new");
        assert_eq!(added[0]["correspondence"], "confirmed");
        assert_eq!(added[0]["review_required"], true);
        let removed = changes(&long, &short, None);
        assert_eq!(kinds(&removed), ["removed"]);
        assert_eq!(removed[0]["before"][0]["source"], json!(unit(1)));
        assert_eq!(removed[0]["review_required"], true);
    }

    /// Blank cells are no text to compare, but they count in a cell's place:
    /// one inserted before a paragraph gives it another source ID.
    #[test]
    fn text_given_another_source_id_by_a_blank_cell_is_moved_without_review() {
        let before = extraction("one", vec![cell("first", &["A"], 1)]);
        let after = extraction("two", vec![cell("", &["A"], 1), cell("first", &["A"], 1)]);
        let moved = changes(&before, &after, None);
        assert_eq!(kinds(&moved), ["moved"]);
        assert_eq!(moved[0]["before"][0]["source"], json!(unit(0)));
        assert_eq!(moved[0]["after"][0]["source"], json!(unit(1)));
        assert_eq!(moved[0]["correspondence"], "confirmed");
        assert_eq!(moved[0]["review_required"], false);
    }

    #[test]
    fn the_same_text_under_another_heading_is_confirmed_but_reviewed() {
        let before = extraction("one", vec![cell("first", &["A"], 1)]);
        let after = extraction("two", vec![cell("first", &["B"], 1)]);
        let changed = changes(&before, &after, None);
        assert_eq!(kinds(&changed), ["context_changed"]);
        assert_eq!(changed[0]["correspondence"], "confirmed");
        assert_eq!(changed[0]["review_required"], true);
    }

    /// Two changed paragraphs in one place could each be either one's
    /// revision: neither is paired with a guess.
    #[test]
    fn several_changed_texts_in_one_place_are_reported_together_unpaired() {
        let before = extraction("one", vec![cell("x", &["A"], 1), cell("y", &["A"], 2)]);
        let after = extraction("two", vec![cell("a", &["A"], 1), cell("b", &["A"], 2)]);
        let changed = changes(&before, &after, None);
        assert_eq!(kinds(&changed), ["ambiguous"]);
        assert_eq!(changed[0]["before"].as_array().unwrap().len(), 2);
        assert_eq!(changed[0]["after"].as_array().unwrap().len(), 2);
        assert_eq!(changed[0]["correspondence"], "requires_confirmation");
        assert_eq!(changed[0]["review_required"], true);
    }

    #[test]
    fn records_quoting_changed_text_and_records_depending_on_them_are_affected() {
        let before = extraction(
            "one",
            vec![cell("limit 5", &["A"], 1), cell("other", &["B"], 2)],
        );
        let after = extraction(
            "two",
            vec![cell("limit 3", &["A"], 1), cell("other", &["B"], 2)],
        );
        let r = registry(
            &before,
            &[unit(0), unit(1)],
            vec![
                ("SPEC-000001", "approved", vec![unit(0).as_str()], vec![]),
                ("SPEC-000002", "proposed", vec![], vec!["SPEC-000001"]),
                ("SPEC-000003", "proposed", vec![], vec!["SPEC-000002"]),
                ("SPEC-000004", "retired", vec![], vec!["SPEC-000001"]),
                ("SPEC-000005", "retired", vec![unit(0).as_str()], vec![]),
                ("SPEC-000006", "proposed", vec![unit(1).as_str()], vec![]),
            ],
        );
        let unchanged = serde_json::to_value(&r.entries).unwrap();
        let inputs = r.inputs.clone();
        let changed = changes(&before, &after, Some(&r));
        assert_eq!(kinds(&changed), ["modified_candidate"]);
        assert_eq!(changed[0]["correspondence"], "requires_confirmation");
        assert_eq!(changed[0]["direct_entries"], json!(["SPEC-000001"]));
        assert_eq!(
            changed[0]["affected_entries"],
            json!(["SPEC-000001", "SPEC-000002", "SPEC-000003"])
        );
        assert_eq!(serde_json::to_value(&r.entries).unwrap(), unchanged);
        assert_eq!(r.inputs, inputs);
    }

    /// A move does not change what the text says, so only the records
    /// quoting it are named; a change of text also calls for review of the
    /// records quoting the rest of its section.
    #[test]
    fn changed_text_reaches_its_section_but_moved_text_only_its_own_records() {
        let before = extraction(
            "one",
            vec![cell("first", &["A"], 1), cell("second", &["A"], 2)],
        );
        let r = registry(
            &before,
            &[unit(0), unit(1)],
            vec![
                ("SPEC-000001", "proposed", vec![unit(0).as_str()], vec![]),
                ("SPEC-000002", "proposed", vec![unit(1).as_str()], vec![]),
            ],
        );
        let moved = extraction(
            "two",
            vec![
                cell("first", &["A"], 1),
                cell("", &["A"], 2),
                cell("second", &["A"], 2),
            ],
        );
        let report = changes(&before, &moved, Some(&r));
        assert_eq!(kinds(&report), ["moved"]);
        assert_eq!(report[0]["affected_entries"], json!(["SPEC-000002"]));
        let edited = extraction(
            "two",
            vec![cell("first", &["A"], 1), cell("second, revised", &["A"], 2)],
        );
        let report = changes(&before, &edited, Some(&r));
        assert_eq!(kinds(&report), ["modified_candidate"]);
        assert_eq!(
            report[0]["direct_entries"],
            json!(["SPEC-000001", "SPEC-000002"])
        );
    }

    /// Text added outside any heading belongs to the whole document, so
    /// every record quoting the document is reviewed.
    #[test]
    fn text_added_outside_any_section_affects_every_record_quoting_the_document() {
        let before = extraction(
            "one",
            vec![cell("first", &["A"], 1), cell("second", &["B"], 2)],
        );
        let after = extraction(
            "two",
            vec![
                cell("first", &["A"], 1),
                cell("second", &["B"], 2),
                cell("preface", &[], 3),
            ],
        );
        let r = registry(
            &before,
            &[unit(0), unit(1)],
            vec![
                ("SPEC-000001", "proposed", vec![unit(0).as_str()], vec![]),
                ("SPEC-000002", "proposed", vec![unit(1).as_str()], vec![]),
            ],
        );
        let report = changes(&before, &after, Some(&r));
        assert_eq!(kinds(&report), ["added"]);
        assert_eq!(
            report[0]["affected_entries"],
            json!(["SPEC-000001", "SPEC-000002"])
        );
    }

    /// Records quoting this document in a capture of another version of it
    /// are reported as such rather than matched to this version's text.
    #[test]
    fn records_quoting_another_version_are_stale_with_their_dependents() {
        let before = extraction("one", vec![cell("first", &["A"], 1)]);
        let mut r = registry(
            &before,
            &[unit(0)],
            vec![
                ("SPEC-000001", "proposed", vec![unit(0).as_str()], vec![]),
                ("SPEC-000002", "proposed", vec![], vec!["SPEC-000001"]),
            ],
        );
        let report = changes(&before, &before, Some(&r));
        assert!(report.is_empty(), "{report:?}");
        for input in r.inputs.values_mut() {
            input["revisions"]["doc"] = json!("0".repeat(64));
        }
        let report = changes(&before, &before, Some(&r));
        assert_eq!(kinds(&report), ["stale_evidence"]);
        assert_eq!(report[0]["path"], "/registry/evidence");
        assert_eq!(report[0]["correspondence"], "requires_confirmation");
        assert_eq!(report[0]["review_required"], true);
        assert_eq!(report[0]["direct_entries"], json!(["SPEC-000001"]));
        assert_eq!(
            report[0]["affected_entries"],
            json!(["SPEC-000001", "SPEC-000002"])
        );
    }
}
