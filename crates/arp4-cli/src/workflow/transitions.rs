use super::*;

impl Workflow {
    pub(super) fn consume(&mut self) -> Result<bool> {
        let tasks = self.state.tasks.clone();
        if tasks.iter().any(|t| t.state != TaskState::Complete) {
            return Ok(false);
        }
        if tasks.is_empty() {
            return Ok(true);
        }
        eprintln!(
            "workflow: applying completed {:?} tasks (local validation; no provider call)",
            tasks[0].stage
        );
        ensure!(
            tasks.iter().all(|task| task.stage == tasks[0].stage
                || (task.stage.is_review() && tasks[0].stage.is_review())),
            "mixed task stages"
        );
        let consumed = match tasks[0].stage {
            Stage::Link => self.consume_link(&tasks)?,
            Stage::Extract => self.consume_extraction(&tasks)?,
            Stage::Repair => self.consume_repairs(&tasks)?,
            Stage::Restructure => self.consume_restructure(&tasks)?,
            Stage::Review | Stage::GlobalReview => self.consume_reviews(&tasks)?,
        };
        if consumed {
            self.state.tasks.clear();
            self.save()?;
        }
        Ok(consumed)
    }
    pub(super) fn consume_link(&mut self, tasks: &[Task]) -> Result<bool> {
        ensure!(tasks.len() == 1, "one atomic relationship task required");
        self.state.replies = self.linked_candidate(&tasks[0], &self.artifact(&tasks[0].reply)?)?;
        Ok(true)
    }
    pub(super) fn consume_extraction(&mut self, tasks: &[Task]) -> Result<bool> {
        let mut expanded = Vec::new();
        let mut needs_context = false;
        for task in tasks {
            let reply = self.artifact(&task.reply)?;
            if reply.get("request_tables").is_some() {
                expanded.push(self.expand_extraction(task, &reply)?);
                needs_context = true;
            } else {
                expanded.push(task.clone());
            }
        }
        if needs_context {
            self.queue(expanded)?;
            return Ok(false);
        }
        self.state.replies = self.extraction_candidate(tasks)?;
        self.state.incremental = Value::Null;
        Ok(true)
    }
    pub(super) fn consume_restructure(&mut self, tasks: &[Task]) -> Result<bool> {
        ensure!(tasks.len() == 1, "one atomic restructuring task required");
        let value = self.artifact(&tasks[0].reply)?;
        let next = self.restructure_candidate(&tasks[0], &value)?;
        if let Some(defer) = value.get("defer") {
            let context = self.artifact(&tasks[0].context)?;
            let entries = arr(&context["findings"])?
                .iter()
                .map(|finding| {
                    json!({"code":"restructure_deferred",
                    "item":patch::fingerprint(finding),"diagnostic":finding,
                    "reason":defer["reason"],"kind":defer["kind"],
                    "task":tasks[0].id,"bases":tasks[0].bases,
                    "repair":{"action":"manual_triage"}})
                })
                .collect();
            self.note_unresolved(entries)?;
            self.escalate("restructure_deferred");
            return Ok(true);
        }
        let limit = self.state.max_rounds;
        let changed: Vec<String> = obj(&next)?
            .keys()
            .filter(|doc| next[*doc] != self.state.replies[*doc])
            .cloned()
            .collect();
        if self.state.round >= limit {
            self.escalate("round_limit");
            self.state.tasks.clear();
            self.save()?;
            return Ok(true);
        }
        for doc in changed {
            let rounds = self.state.repair_rounds.get(&doc).copied().unwrap_or(0);
            self.state.repair_rounds.insert(doc.clone(), rounds + 1);
        }
        self.state.replies = next;
        self.state.round += 1;
        let context = self.artifact(&tasks[0].context)?;
        let handled = arr(&context["findings"])?;
        self.state.findings = json!(
            self.state
                .findings
                .as_array()
                .into_iter()
                .flatten()
                .filter(|finding| !handled
                    .iter()
                    .flat_map(findings::original_findings)
                    .any(|h| h == *finding))
                .cloned()
                .collect::<Vec<_>>()
        );
        Ok(true)
    }
    pub(super) fn consume_repairs(&mut self, tasks: &[Task]) -> Result<bool> {
        let mut expanded = Vec::new();
        let mut needs_context = false;
        for task in tasks {
            let value = self.artifact(&task.reply)?;
            if value.get("request_tables").is_some() {
                let base = self.artifact(&task.base)?;
                let scope = self.artifact(&task.scope)?;
                let packet = self.artifact(&task.packet)?;
                let tables = patch::expand(
                    &base,
                    &scope,
                    &packet,
                    &self.artifact(&task.context)?,
                    &value,
                )?;
                let ctx = patch::context(&base, &scope, &packet, &tables)?;
                expanded.push(self.task(Stage::Repair,patch::task_text(&scope).as_bytes(),json!({"document":task.document,"base":task.base,"scope":task.scope,"packet":task.packet,"context":self.store.put_json(&ctx)?}))?);
                needs_context = true;
            } else {
                expanded.push(task.clone());
            }
        }
        if needs_context {
            self.queue(expanded)?;
            return Ok(false);
        }
        let mut changes: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        // Each base is read once for the tasks that repair it.
        let mut bases: BTreeMap<String, patch::Base> = BTreeMap::new();
        for task in tasks {
            let doc = task.document.as_deref().context("task document required")?;
            ensure!(
                self.state.replies[doc].as_str() == task.base.as_deref(),
                "stale repair base"
            );
            let value = self.artifact(&task.reply)?;
            let digest = task.base.as_deref().context("task artifact required")?;
            if !bases.contains_key(digest) {
                bases.insert(
                    digest.to_owned(),
                    patch::Base::new(self.artifact(&task.base)?),
                );
            }
            bases[digest].check(&self.artifact(&task.scope)?, &value)?;
            for edit in arr(&value["changes"])? {
                ensure!(
                    seen.insert((doc.to_owned(), s(&edit["key"])?.to_owned())),
                    "overlapping repair tasks"
                );
                changes
                    .entry(doc.to_owned())
                    .or_default()
                    .push(edit.clone());
            }
        }
        // A repair that changes nothing states, with its reason, that the
        // findings in its scope cannot be fixed faithfully. Record them so
        // they are not reissued while the items stay as they are. The list is
        // stored once for all such tasks, with those read before any failure.
        let mut declined = None;
        let read = self.declined_repairs(tasks, &mut declined);
        if let Some(entries) = declined {
            self.note_unresolved(entries)?;
        }
        read?;
        let mut next = self.state.replies.clone();
        let mut next_rounds = self.state.repair_rounds.clone();
        for (doc, changes) in changes {
            let rounds = self.state.repair_rounds.get(&doc).copied().unwrap_or(0);
            ensure!(
                self.state.round < self.state.max_rounds,
                "repair round limit reached for this run"
            );
            let base = self.store.json(s(&next[&doc])?)?;
            let scope = json!({"base":patch::fingerprint(&base),"allowed_keys":arr(&base["items"] )?.iter().map(|i| i["key"].clone()).collect::<Vec<_>>()});
            let value = patch::apply(
                &base,
                &scope,
                &json!({"base":scope["base"],"changes":changes}),
            )?;
            next[&doc] = json!(self.store.put_json(&value)?);
            next_rounds.insert(doc.clone(), rounds + 1);
        }
        if next == self.state.replies {
            // An unchanged repair states that the rest cannot be fixed faithfully.
            self.escalate("repair_no_progress");
        } else {
            self.validate_replies(&next)?;
            self.state.replies = next;
            self.state.repair_rounds = next_rounds;
            self.state.round += 1;
        }
        Ok(true)
    }
    /// The unresolved entries of the repair tasks that changed nothing, in
    /// task order, added to `declined` as each task is read; `declined` is
    /// set once any such task is read, even one with no findings.
    fn declined_repairs(&self, tasks: &[Task], declined: &mut Option<Vec<Value>>) -> Result<()> {
        // The reason of each task's last accepted submission.
        let mut reasons: Option<BTreeMap<&str, &str>> = None;
        for task in tasks {
            let value = self.artifact(&task.reply)?;
            if !arr(&value["changes"])?.is_empty() {
                continue;
            }
            let scope = self.artifact(&task.scope)?;
            let doc = task.document.as_deref().context("task document required")?;
            let reasons = reasons.get_or_insert_with(|| {
                let mut reasons = BTreeMap::new();
                for entry in &self.state.submissions {
                    if let Some(task) = entry["task"].as_str()
                        && entry["accepted"] == true
                    {
                        reasons.insert(task, entry["reason"].as_str().unwrap_or(""));
                    }
                }
                reasons
            });
            let reason = reasons
                .get(task.id.as_str())
                .copied()
                .unwrap_or("")
                .to_owned();
            let fingerprints: Map<String, Value> = arr(&scope["items"])?
                .iter()
                .map(|item| {
                    Ok((
                        format!("{doc}/{}", s(&item["key"])?),
                        json!(patch::fingerprint(item)),
                    ))
                })
                .collect::<Result<_>>()?;
            let mut entries = Vec::new();
            for finding in arr(&scope["findings"])? {
                let id = format!("{doc}/{}", s(&finding["key"])?);
                let mut entry = json!({"code":"repair_declined","document":doc,"reason":reason,"task":task.id,
                    "fingerprints":{&id:fingerprints[&id]},"repair":{"action":"manual_triage"}});
                if finding["code"] == "review_finding" {
                    entry["finding"] =
                        json!({"message":finding["message"],"items":[id],"action":"field_repair"});
                } else {
                    entry["diagnostic"] = json!({"code":finding["code"],"message":finding["message"],"fields":finding["fields"]});
                    entry["code"] = finding["code"].clone();
                    entry["item"] = json!(id);
                }
                entries.push(entry);
            }
            declined.get_or_insert_with(Vec::new).extend(entries);
        }
        Ok(())
    }
    pub(super) fn consume_reviews(&mut self, tasks: &[Task]) -> Result<bool> {
        // Escalated findings stay open until a repair or a human resolves them.
        // Every accepted review is kept by packet: an unchanged packet whose
        // findings are all still open is not reviewed again.
        let mut findings = self.findings();
        let mut reported = Vec::new();
        let mut known: BTreeSet<String> = findings
            .iter()
            .map(finding_signature)
            .chain(self.unresolved()?.iter().map(Self::unresolved_signature))
            .collect();
        for task in tasks {
            let value = self.artifact(&task.reply)?;
            let value = self.confirmed_review(task, value)?;
            self.state.reviews[s(&value["packet"])?] = json!(self.store.put_json(&value)?);
            reported.extend(arr(&value["findings"])?.clone());
        }
        // A finding reported again with the same action and items is the
        // same finding worded by another reviewer: fold, do not duplicate.
        let mut folded = 0;
        for finding in &reported {
            if finding_known(finding, &known) {
                folded += 1;
            } else {
                known.insert(finding_signature(finding));
                findings.push(finding.clone());
            }
        }
        if folded > 0 {
            eprintln!("workflow: {folded} repeated review findings folded into existing records");
        }
        self.state.findings = json!(findings);
        self.state.review_findings = json!(reported);
        self.state.reviewed_replies = self.state.replies.clone();
        Ok(true)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A workflow run in a temporary project, driven in process as the
    /// commands drive it: `submit` and then `advance`.
    pub(in crate::workflow) struct Run {
        pub(in crate::workflow) flow: Workflow,
        pub(in crate::workflow) temp: tempfile::TempDir,
    }

    /// An input of `documents`, each with one source `"<sheet> enabled"` on
    /// each of `sheets`.
    pub(in crate::workflow) fn input(documents: &[&str], sheets: &[&str]) -> Value {
        let mut sources = Vec::new();
        let mut revisions = Map::new();
        let mut requirements = Map::new();
        for (d, doc) in documents.iter().enumerate() {
            revisions.insert((*doc).into(), json!(format!("{d:x}").repeat(64)));
            requirements.insert((*doc).into(), json!([]));
            for (i, sheet) in sheets.iter().enumerate() {
                let location = format!("/sheets/{i}/cells/0/value");
                sources.push(json!({"id":hash(&crate::data::encoded(&json!([doc, location]))),
                    "document":doc,"location":location,"text":format!("{sheet} enabled"),
                    "context":{"sheet":sheet,"row":1,"column":1,"cell":"A1","number_format":"General"}}));
            }
        }
        json!({"schema_version":1,"structure_requirements":requirements,"revisions":revisions,
            "sources":sources,"warnings":[]})
    }

    impl Run {
        /// A run of `input` not yet advanced, with `configure` applied to its state.
        pub(in crate::workflow) fn new(
            input: Value,
            configure: impl FnOnce(&mut WorkflowState),
        ) -> Self {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::open(&temp.path().join(".arp/work/workflow/current")).unwrap();
            let mut state = WorkflowState::test_state();
            state.input = store.put_json(&input).unwrap();
            state.regions = store.put_json(&json!({})).unwrap();
            state.transport_namespace = transport::namespace();
            configure(&mut state);
            Self {
                flow: Workflow {
                    store,
                    state,
                    validation_cache: Default::default(),
                },
                temp,
            }
        }
        /// A run of one document `doc` on sheets A and B, advanced to its extraction.
        pub(in crate::workflow) fn started() -> Self {
            let mut run = Self::new(input(&["doc"], &["A", "B"]), |_| {});
            run.flow.advance().unwrap();
            run
        }
        pub(in crate::workflow) fn object(&self, digest: &Option<String>) -> Value {
            self.flow.artifact(digest).unwrap()
        }
        pub(in crate::workflow) fn reply(&self, doc: &str) -> Value {
            self.flow
                .store
                .json(self.flow.state.replies[doc].as_str().unwrap())
                .unwrap()
        }
        pub(in crate::workflow) fn tasks(&self) -> Vec<Task> {
            self.flow.state.tasks.clone()
        }
        /// Saves `reply` to `task` as `submit` does, without advancing.
        pub(in crate::workflow) fn save(&mut self, task: &Task, reply: &Value) -> Result<()> {
            self.flow.submit(
                &task.id,
                reply,
                &json!({"actor":"test","reason":"Test reply","origin":"external"}),
            )
        }
        /// Submits `reply` to `task` and advances, as the submit command does.
        pub(in crate::workflow) fn submit(&mut self, task: &Task, reply: &Value) -> Value {
            self.save(task, reply).unwrap();
            self.flow.advance().unwrap()
        }
        /// Submits a clean review to every task, which are all reviews.
        pub(in crate::workflow) fn review_all(&mut self, findings: impl Fn(&Task) -> Value) {
            for task in self.tasks() {
                assert!(task.stage.is_review(), "{:?}", task.stage);
                let reply = self.review(&task, findings(&task));
                self.submit(&task, &reply);
            }
        }
        /// A review of `task` that audits every source it must, with `findings`.
        pub(in crate::workflow) fn review(&self, task: &Task, findings: Value) -> Value {
            let packet = self.object(&task.packet);
            let mut sources: Vec<Value> = packet["sources"]["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| row[0].clone())
                .collect();
            if task.context.is_some()
                && let Some(required) =
                    self.object(&task.context)["confirmation"]["required_sources"].as_array()
            {
                sources = required.clone();
            }
            let audits = if sources.is_empty() {
                json!([])
            } else {
                json!([{"sources":sources,"rationale":"Checked the source and the claims"}])
            };
            json!({"document":packet["document"],"audits":audits,"findings":findings})
        }
    }

    /// An extraction of `doc` with items `a` (source s1) and `b` (source s2);
    /// `a` has an assumed condition when `assumed`, which repair must fix.
    pub(in crate::workflow) fn extraction(doc: &str, assumed: bool) -> Value {
        let items: Vec<Value> = [("a", "s1"), ("b", "s2")]
            .iter()
            .map(|(key, source)| {
                let condition = if assumed && *key == "a" {
                    json!({"basis":"assumed","text":"inferred","reason":"test"})
                } else {
                    json!({"basis":"unspecified"})
                };
                json!({"key":key,"name":key,"section":"process","subject":format!("{doc} {key}"),
                    "property":"state","condition":condition,"value":{"kind":"text","text":"enabled"},
                    "statement":format!("{key} enabled"),"verification":"check source","evidence":[source],
                    "classification":{"category":"specification","module":"app","requirements":[],
                        "related":[],"reason":"explicit state"}})
            })
            .collect();
        json!({"document":doc,"modules":{"app":"Application"},"items":items,"exclusions":[],"open_issues":[]})
    }

    /// A run whose extraction of `doc` was accepted with `assumed`, now at the
    /// repair it needs or at its reviews.
    pub(in crate::workflow) fn extracted(assumed: bool) -> Run {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        run.submit(&task, &extraction("doc", assumed));
        run
    }

    fn message(result: Result<impl std::fmt::Debug>) -> String {
        format!("{:#}", result.unwrap_err())
    }

    #[test]
    fn nothing_is_consumed_while_a_task_has_no_reply() {
        let mut run = Run::started();
        let before = run.tasks();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].state, TaskState::Pending);
        assert!(!run.flow.consume().unwrap());
        assert_eq!(run.flow.state.tasks.len(), 1);
        assert_eq!(run.flow.state.status, WorkflowStatus::AwaitingReplies);
    }

