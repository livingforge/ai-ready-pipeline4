use super::*;

impl Workflow {
    pub(super) fn update(
        &mut self,
        input: Option<PathBuf>,
        replies: Vec<PathBuf>,
        regions: Option<PathBuf>,
        references: Vec<PathBuf>,
    ) -> Result<()> {
        ensure!(
            self.state.status != WorkflowStatus::Complete,
            "completed initial generation is immutable; use registry for canonical updates"
        );
        ensure!(
            !self
                .state
                .tasks
                .iter()
                .any(|t| t.state == TaskState::Running),
            "recover interrupted runs before update"
        );
        let before = self.state.clone();
        let declared = regions
            .as_ref()
            .map(|path| read(path))
            .transpose()?
            .unwrap_or(self.store.json(&self.state.regions)?);
        if let Some(input) = input {
            let input = crate::data::canonicalize(input)?;
            let captured = read(&input)?;
            let current = crate::specifications::load_input(&input)?;
            let previous: crate::specifications::Input =
                serde_json::from_value(self.store.json(&self.state.input)?)?;
            self.state.incremental = json!({});
            self.state.input = self.store.put_json(&captured)?;
            let docs: Vec<String> = obj(&self.state.replies)?.keys().cloned().collect();
            for doc in &docs {
                let keep = if arr(&captured["sources"])?
                    .iter()
                    .any(|s| s["document"] == *doc)
                {
                    let packet = crate::semantic::packet(&current, doc)?;
                    let base = self.store.json(s(&self.state.replies[doc])?)?;
                    let external_changed =
                        incremental::external_changed(&base, &previous, &current)?;
                    let same = base["packet"] == packet["packet"] && !external_changed;
                    if !same && !external_changed && declared.get(doc).is_none() {
                        let old = crate::semantic::packet(&previous, doc)?;
                        if let Some(region) = incremental::plan(&old, &packet, &base)? {
                            self.state.incremental[doc] =
                                json!({"base":self.state.replies[doc],"region":region});
                        }
                    }
                    same
                } else {
                    false
                };
                if !keep {
                    self.state.replies.as_object_mut().unwrap().remove(doc);
                }
            }
        }
        let mut docs = BTreeSet::new();
        for path in replies {
            let reply = command::read_reply(&path)?;
            let input = serde_json::from_value(self.store.json(&self.state.input)?)?;
            let packet = crate::semantic::packet(&input, s(&reply["document"])?)?;
            let reply =
                self.expand_payload(reply, &BTreeSet::from([s(&packet["packet"])?.to_owned()]))?;
            let doc = s(&reply["document"])?;
            ensure!(docs.insert(doc.to_owned()), "duplicate reply");
            self.state.replies[doc] = json!(self.store.put_json(&reply)?);
            if let Some(plans) = self.state.incremental.as_object_mut() {
                plans.remove(doc);
            }
        }
        if let Some(path) = regions {
            self.state.regions = self.store.put_json(&read(&path)?)?;
        }
        if !references.is_empty() {
            self.state.references = self.load_references(&references)?;
        }
        ensure!(
            before.input != self.state.input
                || before.replies != self.state.replies
                || before.regions != self.state.regions
                || before.references != self.state.references,
            "no input changes; failed calls require explicit retry or corrected reply"
        );
        if let Err(error) = self.validate_replies(&self.state.replies) {
            self.state = before;
            return Err(error);
        }
        for (doc, digest) in obj(&self.state.replies)?.clone() {
            if before.replies[&doc] != digest {
                let reply = self.store.json(s(&digest)?)?;
                self.record_submission(
                    &json!({"stage":"update","document":doc,"base":before.replies[&doc]}),
                    &reply,
                    &json!({"actor":"external","reason":"Externally updated extraction","origin":"external"}),
                    true,
                    None,
                )?;
            }
        }
        // An update can interrupt a review batch. Preserve completed clean reviews
        // even when another task in that batch has not been submitted yet. A
        // review with only improvements is clean, as review reuse counts it.
        for task in &before.tasks {
            if task.state == TaskState::Complete
                && (task.stage == Stage::Review || task.stage == Stage::GlobalReview)
            {
                let reply = self.artifact(&task.reply)?;
                if arr(&reply["findings"])?
                    .iter()
                    .all(|f| f["action"] == "improvement")
                {
                    self.state.reviews[s(&reply["packet"])?] = json!(task.reply);
                }
            }
        }
        self.state.tasks.clear();
        self.state.status = WorkflowStatus::New;
        self.state.blocked = json!([]);
        self.state.repair_rounds.clear();
        self.state.round = 0;
        self.state.quality = Value::Null;
        self.state.bundle = json!({});
        self.state.exports = json!({});
        self.state.findings = Value::Null;
        self.state.escalation = Value::Null;
        self.state.drafts = Value::Null;
        self.state.reviewed_replies = Value::Null;
        self.state.review_findings = Value::Null;
        self.state.unresolved = Value::Null;
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::transitions::tests::{Run, extracted, extraction};

    /// A reply file for `doc` in the project of `run`, its packet given by
    /// reference as an agent gives it.
    fn reply_file(run: &Run, doc: &str, mut reply: Value) -> PathBuf {
        let packet = run
            .flow
            .store
            .json(run.flow.state.packets[doc].as_str().unwrap())
            .unwrap();
        reply["packet"] = json!(
            run.flow
                .transport_ref(packet["packet"].as_str().unwrap())
                .unwrap()
        );
        let path = run.temp.path().join(format!("{doc}-reply.json"));
        fs::write(&path, serde_json::to_vec(&reply).unwrap()).unwrap();
        path
    }

    fn refusal(run: &mut Run, replies: Vec<PathBuf>) -> String {
        format!(
            "{:#}",
            run.flow.update(None, replies, None, vec![]).unwrap_err()
        )
    }

    #[test]
    fn a_complete_run_or_one_with_a_running_task_is_not_updated() {
        let mut run = extracted(false);
        let path = reply_file(&run, "doc", extraction("doc", true));
        run.flow.state.tasks[0].state = TaskState::Running;
        assert_eq!(
            refusal(&mut run, vec![path.clone()]),
            "recover interrupted runs before update"
        );
        run.flow.state.tasks[0].state = TaskState::Pending;
        run.flow.state.status = WorkflowStatus::Complete;
        assert!(
            refusal(&mut run, vec![path]).starts_with("completed initial generation is immutable")
        );
    }

    #[test]
    fn an_update_that_changes_nothing_is_refused() {
        let mut run = extracted(false);
        assert!(refusal(&mut run, vec![]).starts_with("no input changes"));
        let same = reply_file(&run, "doc", extraction("doc", false));
        assert!(refusal(&mut run, vec![same]).starts_with("no input changes"));
    }

    #[test]
    fn a_reply_given_twice_is_refused() {
        let mut run = extracted(false);
        let path = reply_file(&run, "doc", extraction("doc", true));
        assert_eq!(
            refusal(&mut run, vec![path.clone(), path]),
            "duplicate reply"
        );
    }

    #[test]
    fn an_invalid_reply_leaves_the_state_as_it_was() {
        let mut run = extracted(false);
        let before = serde_json::to_value(&run.flow.state).unwrap();
        let mut reply = extraction("doc", false);
        reply["items"][0]["evidence"] = json!(["s9"]);
        let path = reply_file(&run, "doc", reply);
        assert!(run.flow.update(None, vec![path], None, vec![]).is_err());
        assert_eq!(serde_json::to_value(&run.flow.state).unwrap(), before);
    }

    #[test]
    fn a_corrected_reply_starts_the_run_again_and_is_recorded() {
        let mut run = extracted(true);
        // The run had repaired, escalated and declined before the correction.
        run.flow.state.round = 1;
        run.flow.state.repair_rounds.insert("doc".into(), 1);
        run.flow.escalate("repair_no_progress");
        run.flow
            .note_unresolved(vec![json!({"code":"x","item":"doc/a","reason":"why"})])
            .unwrap();
        run.flow.state.findings =
            json!([{"message":"m","items":["doc/a"],"action":"field_repair"}]);
        let before = run.flow.state.replies["doc"].clone();
        let path = reply_file(&run, "doc", extraction("doc", false));
        run.flow.update(None, vec![path], None, vec![]).unwrap();
        let state = &run.flow.state;
        assert_ne!(state.replies["doc"], before);
        assert_eq!(state.status, WorkflowStatus::New);
        assert!(state.tasks.is_empty());
        assert_eq!(state.round, 0);
        assert!(state.repair_rounds.is_empty());
        for value in [
            &state.findings,
            &state.escalation,
            &state.unresolved,
            &state.quality,
            &state.drafts,
            &state.reviewed_replies,
            &state.review_findings,
        ] {
            assert!(value.is_null(), "{value}");
        }
        let entry = state.submissions.last().unwrap();
        assert_eq!(entry["stage"], "update");
        assert_eq!(entry["document"], "doc");
        assert_eq!(entry["base"], before);
        assert_eq!(entry["origin"], "external");
        assert_eq!(entry["accepted"], true);
        // What the update saved is what the next command reads.
        let saved = WorkflowState::decode(run.flow.store.load().unwrap()).unwrap();
        assert_eq!(saved.replies, run.flow.state.replies);
        run.flow.advance().unwrap();
        assert!(run.tasks().iter().all(|task| task.stage.is_review()));
    }

    #[test]
    fn reviews_completed_before_an_update_are_kept_only_when_clean() {
        let mut run = extracted(false);
        let tasks = run.tasks();
        let (review, global) = (&tasks[0], &tasks[1]);
        assert_eq!(
            (review.stage, global.stage),
            (Stage::Review, Stage::GlobalReview)
        );
        let improvement = json!([{"message":"shorter","items":["doc/a"],"action":"improvement"}]);
        run.save(review, &run.review(review, improvement)).unwrap();
        let defect = json!([{"message":"wrong","items":["doc/a"],"action":"manual_triage"}]);
        run.save(global, &run.review(global, defect)).unwrap();
        let saved = run.flow.state.tasks[0].reply.clone();
        let path = reply_file(&run, "doc", extraction("doc", true));
        run.flow.update(None, vec![path], None, vec![]).unwrap();
        let kept = run.flow.state.reviews.as_object().unwrap();
        assert_eq!(kept.len(), 1);
        let packet = run.object(&review.packet)["packet"].clone();
        assert_eq!(kept[packet.as_str().unwrap()], json!(saved));
    }
}
