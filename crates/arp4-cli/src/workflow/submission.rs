use super::*;

/// The names of `expected` missing in `given`, the first of many.
pub(super) fn left_out(expected: &BTreeSet<String>, given: &BTreeSet<String>) -> String {
    const NAMED: usize = 50;
    let missing: Vec<&str> = expected.difference(given).map(String::as_str).collect();
    let named = missing[..missing.len().min(NAMED)].join(", ");
    match missing.len().saturating_sub(NAMED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

impl Workflow {
    pub(super) fn validate(&self, task: &Task, value: &Value) -> Result<()> {
        obj(value)?;
        // Validate against the branch of the schema the task shows, so that a
        // reply is refused with the diagnostics of the contract it was given.
        let schema = if matches!(task.stage, Stage::Extract | Stage::Repair) {
            let full = self.reply_schema(task);
            let mut branch =
                full["oneOf"][usize::from(value.get("request_tables").is_some())].clone();
            branch["$defs"] = full["$defs"].clone();
            branch
        } else {
            self.reply_schema(task)
        };
        let errors = crate::semantic_contract::errors(&schema, value)?;
        if !errors.is_empty() {
            return Err(crate::data::Rejection(
                json!({"code":"reply_validation_failed","diagnostics":errors}),
            )
            .into());
        }
        if task.stage == Stage::Extract && value.get("request_tables").is_some() {
            self.expand_extraction(task, value)?;
            return Ok(());
        }
        if task.stage == Stage::Restructure {
            self.restructure_candidate(task, value)?;
            return Ok(());
        }
        if task.stage == Stage::Link {
            self.linked_candidate(task, value)?;
            return Ok(());
        }
        if task.stage == Stage::Repair {
            let base = self.artifact(&task.base)?;
            let scope = self.artifact(&task.scope)?;
            if value.get("request_tables").is_some() {
                patch::expand(
                    &base,
                    &scope,
                    &self.artifact(&task.packet)?,
                    &self.artifact(&task.context)?,
                    value,
                )?;
            } else {
                let candidate = patch::apply(&base, &scope, value)?;
                self.validate_reply(&candidate)?;
                let mut next = self.state.replies.clone();
                next[s(&candidate["document"])?] = json!(self.store.put_json(&candidate)?);
                self.validate_replies(&next)?;
            }
            return Ok(());
        }
        let packet = self.artifact(&task.packet)?;
        ensure!(
            value["packet"] == packet["packet"] && value["document"] == packet["document"],
            "reply packet/document mismatch"
        );
        if task.stage == Stage::Extract {
            extraction::validate_scope(value, &packet)?;
            let mut full = value.clone();
            if let Some(parent) = packet.get("parent_packet") {
                full["packet"] = parent.clone();
            }
            self.validate_reply(&full)?;
            let mut pending = self.state.tasks.clone();
            for candidate in &mut pending {
                if candidate.id == task.id {
                    candidate.state = TaskState::Complete;
                    candidate.reply = Some(self.store.put_json(value)?);
                }
            }
            if pending.iter().all(|t| t.state == TaskState::Complete)
                && pending.iter().all(|t| {
                    self.artifact(&t.reply)
                        .is_ok_and(|r| r.get("request_tables").is_none())
                })
            {
                self.extraction_candidate(&pending)?;
            }
        }
        if task.stage == Stage::Review || task.stage == Stage::GlobalReview {
            ensure!(
                obj(value)?.keys().all(|k| [
                    "packet", "document", "sheet", "scope", "audits", "findings"
                ]
                .contains(&k.as_str()))
                    && value["sheet"] == packet["sheet"]
                    && value["scope"] == packet["scope"],
                "invalid review shape or scope"
            );
            let findings = arr(&value["findings"])?;
            let mut expected = BTreeSet::new();
            if let Some(rows) = packet["sources"]["rows"].as_array() {
                for r in rows {
                    expected.insert(s(&r[0])?.to_owned());
                }
            }
            let confirmation = self.confirmation_context(task)?;
            if let Some(required) = confirmation["required_sources"].as_array() {
                expected = required
                    .iter()
                    .map(|v| s(v).map(str::to_owned))
                    .collect::<Result<_>>()?;
            }
            let mut seen = BTreeSet::new();
            for group in arr(&value["audits"])? {
                ensure!(
                    obj(group)?.len() == 2
                        && !crate::data::blank(s(&group["rationale"])?)
                        && !arr(&group["sources"])?.is_empty(),
                    "invalid source audit"
                );
                for source in arr(&group["sources"])? {
                    let source = s(source)?.to_owned();
                    ensure!(
                        expected.contains(&source),
                        "duplicate or out-of-scope audit: {source} is not among the sources to audit"
                    );
                    ensure!(
                        seen.insert(source.clone()),
                        "duplicate or out-of-scope audit: {source} is audited twice"
                    );
                }
            }
            ensure!(
                findings.iter().any(|f| f["action"] != "improvement") || seen == expected,
                "successful review must audit every source: audits leave out {}",
                left_out(&expected, &seen)
            );
        }
        Ok(())
    }
    pub(super) fn submit(&mut self, id: &str, value: &Value, attribution: &Value) -> Result<()> {
        let i = self.index(id)?;
        ensure!(
            matches!(
                self.state.tasks[i].state,
                TaskState::Pending | TaskState::Failed
            ),
            "task already complete or running; recover running tasks first"
        );
        let task = self.state.tasks[i].clone();
        let submitted = value;
        let value = &self.complete_reply(&task, value.clone())?;
        self.check_draft_identity(&task, value)?;
        let mut attribution = attribution.clone();
        if submitted.get("draft").is_some() {
            attribution["correction"] = json!(self.store.put_json(submitted)?);
        }
        let validation = self.validate(&task, value);
        self.record_submission(
            &json!(task),
            value,
            &attribution,
            validation.is_ok(),
            validation.as_ref().err().map(|e| format!("{e:#}")),
        )?;
        if let Err(error) = validation {
            self.state.tasks[i].rejected_reply = Some(self.store.put_json(value)?);
            self.retain_draft(i, value)?;
            self.register_transport_refs()?;
            let mut diagnostics = quality::diagnostic(&error);
            diagnostics["draft"] = self.draft_info(&self.state.tasks[i])?["revision"].clone();
            diagnostics["next_action"] = json!(
                "Read draft and previous_error; submit only changed fields with the current draft revision, or submit a complete corrected reply. The draft is not accepted; the entire merged reply will be checked."
            );
            let error: anyhow::Error = crate::data::Rejection(diagnostics.clone()).into();
            self.state.tasks[i].error = Some(format!("{error:#}"));
            self.state.tasks[i].diagnostics = diagnostics;
            self.save()?;
            return Err(error);
        }
        self.state.tasks[i].reply = Some(self.store.put_json(value)?);
        self.state.tasks[i].state = TaskState::Complete;
        self.clear_task_failure(i);
        self.unblock();
        if task.stage == Stage::Extract && value.get("request_tables").is_none() {
            self.state.extraction_cache[id] = json!(self.state.tasks[i].reply);
        }
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::transitions::tests::{Run, extracted, extraction};

    fn message(result: Result<()>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    /// A run at its reviews, with the document review first.
    fn reviewing() -> (Run, Task) {
        let run = extracted(false);
        let task = run
            .tasks()
            .into_iter()
            .find(|task| task.stage == Stage::Review)
            .unwrap();
        (run, task)
    }

    #[test]
    fn a_saved_or_running_task_takes_no_other_reply() {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        run.save(&task, &extraction("doc", false)).unwrap();
        let submissions = run.flow.state.submissions.len();
        assert_eq!(
            message(run.save(&task, &extraction("doc", true))),
            "task already complete or running; recover running tasks first"
        );
        run.flow.state.tasks[0].state = TaskState::Running;
        assert!(run.save(&task, &extraction("doc", false)).is_err());
        assert_eq!(run.flow.state.submissions.len(), submissions);
    }

    #[test]
    fn an_accepted_extraction_completes_its_task_and_is_cached_by_it() {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        run.save(&task, &extraction("doc", false)).unwrap();
        let saved = &run.flow.state.tasks[0];
        assert_eq!(saved.state, TaskState::Complete);
        assert_eq!(
            run.flow.state.extraction_cache[&task.id],
            json!(saved.reply)
        );
        let reply = run.object(&saved.reply);
        // The packet and document left out are filled from the task.
        assert_eq!(reply["document"], "doc");
        assert_eq!(reply["packet"], run.object(&task.packet)["packet"]);
        let entry = run.flow.state.submissions.last().unwrap();
        assert_eq!(entry["accepted"], true);
        assert_eq!(entry["task"], json!(task.id));
        assert_eq!(entry["actor"], "test");
        // What was saved is what a later command reads.
        let state = WorkflowState::decode(run.flow.store.load().unwrap()).unwrap();
        assert_eq!(state.tasks[0].state, TaskState::Complete);
    }

    #[test]
    fn a_rejected_reply_is_recorded_and_leaves_the_task_open() {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        let mut reply = extraction("doc", false);
        reply["items"][0]["evidence"] = json!(["s9"]);
        let error = run.save(&task, &reply).unwrap_err();
        let diagnostics = crate::data::rejection(&error).unwrap().clone();
        assert_eq!(diagnostics["code"], "reply_validation_failed");
        assert!(
            diagnostics["next_action"]
                .as_str()
                .unwrap()
                .contains("current draft revision")
        );
        let saved = &run.flow.state.tasks[0];
        assert_eq!(saved.state, TaskState::Pending);
        assert!(saved.reply.is_none());
        assert!(saved.rejected_reply.is_some());
        assert!(saved.error.is_some());
        assert_eq!(saved.diagnostics, diagnostics);
        assert!(
            run.flow
                .state
                .extraction_cache
                .as_object()
                .unwrap()
                .is_empty()
        );
        let entry = run.flow.state.submissions.last().unwrap();
        assert_eq!(entry["accepted"], false);
        assert!(entry["error"].is_string());
        // The rejection is saved, so a reader sees it after the command fails.
        let state = WorkflowState::decode(run.flow.store.load().unwrap()).unwrap();
        assert_eq!(state.tasks[0].diagnostics, diagnostics);
        // A corrected reply then clears what the rejection left.
        run.save(&task, &extraction("doc", false)).unwrap();
        let saved = &run.flow.state.tasks[0];
        assert_eq!(saved.state, TaskState::Complete);
        assert!(saved.error.is_none() && saved.rejected_reply.is_none());
        assert!(saved.diagnostics.is_null() && saved.draft.is_none());
    }

    #[test]
    fn a_reply_breaking_the_schema_is_rejected_with_its_diagnostics() {
        let run = Run::started();
        let task = run.tasks()[0].clone();
        let mut reply = run
            .flow
            .complete_reply(&task, extraction("doc", false))
            .unwrap();
        reply["unexpected"] = json!(true);
        let error = run.flow.validate(&task, &reply).unwrap_err();
        let rejection = crate::data::rejection(&error).unwrap();
        assert_eq!(rejection["code"], "reply_validation_failed");
        assert!(!rejection["diagnostics"].as_array().unwrap().is_empty());
        assert!(run.flow.validate(&task, &json!([])).is_err());
    }

    #[test]
    fn a_review_of_another_packet_is_refused() {
        let (run, task) = reviewing();
        let mut reply = run
            .flow
            .complete_reply(&task, run.review(&task, json!([])))
            .unwrap();
        run.flow.validate(&task, &reply).unwrap();
        reply["packet"] = json!("0".repeat(64));
        assert_eq!(
            message(run.flow.validate(&task, &reply)),
            "reply packet/document mismatch"
        );
    }

    #[test]
    fn a_review_audits_each_source_of_its_packet_once() {
        let (run, task) = reviewing();
        let complete = |audits: Value, findings: Value| {
            run.flow
                .complete_reply(
                    &task,
                    json!({"document":"doc","audits":audits,"findings":findings}),
                )
                .unwrap()
        };
        let audit = |sources: &[&str]| json!([{"sources":sources,"rationale":"Checked"}]);
        assert_eq!(
            message(
                run.flow
                    .validate(&task, &complete(audit(&["s1", "s2", "s9"]), json!([])))
            ),
            "duplicate or out-of-scope audit: s9 is not among the sources to audit"
        );
        let twice = json!([{"sources":["s1"],"rationale":"Checked"},{"sources":["s1","s2"],"rationale":"Again"}]);
        assert_eq!(
            message(run.flow.validate(&task, &complete(twice, json!([])))),
            "duplicate or out-of-scope audit: s1 is audited twice"
        );
        assert_eq!(
            message(
                run.flow
                    .validate(&task, &complete(audit(&["s1"]), json!([])))
            ),
            "successful review must audit every source: audits leave out s2"
        );
        let improvement =
            json!([{"message":"shorter name","items":["doc/a"],"action":"improvement"}]);
        assert_eq!(
            message(
                run.flow
                    .validate(&task, &complete(audit(&["s1"]), improvement))
            ),
            "successful review must audit every source: audits leave out s2"
        );
        // A review that reports a defect need not have audited every source.
        let defect = json!([{"message":"wrong state","items":["doc/a"],"action":"field_repair"}]);
        run.flow
            .validate(&task, &complete(audit(&["s1"]), defect))
            .unwrap();
        run.flow
            .validate(&task, &complete(audit(&["s1", "s2"]), json!([])))
            .unwrap();
    }

    #[test]
    fn a_repair_is_checked_against_the_base_it_was_given() {
        let run = extracted(true);
        let task = run.tasks()[0].clone();
        assert_eq!(task.stage, Stage::Repair);
        let valid = run
            .flow
            .complete_reply(
                &task,
                json!({"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]}),
            )
            .unwrap();
        run.flow.validate(&task, &valid).unwrap();
        // A key outside the scope of the repair is refused.
        let outside = run
            .flow
            .complete_reply(&task, json!({"changes":[{"key":"b","set":{"name":"B"}}]}))
            .unwrap();
        assert!(run.flow.validate(&task, &outside).is_err());
        let mut stale = valid.clone();
        stale["base"] = json!("0".repeat(64));
        assert!(run.flow.validate(&task, &stale).is_err());
    }
}