    #[test]
    fn a_run_without_tasks_is_consumed_at_once() {
        let mut run = Run::new(input(&["doc"], &["A"]), |_| {});
        assert!(run.flow.consume().unwrap());
        assert!(run.flow.state.tasks.is_empty());
    }

    #[test]
    fn complete_tasks_of_different_stages_are_refused() {
        let mut run = extracted(true);
        let mut repair = run.tasks()[0].clone();
        assert_eq!(repair.stage, Stage::Repair);
        repair.state = TaskState::Complete;
        let mut review = repair.clone();
        review.stage = Stage::Review;
        review.id = hash(b"another task");
        run.flow.state.tasks = vec![repair, review];
        assert_eq!(message(run.flow.consume()), "mixed task stages");
    }

    #[test]
    fn link_and_restructure_take_exactly_one_task() {
        let mut run = extracted(false);
        let mut task = run.tasks()[0].clone();
        task.state = TaskState::Complete;
        let tasks = vec![task.clone(), task];
        assert_eq!(
            message(run.flow.consume_link(&tasks)),
            "one atomic relationship task required"
        );
        assert_eq!(
            message(run.flow.consume_restructure(&tasks)),
            "one atomic restructuring task required"
        );
    }

    #[test]
    fn a_consumed_extraction_becomes_the_reply_and_its_tasks_are_retired() {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        run.save(&task, &extraction("doc", false)).unwrap();
        run.flow.state.incremental = json!({"doc":{}});
        assert!(run.flow.consume().unwrap());
        assert!(run.flow.state.tasks.is_empty());
        assert!(run.flow.state.incremental.is_null());
        assert_eq!(run.reply("doc")["items"].as_array().unwrap().len(), 2);
        // What was consumed is saved: the state read back has no tasks.
        let saved = WorkflowState::decode(run.flow.store.load().unwrap()).unwrap();
        assert!(saved.tasks.is_empty());
        assert_eq!(saved.replies, run.flow.state.replies);
        // Consuming again finds nothing left and changes nothing.
        let replies = run.flow.state.replies.clone();
        assert!(run.flow.consume().unwrap());
        assert_eq!(run.flow.state.replies, replies);
    }

