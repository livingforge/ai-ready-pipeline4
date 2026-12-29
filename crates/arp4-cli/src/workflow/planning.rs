use super::*;

pub(super) struct PlanningContext {
    pub(super) input_path: PathBuf,
    pub(super) inputs: Value,
    pub(super) typed_input: crate::specifications::Input,
    pub(super) documents: BTreeSet<String>,
    pub(super) config: Value,
    pub(super) packets: BTreeMap<String, Value>,
    pub(super) bases: BTreeMap<String, Value>,
    pub(super) partitions: BTreeMap<String, Vec<Value>>,
}

pub(super) struct ReviewPlan {
    pub(super) tasks: Vec<Task>,
    /// The reviews of the packets as they are, those that ended in findings
    /// still open included.
    pub(super) accepted: Vec<PathBuf>,
    /// Whether a packet has no review, or one that ended in such findings.
    pub(super) unreviewed: bool,
}

impl Workflow {
    pub(super) fn prepare_extraction(
        &mut self,
        root: &Path,
    ) -> Result<(PlanningContext, Vec<Task>)> {
        let input_path = root.join("input.json");
        self.store.materialize(&self.state.input, &input_path)?;
        let inputs = read(&input_path)?;
        self.state.notices = inputs.get("warnings").cloned().unwrap_or(json!([]));
        let documents: BTreeSet<String> = arr(&inputs["sources"])?
            .iter()
            .map(|v| s(&v["document"]).map(str::to_owned))
            .collect::<Result<_>>()?;
        let config = self.store.json(&self.state.regions)?;
        ensure!(
            obj(&config)?
                .keys()
                .chain(obj(&self.state.replies)?.keys())
                .all(|d| documents.contains(d)),
            "unknown document in regions or replies"
        );
        let mut tasks = Vec::new();
        let mut packets = BTreeMap::new();
        let mut bases = BTreeMap::new();
        let mut partitions = BTreeMap::new();
        let typed_input = crate::specifications::load_input(&input_path)?;
        for doc in &documents {
            let packet = crate::semantic::packet(&typed_input, doc)?;
            partitions.insert(doc.clone(), patch::regions(&config, doc, &packet)?);
            let digest = self.store.put_json(&packet)?;
            self.state.packets[doc] = json!(digest);
            if let Some(reply) = self.state.replies.get(doc) {
                let base = self.store.json(s(reply)?)?;
                ensure!(
                    base["packet"] == packet["packet"] && base["document"] == *doc,
                    "stale extraction reply"
                );
                bases.insert(doc.clone(), base);
            } else if let Some(task) = self.incremental_task(doc, &packet)? {
                tasks.push(task);
            } else {
                let regions = extraction::partitions(
                    &packet,
                    &partitions[doc],
                    self.state.extract_max_chars,
                    self.state.extract_max_sources,
                    self.state.extract_max_bytes,
                    &self.state.modules,
                )?;
                if regions.is_empty() {
                    let text = extraction::document_task_text(&packet, &self.state.modules);
                    tasks.push(self.task(
                        Stage::Extract,
                        text.as_bytes(),
                        json!({"document":doc,"packet":digest}),
                    )?);
                } else {
                    let scoper = extraction::Scoper::new(&packet, &self.state.modules);
                    for (index, region) in regions.iter().enumerate() {
                        let scoped = scoper.scoped(region)?;
                        let text = extraction::task_text(&scoped);
                        tasks.push(self.task(Stage::Extract,text.as_bytes(),json!({"document":doc,"packet":self.store.put_json(&scoped)?,"partition":index}))?);
                    }
                }
            }
            packets.insert(doc.clone(), packet);
        }
        Ok((
            PlanningContext {
                input_path,
                inputs,
                typed_input,
                documents,
                config,
                packets,
                bases,
                partitions,
            },
            tasks,
        ))
    }
    pub(super) fn assemble_bundle(
        &mut self,
        root: &Path,
        context: &PlanningContext,
    ) -> Result<Value> {
        let PlanningContext {
            input_path,
            documents,
            ..
        } = context;
        let assembled = root.join("assembled");
        let mut reply_paths = Vec::new();
        for (i, doc) in documents.iter().enumerate() {
            let path = root.join(format!("reply-{i}.json"));
            self.store
                .materialize(s(&self.state.replies[doc])?, &path)?;
            reply_paths.push(path);
        }
        crate::semantic_operations::assemble(
            input_path,
            &reply_paths,
            "semantic-workflow",
            &assembled,
        )?;
        self.state.bundle = self.collect(&assembled)?;
        let report = read(&assembled.join("check.json"))?;
        Ok(report)
    }
    pub(super) fn plan_repairs(
        &mut self,
        context: &PlanningContext,
        report: &Value,
        findings: &Value,
    ) -> Result<Vec<Task>> {
        let PlanningContext {
            bases,
            packets,
            config,
            ..
        } = context;
        let mut tasks = Vec::new();
        let declined: BTreeSet<String> = self
            .unresolved()?
            .iter()
            .map(Self::unresolved_signature)
            .collect();
        let (repairs, planned_deferred) = patch::plan(
            bases,
            packets,
            config,
            arr(&report["issues"])?,
            arr(findings)?,
            &declined,
        )?;
        // Review findings for a human (original inspection, manual triage)
        // stay deferred and visible: reviewers see them as known and the
        // draft lists them. Dropping them made every round rediscover them.
        // Machine markers that only say "review pending" are not findings.
        let deferred: Vec<Value> = planned_deferred
            .into_iter()
            .filter(|d| {
                d["code"] == "review_finding"
                    || d["code"] == "cross_document_finding"
                    || (d["repair"]["action"] != "review"
                        && d["repair"]["action"] != "original_inspection")
            })
            .collect();
        if self.state.round >= self.state.max_rounds {
            self.state.deferred = json!(deferred);
            self.escalate("round_limit");
            return Ok(tasks);
        }
        // When structural work is necessary, fix the currently known field
        // defects in the same atomic candidate instead of paying for two waves.
        let mut combined = deferred.clone();
        for repair in &repairs {
            combined.push(json!({"code":"grouped_field_repairs","document":repair["document"],
                "findings":repair["scope"]["findings"],
                "repair":{"action":"field_repair","items":arr(&repair["scope"]["allowed_keys"])? .iter()
                    .map(|key| format!("{}/{}", repair["document"].as_str().unwrap(),key.as_str().unwrap())).collect::<Vec<_>>()}}));
        }
        if let Some(task) = self.restructure_task(&combined)? {
            self.state.deferred = json!(deferred);
            return Ok(vec![task]);
        }
        for repair in repairs {
            let doc = s(&repair["document"])?;
            tasks.push(self.task(Stage::Repair,s(&repair["text"] )?.as_bytes(),json!({"document":doc,"base":self.state.replies[doc],"packet":self.state.packets[doc],
                    "scope":self.store.put_json(&repair["scope"])?,"context":self.store.put_json(&repair["context"])?}))?);
        }
        self.state.deferred = json!(deferred);
        if !tasks.is_empty() {
            self.state.findings = json!(
                arr(findings)?
                    .iter()
                    .filter(|f| f["action"] == "improvement")
                    .chain(deferred.iter().flat_map(findings::original_findings))
                    .collect::<Vec<_>>()
            );
            return Ok(tasks);
        }
        if !deferred.is_empty() {
            // What repair cannot fix goes to independent review, not to a halt.
            self.state.findings = findings.clone();
            self.state.deferred = json!(deferred);
            self.escalate("unrepairable");
        }
        Ok(tasks)
    }
    pub(super) fn plan_reviews(
        &self,
        root: &Path,
        context: &PlanningContext,
        open: &[Value],
        findings: &Value,
        unresolved: bool,
    ) -> Result<ReviewPlan> {
        let PlanningContext {
            inputs,
            typed_input,
            documents,
            partitions,
            packets,
            ..
        } = context;
        let assembled = root.join("assembled");
        let mut tasks = Vec::new();
        // Reviewers see what repair could not resolve, limited to their document.
        // Every concern is gathered once and then sorted out by document.
        let mut concerns = None;
        let mut escalated_context = |doc: Option<&String>| -> Result<Value> {
            if concerns.is_none() {
                concerns = Some(self.concern_rows(open)?);
            }
            let concerns = Self::concerns_of(concerns.as_ref().unwrap(), doc.map(String::as_str));
            let mut context = json!({"escalation":{"reason":self.state.escalation["reason"],
                "guidance":ESCALATION_GUIDANCE,"concerns":concerns}});
            if !self.reference_paths().is_empty() {
                context["references"] =
                    json!({"guidance":REFERENCE_GUIDANCE,"documents":self.references()?});
            }
            Ok(context)
        };
        // Reviewing an unchanged model again cannot resolve what is still open.
        let reviewed_before = self.state.reviewed_replies == self.state.replies;
        let mut unreviewed = false;
        let mut units: Vec<(Option<String>, Option<String>, Option<Value>)> = Vec::new();
        // The input's sources of each document, gathered when first needed.
        let mut by_document: Option<BTreeMap<&str, Vec<&Value>>> = None;
        for doc in documents {
            if !partitions[doc].is_empty() {
                units.extend(
                    partitions[doc]
                        .iter()
                        .map(|r| (Some(doc.clone()), None, Some(r.clone()))),
                );
                continue;
            }
            let automatic = incremental::review_regions(&packets[doc])?;
            if !automatic.is_empty() && self.state.review_granularity != ReviewGranularity::Document
            {
                units.extend(
                    automatic
                        .into_iter()
                        .map(|region| (Some(doc.clone()), None, Some(region))),
                );
                continue;
            }
            if by_document.is_none() {
                let mut sources = BTreeMap::<&str, Vec<&Value>>::new();
                for source in arr(&inputs["sources"])? {
                    if let Some(document) = source["document"].as_str() {
                        sources.entry(document).or_default().push(source);
                    }
                }
                by_document = Some(sources);
            }
            let source_rows: &[&Value] = by_document
                .as_ref()
                .unwrap()
                .get(doc.as_str())
                .map_or(&[], Vec::as_slice);
            let source_bytes: usize = source_rows
                .iter()
                .filter_map(|v| v["text"].as_str())
                .map(str::len)
                .sum();
            let granularity = self.state.review_granularity;
            let use_document = granularity == ReviewGranularity::Document
                || (granularity == ReviewGranularity::Adaptive
                    && source_rows.len() <= MAX_ADAPTIVE_DOCUMENT_REVIEW_SOURCES
                    && source_bytes <= MAX_ADAPTIVE_DOCUMENT_REVIEW_BYTES);
            if use_document {
                units.push((Some(doc.clone()), None, None));
                continue;
            }
            let sheets: BTreeSet<Option<String>> = source_rows
                .iter()
                .map(|v| v["context"]["sheet"].as_str().map(str::to_owned))
                .collect();
            if sheets.contains(&None) {
                units.push((Some(doc.clone()), None, None));
            } else {
                units.extend(
                    sheets
                        .into_iter()
                        .map(|sheet| (Some(doc.clone()), sheet, None)),
                );
            }
        }
        units.push((None, None, None));
        if let Some(plan) = &self.state.review_plan {
            plan.validate(typed_input)?;
            let mut selected = Vec::new();
            // The sources of each document in packet order, and the positions of
            // those on each sheet, made once for all its units.
            type Rows<'a> = (
                Vec<&'a crate::specifications::Source>,
                BTreeMap<&'a str, Vec<usize>>,
            );
            let mut document_rows = BTreeMap::<String, Rows>::new();
            for (doc, sheet, region) in units {
                let Some(document) = doc.as_deref() else {
                    selected.push((doc, sheet, region));
                    continue;
                };
                if !document_rows.contains_key(document) {
                    let rows = crate::semantic::sources(typed_input, Some(document))?;
                    let mut sheets = BTreeMap::<&str, Vec<usize>>::new();
                    for (i, source) in rows.iter().enumerate() {
                        if let Some(context) = &source.context {
                            sheets.entry(&context.sheet).or_default().push(i);
                        }
                    }
                    document_rows.insert(document.to_owned(), (rows, sheets));
                }
                let (rows, sheets) = &document_rows[document];
                let mut targets = Vec::new();
                let mut context: BTreeSet<String> = region
                    .as_ref()
                    .and_then(|r| r["context"].as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect();
                // The positions of a region's sources: those of the aliases it
                // lists, `s<n>` naming position n - 1. Those on the sheet of a
                // sheet's unit, and every source otherwise.
                let positions: Vec<usize> = match (&region, &sheet) {
                    (None, Some(sheet)) => sheets.get(sheet.as_str()).cloned().unwrap_or_default(),
                    (None, None) => (0..rows.len()).collect(),
                    (Some(r), _) => r["sources"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|alias| {
                            let alias = alias.as_str()?;
                            let n: usize = alias.strip_prefix('s')?.parse().ok()?;
                            (n >= 1 && n <= rows.len() && alias == format!("s{n}")).then(|| n - 1)
                        })
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .collect(),
                };
                for i in positions {
                    let source = rows[i];
                    let alias = format!("s{}", i + 1);
                    let in_sheet = sheet
                        .as_ref()
                        .is_none_or(|s| source.context.as_ref().is_some_and(|c| &c.sheet == s));
                    if !in_sheet {
                        continue;
                    }
                    if plan.omitted_sources.contains_key(&source.id) {
                        context.insert(alias);
                    } else {
                        targets.push(alias);
                    }
                }
                if !targets.is_empty() {
                    selected.push((
                        doc,
                        None,
                        Some(json!({"sources":targets,"context":context})),
                    ));
                }
            }
            units = selected;
        }
        let previous = self.previous_review_model(root, &context.input_path)?;
        // The model is read and checked once for every unit; the previous
        // one only when a unit is compared with its review.
        let model = crate::specifications::load_model(&assembled.join("model.json"))?;
        let catalog: crate::registry::Catalog =
            serde_json::from_value(read(&assembled.join("catalog.json"))?)?;
        let basis = crate::semantic::ReviewBasis::new(typed_input, &model, &catalog)?;
        let mut prior_basis = None;
        // The escalation context of each document, made once for its units:
        // it gathers every finding, which adding the review tasks leaves alone.
        let mut contexts: BTreeMap<Option<String>, Value> = BTreeMap::new();
        let mut review_paths = Vec::new();
        // The signatures of the findings already known, read once for every unit.
        let mut known: Option<BTreeSet<String>> = None;
        for (i, (doc, sheet, region)) in units.iter().enumerate() {
            let scope = region
                .as_ref()
                .map(|r| -> Result<crate::semantic::ReviewScope> {
                    Ok(crate::semantic::ReviewScope {
                        sources: serde_json::from_value(r["sources"].clone())?,
                        context: serde_json::from_value(r["context"].clone())?,
                    })
                })
                .transpose()?;
            let packet = basis.packet(doc.as_deref(), sheet.as_deref(), scope.as_ref())?;
            let mut review_context = match contexts.get(doc) {
                Some(context) => context.clone(),
                None => {
                    let context = escalated_context(doc.as_ref())?;
                    contexts.insert(doc.clone(), context.clone());
                    context
                }
            };
            if !self
                .state
                .reviews
                .as_object()
                .is_some_and(|r| r.contains_key(packet["packet"].as_str().unwrap()))
                && let Some((model, catalog)) = &previous
            {
                if prior_basis.is_none() {
                    prior_basis = Some(crate::semantic::ReviewBasis::new(
                        typed_input,
                        model,
                        catalog,
                    )?);
                }
                let prior = prior_basis.as_ref().unwrap().packet(
                    doc.as_deref(),
                    sheet.as_deref(),
                    scope.as_ref(),
                )?;
                if let Some(digest) = self.state.reviews.get(s(&prior["packet"])?) {
                    let review = self.store.json(s(digest)?)?;
                    review_context["confirmation"] = confirmation::plan(&prior, &packet, &review)?;
                }
            }
            let packet = crate::semantic::compact_review(&packet);
            let text = format!(
                "{}\n\n{}\n",
                crate::semantic::REVIEW_PROMPT,
                serde_json::to_string(&packet)?
            );
            let mut meta = json!({"document":doc,"packet":self.store.put_json(&packet)?});
            if unresolved
                || !self.reference_paths().is_empty()
                || review_context.get("confirmation").is_some()
            {
                meta["context"] = json!(self.store.put_json(&review_context)?);
            }
            let task = self.task(
                if doc.is_some() {
                    Stage::Review
                } else {
                    Stage::GlobalReview
                },
                text.as_bytes(),
                meta,
            )?;
            let cached = self
                .state
                .reviews
                .get(s(&packet["packet"])?)
                .map(|digest| {
                    Ok::<_, anyhow::Error>((digest.clone(), self.store.json(s(digest)?)?))
                })
                .transpose()?;
            if known.is_none() {
                known = Some(
                    arr(findings)?
                        .iter()
                        .map(finding_signature)
                        .chain(self.unresolved()?.iter().map(Self::unresolved_signature))
                        .collect(),
                );
            }
            let known = known.as_ref().unwrap();
            let mut accept = |digest: &Value| -> Result<()> {
                let path = root.join(format!("accepted-{i}.json"));
                self.store.materialize(s(digest)?, &path)?;
                review_paths.push(path);
                Ok(())
            };
            match cached {
                Some((digest, review))
                    if arr(&review["findings"])?
                        .iter()
                        .all(|f| f["action"] == "improvement") =>
                {
                    self.validate(&task, &review)?;
                    accept(&digest)?;
                }
                // The packet is unchanged and every finding it produced is still
                // open: another review of it can only repeat those findings.
                // What it audited is audited.
                Some((digest, review))
                    if unresolved && reviewed_before
                        || arr(&review["findings"])?
                            .iter()
                            .all(|f| finding_known(f, known)) =>
                {
                    accept(&digest)?;
                    unreviewed = true;
                }
                _ if unresolved && reviewed_before => unreviewed = true,
                _ => tasks.push(task),
            }
        }
        Ok(ReviewPlan {
            tasks,
            accepted: review_paths,
            unreviewed,
        })
    }
    pub(super) fn publish_reviewed(
        &mut self,
        root: &Path,
        input_path: &Path,
        review_paths: &[PathBuf],
        unresolved: bool,
    ) -> Result<Value> {
        let assembled = root.join("assembled");
        let model = assembled.join("model.json");
        let catalog = assembled.join("catalog.json");
        let reviewed = root.join("reviewed.json");
        let review_report = crate::semantic_operations::apply_reviews(
            input_path,
            &model,
            &catalog,
            review_paths,
            "independent-semantic-review",
            &reviewed,
            self.state.review_plan.clone(),
        )?;
        if unresolved {
            return self.needs_decision(root, input_path, &reviewed);
        }
        ensure!(
            review_report.ready,
            "reviewed model is not ready for publication"
        );
        let finalized = root.join("finalized");
        crate::semantic_operations::finalize(
            input_path,
            &reviewed,
            &catalog,
            &assembled.join("identity-plan.json"),
            &finalized,
            None,
            None,
        )?;
        let design = root.join("design.md");
        crate::semantic_operations::render(
            input_path,
            &finalized.join("model.json"),
            &design,
            false,
        )?;
        self.state.exports = self.collect(&finalized)?;
        let mut design_text = fs::read_to_string(design)?;
        design_text.push_str("\n\n## Generation provenance\n\nSee provenance.json for provider calls, external interventions, reported cost and unresolved source warnings. Review records are not proof of semantic completeness.\n");
        self.state.exports["design.md"] = json!(self.store.put(design_text.as_bytes())?);
        let improvements: Vec<_> = self
            .findings()
            .into_iter()
            .filter(|f| f["action"] == "improvement")
            .collect();
        self.state.exports["improvements.json"] = json!(self.store.put_json(&json!({"findings":improvements,
            "reason":"Optional refinements; no demonstrated downstream error. Reconsider when intended use or relevant source conditions change."}))?);
        self.state.exports["provenance.json"] = json!(self.store.put_json(&self.provenance()?)?);
        self.state.status = WorkflowStatus::Complete;
        self.state.blocked = json!([]);
        self.state.tasks.clear();
        self.save()?;
        self.export()?;
        self.compact()?;
        self.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::transitions::tests::{Run, extracted, extraction, input};

    /// The stage, document and sheet of each task, in order.
    fn units(run: &Run) -> Vec<(Stage, Option<String>, Option<String>)> {
        run.tasks()
            .iter()
            .map(|task| {
                let packet = run.object(&task.packet);
                (
                    task.stage,
                    task.document.clone(),
                    packet["sheet"].as_str().map(str::to_owned),
                )
            })
            .collect()
    }

    fn blocked(run: &Run) -> String {
        assert_eq!(run.flow.state.status, WorkflowStatus::Blocked);
        assert_eq!(run.flow.state.blocked[0]["code"], "validation_failed");
        run.flow.state.blocked[0]["message"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn a_new_run_queues_one_extraction_for_each_document() {
        let mut source = input(&["doc", "other"], &["A", "B"]);
        source["warnings"] = json!(["a note"]);
        let mut run = Run::new(source, |_| {});
        run.flow.advance().unwrap();
        assert_eq!(run.flow.state.status, WorkflowStatus::AwaitingReplies);
        let tasks = run.tasks();
        assert_eq!(tasks.len(), 2);
        for (task, doc) in tasks.iter().zip(["doc", "other"]) {
            assert_eq!(task.stage, Stage::Extract);
            assert_eq!(task.state, TaskState::Pending);
            assert_eq!(task.document.as_deref(), Some(doc));
            assert_eq!(task.partition, None);
            assert_eq!(json!(task.packet), run.flow.state.packets[doc]);
            let packet = run.object(&task.packet);
            assert_eq!(packet["document"], doc);
            assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 2);
        }
        assert_eq!(run.flow.state.notices, json!(["a note"]));
    }

    #[test]
    fn a_source_cap_splits_an_extraction_into_partitions() {
        let mut run = Run::new(input(&["doc"], &["A", "B"]), |state| {
            state.extract_max_sources = 1;
        });
        run.flow.advance().unwrap();
        let tasks = run.tasks();
        assert_eq!(tasks.len(), 2);
        let parent = run.object(&Some(
            run.flow.state.packets["doc"].as_str().unwrap().to_owned(),
        ))["packet"]
            .clone();
        for (index, task) in tasks.iter().enumerate() {
            assert_eq!(task.partition, Some(index));
            let packet = run.object(&task.packet);
            assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 1);
            assert_eq!(packet["parent_packet"], parent);
        }
        assert_ne!(tasks[0].packet, tasks[1].packet);
    }

    #[test]
    fn an_extraction_saved_for_the_same_task_is_reused() {
        let mut run = Run::started();
        let task = run.tasks()[0].clone();
        run.save(&task, &extraction("doc", false)).unwrap();
        let reply = run.flow.state.tasks[0].reply.clone();
        // The tasks are planned again from nothing.
        run.flow.state.tasks.clear();
        run.flow.advance().unwrap();
        let tasks = run.tasks();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].id, task.id);
        assert_eq!(tasks[0].state, TaskState::Complete);
        assert_eq!(tasks[0].reply, reply);
        run.flow.advance().unwrap();
        assert!(run.tasks().iter().all(|task| task.stage.is_review()));
    }

    #[test]
    fn regions_or_replies_of_a_document_not_in_the_input_block_the_run() {
        let mut run = Run::new(input(&["doc"], &["A"]), |_| {});
        run.flow.state.regions = run
            .flow
            .store
            .put_json(&json!({"third":[{"sources":["s1"]}]}))
            .unwrap();
        run.flow.advance().unwrap();
        assert!(blocked(&run).contains("unknown document in regions or replies"));
        assert!(run.tasks().is_empty());
        let mut run = Run::new(input(&["doc"], &["A"]), |_| {});
        let reply = json!(
            run.flow
                .store
                .put_json(&extraction("third", false))
                .unwrap()
        );
        run.flow.state.replies = json!({"third":reply});
        run.flow.advance().unwrap();
        assert!(blocked(&run).contains("unknown document in regions or replies"));
    }

    #[test]
    fn a_reply_of_another_packet_is_stale() {
        let mut run = Run::new(input(&["doc"], &["A", "B"]), |_| {});
        let mut reply = extraction("doc", false);
        reply["packet"] = json!("0".repeat(64));
        run.flow.state.replies = json!({"doc":run.flow.store.put_json(&reply).unwrap()});
        run.flow.advance().unwrap();
        assert!(blocked(&run).contains("stale extraction reply"));
    }

    #[test]
    fn the_review_granularity_chooses_the_review_units() {
        let document = |doc: &str| Some(doc.to_owned());
        for (granularity, expected) in [
            (
                ReviewGranularity::Adaptive,
                vec![
                    (Stage::Review, document("doc"), None),
                    (Stage::GlobalReview, None, None),
                ],
            ),
            (
                ReviewGranularity::Document,
                vec![
                    (Stage::Review, document("doc"), None),
                    (Stage::GlobalReview, None, None),
                ],
            ),
            (
                ReviewGranularity::Sheet,
                vec![
                    (Stage::Review, document("doc"), Some("A".to_owned())),
                    (Stage::Review, document("doc"), Some("B".to_owned())),
                    (Stage::GlobalReview, None, None),
                ],
            ),
        ] {
            let mut run = Run::new(input(&["doc"], &["A", "B"]), |state| {
                state.review_granularity = granularity;
            });
            run.flow.advance().unwrap();
            let task = run.tasks()[0].clone();
            run.submit(&task, &extraction("doc", false));
            assert_eq!(units(&run), expected, "{granularity:?}");
        }
    }

    /// Adaptive review takes a document whole only while its sources are
    /// small enough for one reviewer.
    #[test]
    fn adaptive_review_splits_a_large_document_by_sheet() {
        let mut source = input(&["doc"], &["A", "B"]);
        source["sources"][0]["text"] = json!(format!("A enabled {}", "x".repeat(100 * 1024)));
        let mut run = Run::new(source, |_| {});
        // The extraction is imported, as init --reply does.
        let typed: crate::specifications::Input =
            serde_json::from_value(run.flow.store.json(&run.flow.state.input).unwrap()).unwrap();
        let mut reply = extraction("doc", false);
        reply["packet"] = crate::semantic::packet(&typed, "doc").unwrap()["packet"].clone();
        run.flow.state.replies = json!({"doc":run.flow.store.put_json(&reply).unwrap()});
        run.flow.advance().unwrap();
        assert_eq!(
            units(&run),
            vec![
                (Stage::Review, Some("doc".to_owned()), Some("A".to_owned())),
                (Stage::Review, Some("doc".to_owned()), Some("B".to_owned())),
                (Stage::GlobalReview, None, None),
            ]
        );
    }

    #[test]
    fn a_review_plan_keeps_omitted_sources_as_context_only() {
        let source = input(&["doc"], &["A", "B"]);
        let omitted = source["sources"][1]["id"].as_str().unwrap().to_owned();
        let mut run = Run::new(source, |state| {
            state.review_plan = Some(
                serde_json::from_value(json!({"omitted_sources":{omitted:"Limited budget"}}))
                    .unwrap(),
            );
        });
        run.flow.advance().unwrap();
        let task = run.tasks()[0].clone();
        run.submit(&task, &extraction("doc", false));
        let review = run
            .tasks()
            .into_iter()
            .find(|task| task.stage == Stage::Review)
            .unwrap();
        let packet = run.object(&review.packet);
        assert_eq!(packet["sources"]["rows"].as_array().unwrap().len(), 1);
        assert_eq!(packet["sources"]["rows"][0][0], "s1");
        assert_eq!(
            packet["context_sources"]["rows"].as_array().unwrap().len(),
            1
        );
    }

    #[test]
    fn a_diagnostic_is_planned_as_a_repair_of_its_item() {
        let run = extracted(true);
        let tasks = run.tasks();
        assert_eq!(tasks.len(), 1);
        let task = &tasks[0];
        assert_eq!(task.stage, Stage::Repair);
        assert_eq!(task.document.as_deref(), Some("doc"));
        assert_eq!(json!(task.base), run.flow.state.replies["doc"]);
        assert_eq!(task.effort_hint.as_deref(), Some("medium"));
        let scope = run.object(&task.scope);
        assert_eq!(scope["allowed_keys"], json!(["a"]));
        assert_eq!(scope["findings"][0]["key"], "a");
        assert!(run.flow.state.escalation.is_null());
    }

    #[test]
    fn at_the_round_limit_repair_is_skipped_and_the_draft_awaits_a_decision() {
        let mut run = Run::new(input(&["doc"], &["A", "B"]), |state| {
            state.max_rounds = 1;
            state.round = 1;
        });
        run.flow.advance().unwrap();
        let task = run.tasks()[0].clone();
        run.submit(&task, &extraction("doc", true));
        assert_eq!(run.flow.state.escalation["reason"], "round_limit");
        assert!(run.tasks().iter().all(|task| task.stage.is_review()));
        run.review_all(|_| json!([]));
        assert_eq!(run.flow.state.status, WorkflowStatus::NeedsDecision);
        assert!(run.tasks().is_empty());
        assert!(run.flow.state.exports.as_object().unwrap().is_empty());
        let drafts = run.flow.state.drafts.as_object().unwrap();
        for name in [
            "design.draft.md",
            "design.draft.report.json",
            "open-issues.json",
        ] {
            assert!(drafts.contains_key(name), "{name}");
            assert!(run.flow.store.root.join("draft").join(name).is_file());
        }
        let open = run
            .flow
            .store
            .json(drafts["open-issues.json"].as_str().unwrap())
            .unwrap();
        assert_eq!(open["reason"], "round_limit");
        assert_eq!(open["reviewed"], true);
        assert!(!open["concerns"].as_array().unwrap().is_empty());
        // A run awaiting a decision stays where it is.
        let state = serde_json::to_value(&run.flow.state).unwrap();
        run.flow.advance().unwrap();
        assert_eq!(serde_json::to_value(&run.flow.state).unwrap(), state);
    }

    #[test]
    fn an_unchanged_model_with_only_known_findings_is_not_reviewed_again() {
        let mut run = extracted(false);
        run.review_all(|task| {
            if task.stage == Stage::GlobalReview {
                json!([{"message":"ambiguous","items":[],"action":"manual_triage"}])
            } else {
                json!([])
            }
        });
        assert_eq!(run.flow.state.status, WorkflowStatus::NeedsDecision);
        assert_eq!(run.flow.state.escalation["reason"], "unrepairable");
        let open = run
            .flow
            .store
            .json(run.flow.state.drafts["open-issues.json"].as_str().unwrap())
            .unwrap();
        // Its reviews were made: what they found is what is left to decide.
        assert_eq!(open["reviewed"], true);
        assert_eq!(open["concerns"][0]["finding"]["message"], "ambiguous");
    }

    #[test]
    fn a_clean_review_publishes_the_model_with_its_improvements() {
        let mut run = extracted(false);
        let improvement =
            json!({"message":"shorter name","items":["doc/a"],"action":"improvement"});
        run.review_all(|task| {
            if task.stage == Stage::Review {
                json!([improvement])
            } else {
                json!([])
            }
        });
        assert_eq!(run.flow.state.status, WorkflowStatus::Complete);
        assert!(run.tasks().is_empty());
        let exports = run.flow.state.exports.as_object().unwrap();
        for name in [
            "model.json",
            "design.md",
            "improvements.json",
            "provenance.json",
        ] {
            assert!(exports.contains_key(name), "{name}");
            assert!(run.flow.store.root.join("latest").join(name).is_file());
        }
        let improvements = run
            .flow
            .store
            .json(exports["improvements.json"].as_str().unwrap())
            .unwrap();
        assert_eq!(improvements["findings"], json!([improvement]));
        let design = String::from_utf8(
            run.flow
                .store
                .get(exports["design.md"].as_str().unwrap())
                .unwrap(),
        )
        .unwrap();
        assert!(design.ends_with("not proof of semantic completeness.\n"));
    }
}
