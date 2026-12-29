use super::*;

pub(super) fn original_findings(entry: &Value) -> Vec<&Value> {
    entry
        .get("finding")
        .into_iter()
        .chain(
            entry["findings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|finding| finding.get("finding")),
        )
        .collect()
}

impl Workflow {
    /// One view of open concerns for status, reviewers and decision drafts.
    /// Storage provenance stays separate; being absent from `unresolved` never
    /// makes a reviewer's manual-triage finding disappear from this view.
    pub(super) fn concerns(
        &self,
        document: Option<&str>,
        diagnostics: &[Value],
    ) -> Result<Vec<Value>> {
        Ok(self
            .concern_rows(diagnostics)?
            .into_iter()
            .filter(|row| Self::concerns_document(row, document))
            .collect())
    }
    /// The concerns of `rows` that [`Self::concerns`] lists for `document`.
    pub(super) fn concerns_of(rows: &[Value], document: Option<&str>) -> Vec<Value> {
        rows.iter()
            .filter(|row| Self::concerns_document(row, document))
            .cloned()
            .collect()
    }
    /// Every concern, before they are sorted out by document.
    pub(super) fn concern_rows(&self, diagnostics: &[Value]) -> Result<Vec<Value>> {
        fn add(
            rows: &mut BTreeMap<String, Value>,
            value: &Value,
            finding: bool,
            decision: bool,
            reason: Option<&str>,
        ) {
            if value["code"] == "missing_semantic_audit" {
                return;
            }
            let originals = original_findings(value);
            if !originals.is_empty() {
                for original in originals {
                    add(rows, original, true, decision, reason);
                }
                return;
            }
            if let Some(diagnostic) = value.get("diagnostic") {
                let mut diagnostic = diagnostic.clone();
                for key in ["item", "document"] {
                    if diagnostic.get(key).is_none()
                        && let Some(v) = value.get(key)
                    {
                        diagnostic[key] = v.clone();
                    }
                }
                add(rows, &diagnostic, false, decision, reason);
                return;
            }
            let action = if finding {
                &value["action"]
            } else {
                &value["repair"]["action"]
            };
            let status = if action == "improvement" {
                "improvement"
            } else if decision
                || ["manual_triage", "original_inspection", "validator_support"]
                    .iter()
                    .any(|a| action == *a)
            {
                "needs_decision"
            } else {
                "open"
            };
            let key = if finding {
                finding_signature(value)
            } else {
                if let Some(item) = value["item"].as_str() {
                    diagnostic_signature(&value["code"], item)
                } else {
                    json!([
                        value["code"],
                        value["repair"]["items"],
                        value["source"],
                        value["document"]
                    ])
                    .to_string()
                }
            };
            let field = if finding { "finding" } else { "diagnostic" };
            let row = rows.entry(key.clone()).or_insert_with(
                || json!({"id":hash(key.as_bytes()),"status":status,field:value,"reasons":[]}),
            );
            if status == "needs_decision" {
                row["status"] = json!(status);
            }
            if let Some(reason) = reason.filter(|s| !s.is_empty()) {
                let reasons = row["reasons"].as_array_mut().unwrap();
                if !reasons.contains(&json!(reason)) {
                    reasons.push(json!(reason));
                }
            }
        }
        let mut rows = BTreeMap::new();
        let terminal = self.state.status == WorkflowStatus::NeedsDecision
            || self.state.escalation["reason"] == "round_limit";
        for finding in self.findings() {
            add(&mut rows, &finding, true, terminal, None);
        }
        for diagnostic in diagnostics {
            add(&mut rows, diagnostic, false, terminal, None);
        }
        for deferred in self.state.deferred.as_array().into_iter().flatten() {
            let action = &deferred["repair"]["action"];
            // A scoped restructuring is still executable even if its wrapper
            // originated as a non-field-repair review finding.
            let structural = deferred["finding"]["action"] == "scoped_restructure";
            let decision =
                !structural && action != "scoped_restructure" && action != "field_repair";
            add(
                &mut rows,
                deferred,
                false,
                terminal || decision,
                deferred["reason"].as_str(),
            );
        }
        for unresolved in self.unresolved()? {
            add(
                &mut rows,
                &unresolved,
                false,
                true,
                unresolved["reason"].as_str(),
            );
        }
        Ok(rows.into_values().collect())
    }
    /// Whether [`Self::concerns`] lists the concern `row` for `document`;
    /// without a document, it lists every one.
    fn concerns_document(row: &Value, document: Option<&str>) -> bool {
        let Some(document) = document else {
            return true;
        };
        let value = row.get("finding").unwrap_or(&row["diagnostic"]);
        let mut docs = BTreeSet::new();
        if let Some(doc) = value["document"].as_str() {
            docs.insert(doc.to_owned());
        }
        for id in value["items"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(value["repair"]["items"].as_array().into_iter().flatten())
            .chain(value.get("item"))
        {
            if let Some((doc, _)) = id.as_str().and_then(|id| id.rsplit_once('/')) {
                docs.insert(doc.to_owned());
            }
        }
        for doc in value["repair"]["documents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            docs.insert(doc.to_owned());
        }
        docs.is_empty() || docs.contains(document)
    }

    pub(super) fn findings(&self) -> Vec<Value> {
        self.state.findings.as_array().cloned().unwrap_or_default()
    }
    /// Findings and diagnostics a repair returned without changes, with the
    /// submitter's reason. They are not reissued as repair tasks and stay listed
    /// until the affected items change or a human corrects the extraction.
    /// Kept as an object: every command reads the workflow state, and the list
    /// can hold every diagnostic of a large extraction.
    pub(super) fn unresolved(&self) -> Result<Vec<Value>> {
        match self.state.unresolved.as_str() {
            Some(digest) => Ok(arr(&self.store.json(digest)?)?.clone()),
            None => Ok(Vec::new()),
        }
    }
    fn set_unresolved(&mut self, list: &[Value]) -> Result<()> {
        self.state.unresolved = json!(self.store.put_json(&json!(list))?);
        Ok(())
    }
    /// Identity of an entry in `unresolved`: a review finding by its signature,
    /// a machine diagnostic by code and item.
    pub(super) fn unresolved_signature(entry: &Value) -> String {
        if let Some(finding) = entry.get("finding") {
            finding_signature(finding)
        } else {
            diagnostic_signature(&entry["code"], entry["item"].as_str().unwrap_or(""))
        }
    }
    /// Adds entries in order, counting a repeated one as another report. The list
    /// is read and stored once for all of them.
    pub(super) fn note_unresolved(&mut self, entries: Vec<Value>) -> Result<()> {
        let mut list = self.unresolved()?;
        // The first entry of each signature, looked up rather than found by
        // signing every entry again for each one added.
        let mut at: foldhash::HashMap<String, usize> = foldhash::HashMap::default();
        for (index, entry) in list.iter().enumerate() {
            at.entry(Self::unresolved_signature(entry)).or_insert(index);
        }
        for entry in entries {
            let signature = Self::unresolved_signature(&entry);
            if let Some(&index) = at.get(&signature) {
                let existing = &mut list[index];
                existing["reports"] = json!(existing["reports"].as_u64().unwrap_or(1) + 1);
                existing["reason"] = entry["reason"].clone();
            } else {
                at.insert(signature, list.len());
                list.push(entry);
            }
        }
        self.set_unresolved(&list)
    }
    /// A declined record is void once any of its items changed: the next review
    /// judges the new content, and repair may be asked again.
    pub(super) fn prune_unresolved(&mut self, bases: &BTreeMap<String, Value>) -> Result<()> {
        let mut fingerprints = BTreeMap::new();
        for (doc, base) in bases {
            for item in arr(&base["items"])? {
                fingerprints.insert(
                    format!("{doc}/{}", s(&item["key"])?),
                    patch::fingerprint(item),
                );
            }
        }
        let before = self.unresolved()?;
        let kept: Vec<Value> = before
            .iter()
            .filter(|entry| {
                if let Some(recorded) = entry["bases"].as_object() {
                    return recorded
                        .iter()
                        .all(|(doc, digest)| self.state.replies[doc] == *digest);
                }
                entry["fingerprints"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .all(|(id, digest)| fingerprints.get(id).is_some_and(|d| *d == *digest))
            })
            .cloned()
            .collect();
        if kept.len() != before.len() {
            self.set_unresolved(&kept)?;
        }
        Ok(())
    }
    pub(super) fn write_unresolved(&self) -> Result<()> {
        let path = self.store.managed("unresolved.json")?;
        let unresolved = self.unresolved()?;
        if unresolved.is_empty() {
            if path.exists() {
                fs::remove_file(path)?;
            }
            return Ok(());
        }
        let mut named = json!(unresolved);
        self.name_sources(&mut named)?;
        store::atomic(
            &path,
            &encode(&json!({"unresolved":named,
            "meaning":"Repair or restructure deferred these findings or diagnostics with a reason. They remain unresolved and are not reissued while their recorded dependencies stay unchanged. Supply the missing information or correct the extraction with update --reply; deferral is not publication approval."})),
        )
    }
    /// Record that repair cannot resolve the current diagnostics for this model.
    /// A changed model or finding set voids the escalation and repair resumes.
    pub(super) fn escalate(&mut self, reason: &str) {
        self.state.escalation =
            json!({"reason":reason,"replies":self.state.replies,"findings":self.findings()});
    }
    pub(super) fn escalated(&self) -> bool {
        let escalation = &self.state.escalation;
        escalation.is_object()
            && escalation["replies"] == self.state.replies
            && escalation["findings"] == json!(self.findings())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::transitions::tests::{Run, input};

    fn run() -> Run {
        Run::new(input(&["doc", "other"], &["A"]), |_| {})
    }

    fn finding(message: &str, items: &[&str], action: &str) -> Value {
        json!({"message":message,"items":items,"action":action})
    }

    /// The concern rows of `flow`, by the status and the message or code of each.
    fn statuses(flow: &Workflow, diagnostics: &[Value]) -> Vec<(String, String)> {
        flow.concern_rows(diagnostics)
            .unwrap()
            .iter()
            .map(|row| {
                let value = row.get("finding").unwrap_or(&row["diagnostic"]);
                let name = value["message"].as_str().or(value["code"].as_str());
                (
                    row["status"].as_str().unwrap().to_owned(),
                    name.unwrap().to_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn original_findings_are_the_entry_s_and_those_it_groups() {
        let one = finding("one", &["doc/a"], "field_repair");
        let two = finding("two", &["doc/b"], "field_repair");
        let entry =
            json!({"finding":one,"findings":[{"finding":two},{"code":"assumed_condition"}]});
        assert_eq!(original_findings(&entry), vec![&one, &two]);
        assert!(original_findings(&json!({"code":"x"})).is_empty());
    }

    #[test]
    fn a_concern_is_open_needs_a_decision_or_is_an_improvement_by_its_action() {
        let mut run = run();
        run.flow.state.findings = json!([
            finding("better", &["doc/a"], "improvement"),
            finding("wrong", &["doc/a"], "field_repair"),
            finding("unclear", &["doc/b"], "manual_triage"),
        ]);
        let diagnostics = [
            json!({"code":"missing_semantic_audit","item":"doc/a"}),
            json!({"code":"assumed_condition","item":"doc/b","repair":{"action":"field_repair"}}),
            json!({"code":"unsupported","item":"doc/c","repair":{"action":"validator_support"}}),
        ];
        let mut rows = statuses(&run.flow, &diagnostics);
        rows.sort();
        assert_eq!(
            rows,
            [
                ("improvement", "better"),
                ("needs_decision", "unclear"),
                ("needs_decision", "unsupported"),
                ("open", "assumed_condition"),
                ("open", "wrong"),
            ]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
        );
    }

    #[test]
    fn once_the_run_ends_every_concern_but_an_improvement_needs_a_decision() {
        for terminal in [
            |state: &mut WorkflowState| state.status = WorkflowStatus::NeedsDecision,
            |state: &mut WorkflowState| state.escalation = json!({"reason":"round_limit"}),
        ] {
            let mut run = run();
            run.flow.state.findings = json!([
                finding("better", &["doc/a"], "improvement"),
                finding("wrong", &["doc/a"], "field_repair"),
            ]);
            terminal(&mut run.flow.state);
            let mut rows = statuses(&run.flow, &[]);
            rows.sort();
            assert_eq!(
                rows,
                [("improvement", "better"), ("needs_decision", "wrong")]
                    .map(|(a, b)| (a.to_owned(), b.to_owned()))
            );
        }
    }

    #[test]
    fn one_finding_reported_twice_is_one_concern_with_each_reason_once() {
        let mut run = run();
        let first = finding("name unclear", &["doc/a"], "field_repair");
        run.flow.state.findings = json!([first]);
        run.flow.state.deferred = json!([
            {"code":"review_finding","finding":finding("the name", &["doc/a"], "field_repair"),
                "reason":"Ask the author","repair":{"action":"manual_triage"}},
            {"code":"review_finding","finding":finding("name again", &["doc/a"], "field_repair"),
                "reason":"Ask the author","repair":{"action":"manual_triage"}},
        ]);
        let rows = run.flow.concern_rows(&[]).unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        // The first report is the one listed; a deferral makes it a decision.
        assert_eq!(rows[0]["finding"], first);
        assert_eq!(rows[0]["status"], "needs_decision");
        assert_eq!(rows[0]["reasons"], json!(["Ask the author"]));
        assert_eq!(
            rows[0]["id"],
            json!(hash(finding_signature(&first).as_bytes()))
        );
    }

    #[test]
    fn a_deferred_restructure_stays_open_and_other_deferrals_need_a_decision() {
        let mut run = run();
        run.flow.state.deferred = json!([
            {"code":"grouped","item":"doc/a","repair":{"action":"scoped_restructure"}},
            {"code":"wrapped","finding":finding("split", &["doc/b"], "scoped_restructure"),
                "repair":{"action":"manual_triage"}},
            {"code":"inspect","item":"doc/c","repair":{"action":"original_inspection"}},
        ]);
        let mut rows = statuses(&run.flow, &[]);
        rows.sort();
        assert_eq!(
            rows,
            [
                ("needs_decision", "inspect"),
                ("open", "grouped"),
                ("open", "split"),
            ]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
        );
    }

    #[test]
    fn a_wrapped_diagnostic_takes_the_item_and_document_of_its_wrapper() {
        let mut run = run();
        run.flow
            .note_unresolved(vec![json!({"code":"assumed_condition","item":"doc/a","document":"doc",
                "reason":"No source","diagnostic":{"code":"assumed_condition","message":"assumed"}})])
            .unwrap();
        let rows = run.flow.concern_rows(&[]).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0]["diagnostic"],
            json!({"code":"assumed_condition","message":"assumed","item":"doc/a","document":"doc"})
        );
        assert_eq!(rows[0]["status"], "needs_decision");
        assert_eq!(rows[0]["reasons"], json!(["No source"]));
    }

    #[test]
    fn concerns_are_listed_for_the_documents_they_name() {
        let mut run = run();
        run.flow.state.findings = json!([
            finding("in doc", &["doc/a"], "field_repair"),
            finding("across", &["doc/a", "other/a"], "field_repair"),
            finding("anywhere", &[], "manual_triage"),
        ]);
        let diagnostics = [
            json!({"code":"named","document":"other","repair":{"action":"field_repair"}}),
            json!({"code":"repaired","repair":{"action":"field_repair","documents":["other"]}}),
        ];
        let names = |document: Option<&str>| -> Vec<String> {
            let mut names: Vec<String> = run
                .flow
                .concerns(document, &diagnostics)
                .unwrap()
                .iter()
                .map(|row| {
                    let value = row.get("finding").unwrap_or(&row["diagnostic"]);
                    value["message"]
                        .as_str()
                        .or(value["code"].as_str())
                        .unwrap()
                        .to_owned()
                })
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(Some("doc")), ["across", "anywhere", "in doc"]);
        assert_eq!(
            names(Some("other")),
            ["across", "anywhere", "named", "repaired"]
        );
        assert_eq!(names(Some("third")), ["anywhere"]);
        assert_eq!(names(None).len(), 5);
        let rows = run.flow.concern_rows(&diagnostics).unwrap();
        assert_eq!(
            Workflow::concerns_of(&rows, Some("doc")),
            run.flow.concerns(Some("doc"), &diagnostics).unwrap()
        );
    }

    #[test]
    fn an_entry_noted_again_counts_another_report_and_takes_the_new_reason() {
        let mut run = run();
        assert!(run.flow.unresolved().unwrap().is_empty());
        let first = json!({"code":"assumed_condition","item":"doc/a","reason":"first"});
        let other = json!({"code":"assumed_condition","item":"doc/b","reason":"other"});
        run.flow
            .note_unresolved(vec![first, other.clone()])
            .unwrap();
        // The list is kept as an object, not in the state itself.
        assert!(run.flow.state.unresolved.is_string());
        run.flow
            .note_unresolved(vec![
                json!({"code":"assumed_condition","item":"doc/a","reason":"second"}),
                json!({"code":"assumed_condition","item":"doc/a","reason":"third"}),
            ])
            .unwrap();
        let list = run.flow.unresolved().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["reports"], 3);
        assert_eq!(list[0]["reason"], "third");
        assert_eq!(list[1], other);
    }

    #[test]
    fn an_unresolved_entry_is_identified_as_a_finding_or_by_code_and_item() {
        let found = finding("x", &["doc/b", "doc/a"], "field_repair");
        assert_eq!(
            Workflow::unresolved_signature(&json!({"code":"repair_declined","finding":found})),
            finding_signature(&found)
        );
        assert_eq!(
            Workflow::unresolved_signature(&json!({"code":"assumed_condition","item":"doc/a"})),
            diagnostic_signature(&json!("assumed_condition"), "doc/a")
        );
    }

    #[test]
    fn a_declined_record_is_dropped_once_its_items_or_bases_change() {
        let mut run = run();
        let item = json!({"key":"a","name":"a"});
        let changed = json!({"key":"a","name":"renamed"});
        run.flow.state.replies = json!({"doc":"1".repeat(64)});
        let kept_by_item = json!({"code":"x","item":"doc/a",
            "fingerprints":{"doc/a":patch::fingerprint(&item)}});
        let kept_by_base = json!({"code":"y","item":"doc/b","bases":{"doc":"1".repeat(64)}});
        let stale_base = json!({"code":"z","item":"doc/c","bases":{"doc":"2".repeat(64)}});
        let missing_item = json!({"code":"w","item":"doc/d",
            "fingerprints":{"doc/d":patch::fingerprint(&item)}});
        run.flow
            .note_unresolved(vec![
                kept_by_item.clone(),
                kept_by_base.clone(),
                stale_base,
                missing_item,
            ])
            .unwrap();
        let bases = BTreeMap::from([("doc".to_owned(), json!({"items":[item]}))]);
        run.flow.prune_unresolved(&bases).unwrap();
        assert_eq!(
            run.flow.unresolved().unwrap(),
            vec![kept_by_item, kept_by_base.clone()]
        );
        let bases = BTreeMap::from([("doc".to_owned(), json!({"items":[changed]}))]);
        run.flow.prune_unresolved(&bases).unwrap();
        assert_eq!(run.flow.unresolved().unwrap(), vec![kept_by_base]);
    }

    #[test]
    fn the_unresolved_file_is_written_while_there_are_entries() {
        let mut run = run();
        let path = run.flow.store.root.join("unresolved.json");
        run.flow.write_unresolved().unwrap();
        assert!(!path.exists());
        run.flow
            .note_unresolved(vec![json!({"code":"x","item":"doc/a","reason":"why"})])
            .unwrap();
        run.flow.write_unresolved().unwrap();
        let written = read(&path).unwrap();
        assert_eq!(written["unresolved"], json!(run.flow.unresolved().unwrap()));
        assert!(
            written["meaning"]
                .as_str()
                .unwrap()
                .contains("update --reply")
        );
        run.flow.state.unresolved = json!(run.flow.store.put_json(&json!([])).unwrap());
        run.flow.write_unresolved().unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn an_escalation_holds_until_the_replies_or_findings_change() {
        let mut run = run();
        assert!(!run.flow.escalated());
        run.flow.state.replies = json!({"doc":"1".repeat(64)});
        run.flow.state.findings = json!([finding("x", &["doc/a"], "field_repair")]);
        run.flow.escalate("repair_no_progress");
        assert_eq!(run.flow.state.escalation["reason"], "repair_no_progress");
        assert!(run.flow.escalated());
        run.flow.state.findings = json!([]);
        assert!(!run.flow.escalated());
        run.flow.escalate("unrepairable");
        assert!(run.flow.escalated());
        run.flow.state.replies = json!({"doc":"2".repeat(64)});
        assert!(!run.flow.escalated());
    }
}