    #[test]
    fn a_repair_that_changes_an_item_starts_the_next_round() {
        let mut run = extracted(true);
        let task = run.tasks()[0].clone();
        assert_eq!(task.stage, Stage::Repair);
        let before = run.flow.state.replies["doc"].clone();
        run.save(
            &task,
            &json!({"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]}),
        )
        .unwrap();
        assert!(run.flow.consume().unwrap());
        assert_ne!(run.flow.state.replies["doc"], before);
        assert_eq!(run.flow.state.round, 1);
        assert_eq!(run.flow.state.repair_rounds["doc"], 1);
        assert_eq!(
            run.reply("doc")["items"][0]["condition"],
            json!({"basis":"unspecified"})
        );
        assert!(run.flow.state.escalation.is_null());
    }

    #[test]
    fn a_repair_that_changes_nothing_is_declined_with_its_reason() {
        let mut run = extracted(true);
        let task = run.tasks()[0].clone();
        let before = run.flow.state.replies.clone();
        run.flow
            .submit(
                &task.id,
                &json!({"changes":[]}),
                &json!({"actor":"test","reason":"The source states no condition","origin":"external"}),
            )
            .unwrap();
        assert!(run.flow.consume().unwrap());
        assert_eq!(run.flow.state.replies, before);
        assert_eq!(run.flow.state.round, 0);
        assert!(run.flow.state.repair_rounds.is_empty());
        assert_eq!(run.flow.state.escalation["reason"], "repair_no_progress");
        let unresolved = run.flow.unresolved().unwrap();
        assert_eq!(unresolved.len(), 1, "{unresolved:?}");
        let entry = &unresolved[0];
        assert_eq!(entry["document"], "doc");
        assert_eq!(entry["item"], "doc/a");
        assert_eq!(entry["task"], json!(task.id));
        assert_eq!(entry["reason"], "The source states no condition");
        assert_eq!(entry["repair"]["action"], "manual_triage");
        assert_ne!(entry["code"], "repair_declined");
        assert_eq!(entry["diagnostic"]["code"], entry["code"]);
        let fingerprint = patch::fingerprint(&run.reply("doc")["items"][0]);
        assert_eq!(entry["fingerprints"]["doc/a"], json!(fingerprint));
    }

    #[test]
    fn a_declined_review_finding_is_kept_as_the_finding() {
        let mut run = extracted(false);
        run.review_all(|task| {
            if task.stage == Stage::Review {
                json!([{"message":"clarify name","items":["doc/a"],"action":"field_repair"}])
            } else {
                json!([])
            }
        });
        let task = run.tasks()[0].clone();
        assert_eq!(task.stage, Stage::Repair);
        run.save(&task, &json!({"changes":[]})).unwrap();
        assert!(run.flow.consume().unwrap());
        let unresolved = run.flow.unresolved().unwrap();
        assert_eq!(unresolved.len(), 1, "{unresolved:?}");
        assert_eq!(unresolved[0]["code"], "repair_declined");
        assert_eq!(
            unresolved[0]["finding"],
            json!({"message":"clarify name","items":["doc/a"],"action":"field_repair"})
        );
        assert!(unresolved[0].get("diagnostic").is_none());
        // The reason of the accepted submission is the default of the fixture.
        assert_eq!(unresolved[0]["reason"], "Test reply");
    }

    #[test]
    fn a_repair_of_a_reply_that_changed_since_is_stale() {
        let mut run = extracted(true);
        let task = run.tasks()[0].clone();
        run.save(
            &task,
            &json!({"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]}),
        )
        .unwrap();
        let mut other = extraction("doc", false);
        other["packet"] = run.reply("doc")["packet"].clone();
        run.flow.state.replies["doc"] = json!(run.flow.store.put_json(&other).unwrap());
        assert_eq!(message(run.flow.consume()), "stale repair base");
        assert_eq!(run.flow.state.round, 0);
    }

    #[test]
    fn a_repair_past_the_round_limit_is_refused() {
        let mut run = extracted(true);
        let task = run.tasks()[0].clone();
        run.save(
            &task,
            &json!({"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]}),
        )
        .unwrap();
        let replies = run.flow.state.replies.clone();
        run.flow.state.round = run.flow.state.max_rounds;
        assert_eq!(
            message(run.flow.consume()),
            "repair round limit reached for this run"
        );
        assert_eq!(run.flow.state.replies, replies);
    }

    #[test]
    fn two_repairs_of_one_key_are_refused() {
        let mut run = extracted(true);
        let task = run.tasks()[0].clone();
        run.save(
            &task,
            &json!({"changes":[{"key":"a","set":{"condition":{"basis":"unspecified"}}}]}),
        )
        .unwrap();
        let mut twin = run.flow.state.tasks[0].clone();
        twin.id = hash(b"twin");
        run.flow.state.tasks.push(twin);
        assert_eq!(message(run.flow.consume()), "overlapping repair tasks");
    }

    #[test]
    fn a_finding_reported_again_in_other_words_is_folded() {
        let mut run = extracted(false);
        let known = json!({"message":"clarify name","items":["doc/a"],"action":"field_repair"});
        run.flow.state.findings = json!([known]);
        let reviews = run.tasks();
        assert!(reviews.len() >= 2);
        let mut reported = Vec::new();
        for task in &reviews {
            let findings = if task.stage == Stage::Review {
                json!([
                    {"message":"the name is unclear","items":["doc/a"],"action":"field_repair"},
                    {"message":"wrong state","items":["doc/b"],"action":"field_repair"}
                ])
            } else {
                json!([])
            };
            reported.extend(findings.as_array().unwrap().clone());
            run.save(task, &run.review(task, findings)).unwrap();
        }
        let tasks = run.tasks();
        assert!(run.flow.consume_reviews(&tasks).unwrap());
        let findings = run.flow.findings();
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert_eq!(findings[0], known);
        assert_eq!(findings[1]["items"], json!(["doc/b"]));
        assert_eq!(run.flow.state.review_findings, json!(reported));
        assert_eq!(run.flow.state.reviewed_replies, run.flow.state.replies);
        // Each review is kept by the packet it reviewed.
        let reviews_kept = run.flow.state.reviews.as_object().unwrap();
        assert_eq!(reviews_kept.len(), reviews.len());
        for task in &reviews {
            let packet = run.object(&task.packet)["packet"].clone();
            assert!(reviews_kept.contains_key(packet.as_str().unwrap()));
        }
    }

    #[test]
    fn a_finding_already_declined_item_by_item_is_folded() {
        let mut run = extracted(false);
        run.flow
            .note_unresolved(vec![
                json!({"code":"repair_declined","finding":{"message":"one","items":["doc/a"],"action":"field_repair"}}),
                json!({"code":"repair_declined","finding":{"message":"two","items":["doc/b"],"action":"field_repair"}}),
            ])
            .unwrap();
        for task in run.tasks() {
            let findings = if task.stage == Stage::Review {
                json!([{"message":"both","items":["doc/b","doc/a"],"action":"field_repair"}])
            } else {
                json!([])
            };
            run.save(&task, &run.review(&task, findings)).unwrap();
        }
        let tasks = run.tasks();
        run.flow.consume_reviews(&tasks).unwrap();
        assert!(run.flow.findings().is_empty());
        assert_eq!(run.flow.state.review_findings.as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_deferred_restructure_leaves_the_replies_and_records_why() {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        let mut reply = extraction("doc", false);
        // Two items of one subject and property ask for restructuring.
        reply["items"][1]["subject"] = json!("doc a");
        run.submit(&task, &reply);
        let task = run.tasks()[0].clone();
        assert_eq!(task.stage, Stage::Restructure);
        let replies = run.flow.state.replies.clone();
        run.save(
            &task,
            &json!({"defer":{"kind":"information_required","reason":"Need the author's decision"}}),
        )
        .unwrap();
        assert!(run.flow.consume().unwrap());
        assert_eq!(run.flow.state.replies, replies);
        assert_eq!(run.flow.state.round, 0);
        assert_eq!(run.flow.state.escalation["reason"], "restructure_deferred");
        let unresolved = run.flow.unresolved().unwrap();
        assert!(!unresolved.is_empty());
        for entry in &unresolved {
            assert_eq!(entry["code"], "restructure_deferred");
            assert_eq!(entry["reason"], "Need the author's decision");
            assert_eq!(entry["kind"], "information_required");
            assert_eq!(entry["task"], json!(task.id));
            assert_eq!(entry["bases"], task.bases);
        }
    }

    #[test]
    fn an_applied_restructure_counts_a_round_and_retires_the_findings_it_handled() {
        let mut run = extracted(false);
        let handled = json!({"message":"Record the ambiguity","items":["doc/a"],"action":"scoped_restructure"});
        run.review_all(|task| {
            if task.stage == Stage::Review {
                json!([handled])
            } else {
                json!([])
            }
        });
        let task = run.tasks()[0].clone();
        assert_eq!(task.stage, Stage::Restructure);
        let unrelated = json!({"message":"later","items":["doc/b"],"action":"improvement"});
        let mut findings = run.flow.findings();
        findings.push(unrelated.clone());
        run.flow.state.findings = json!(findings);
        run.save(
            &task,
            &json!({"edits":[{"document":"doc","add":[],"remove":[],"changes":[],"open_issues":["Need owner clarification"]}],"mapping":[]}),
        )
        .unwrap();
        assert!(run.flow.consume().unwrap());
        assert_eq!(run.flow.state.round, 1);
        assert_eq!(run.flow.state.repair_rounds["doc"], 1);
        assert_eq!(
            run.reply("doc")["open_issues"],
            json!(["Need owner clarification"])
        );
        assert_eq!(run.flow.findings(), vec![unrelated]);
    }

    #[test]
    fn a_restructure_at_the_round_limit_escalates_without_applying() {
        let mut run = extracted(false);
        run.review_all(|task| {
            if task.stage == Stage::Review {
                json!([{"message":"Record the ambiguity","items":["doc/a"],"action":"scoped_restructure"}])
            } else {
                json!([])
            }
        });
        let task = run.tasks()[0].clone();
        assert_eq!(task.stage, Stage::Restructure);
        let replies = run.flow.state.replies.clone();
        run.save(
            &task,
            &json!({"edits":[{"document":"doc","add":[],"remove":[],"changes":[],"open_issues":["Need owner clarification"]}],"mapping":[]}),
        )
        .unwrap();
        run.flow.state.round = run.flow.state.max_rounds;
        assert!(run.flow.consume().unwrap());
        assert_eq!(run.flow.state.replies, replies);
        assert_eq!(run.flow.state.escalation["reason"], "round_limit");
        assert!(run.flow.state.tasks.is_empty());
    }
}
