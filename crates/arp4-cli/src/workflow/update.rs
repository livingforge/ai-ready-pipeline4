use super::*;

impl Workflow {
    /// Takes new input, extraction replies, regions or references. Returns,
    /// for each document whose extraction a given reply replaced, what it
    /// changed in it. The state is as it was when it fails.
    pub(super) fn update(
        &mut self,
        input: Option<PathBuf>,
        replies: Vec<PathBuf>,
        regions: Option<PathBuf>,
        references: Vec<PathBuf>,
    ) -> Result<Vec<Value>> {
        let before = self.state.clone();
        let result = self.update_from(&before, input, replies, regions, references);
        if result.is_err() {
            self.state = before;
        }
        result
    }
    fn update_from(
        &mut self,
        before: &WorkflowState,
        input: Option<PathBuf>,
        replies: Vec<PathBuf>,
        regions: Option<PathBuf>,
        references: Vec<PathBuf>,
    ) -> Result<Vec<Value>> {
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
        let declared = regions
            .as_ref()
            .map(|path| read(path))
            .transpose()?
            .unwrap_or(self.store.json(&self.state.regions)?);
        if let Some(input) = input {
            let input = crate::data::canonicalize(&input)
                .with_context(|| format!("cannot read {}", input.display()))?;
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
        let given = self.given_replies(&replies)?;
        // What is replaced names no module any more.
        for reply in &given {
            if let Some(i) = reply.task {
                self.state.tasks[i].state = TaskState::Pending;
                self.state.tasks[i].reply = None;
            } else {
                self.state
                    .replies
                    .as_object_mut()
                    .unwrap()
                    .remove(&reply.document);
            }
        }
        let given = self.named_modules(given)?;
        let mut updated = Vec::new();
        let mut saved = Vec::new();
        for reply in given {
            let value = Value::Object(reply.fields);
            let digest = json!(self.store.put_json(&value)?);
            let base = match reply.task {
                Some(i) => json!(before.tasks[i].reply),
                None => before.replies[&reply.document].clone(),
            };
            if let Some(i) = reply.task {
                let task = self.state.tasks[i].clone();
                self.validate(&task, &value)?;
                self.state.tasks[i].state = TaskState::Complete;
                self.state.tasks[i].reply = digest.as_str().map(str::to_owned);
                self.state.extraction_cache[&task.id] = digest.clone();
            } else {
                self.state.replies[&reply.document] = digest.clone();
                if let Some(plans) = self.state.incremental.as_object_mut() {
                    plans.remove(&reply.document);
                }
            }
            if base != digest {
                let old = match base.as_str() {
                    Some(base) => self.store.json(base)?,
                    None => Value::Null,
                };
                updated.push(changes(&reply.document, &old, &value));
                if reply.task.is_some() {
                    saved.push((reply.document, base, value));
                }
            }
        }
        if let Some(path) = regions {
            self.state.regions = self.store.put_json(&read(&path)?)?;
        }
        if !references.is_empty() {
            self.state.references = self.load_references(&references)?;
        }
        let restarts = before.input != self.state.input
            || before.replies != self.state.replies
            || before.regions != self.state.regions
            || before.references != self.state.references;
        ensure!(
            restarts || !saved.is_empty(),
            "no input changes; failed calls require explicit retry or corrected reply"
        );
        self.validate_replies(&self.state.replies)?;
        for (document, base, reply) in saved {
            self.record_submission(
                &json!({"stage":"update","document":document,"base":base}),
                &reply,
                &json!({"actor":"external","reason":"Externally updated extraction","origin":"external"}),
                true,
                None,
            )?;
        }
        if !restarts {
            // Only saved replies of tasks not applied yet were corrected: the
            // other tasks go on as they are.
            self.unblock();
            self.save()?;
            return Ok(updated);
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
        self.save()?;
        Ok(updated)
    }

    /// The extraction replies in the files `paths`, which `init` or `update`
    /// was given, completed as `submit` completes a reply: `document` is that
    /// of an input of one document, and `packet` the document's current one.
    /// A packet given names the text the reply was made from, by its digest or
    /// by the reference a run gave for it, and must be the current text.
    pub(super) fn given_replies(&self, paths: &[PathBuf]) -> Result<Vec<Given>> {
        if paths.is_empty() {
            return Ok(vec![]);
        }
        let indexed = self.indexed_input()?;
        let documents: BTreeSet<&str> = indexed
            .get()
            .input
            .sources
            .iter()
            .map(|source| source.document.as_str())
            .collect();
        let listed = || {
            let shown: Vec<&str> = documents.iter().copied().take(LISTED_DOCUMENTS).collect();
            let more = documents.len() - shown.len();
            format!(
                "{}{}",
                shown.join(", "),
                if more == 0 {
                    String::new()
                } else {
                    format!(" and {more} more")
                }
            )
        };
        // The extraction tasks of each document.
        let mut tasks: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (i, task) in self.state.tasks.iter().enumerate() {
            if task.stage == Stage::Extract
                && let Some(document) = &task.document
            {
                tasks.entry(document).or_default().push(i);
            }
        }
        let mut others = BTreeMap::new();
        // The packet of each document and its extraction tasks, made once for
        // the replies of all its parts.
        let mut current: BTreeMap<String, (Value, Vec<(usize, Value)>)> = BTreeMap::new();
        let mut taken = BTreeSet::new();
        let mut given = Vec::new();
        for path in paths {
            let name = path.display();
            let reply = command::read_reply(path)?;
            let Value::Object(mut fields) = reply else {
                anyhow::bail!("{name}: an extraction reply is a JSON object");
            };
            let document = match (fields.get("document"), documents.len()) {
                (Some(Value::String(document)), _) => document.clone(),
                (None | Some(Value::Null), 1) => (*documents.first().unwrap()).to_owned(),
                _ => anyhow::bail!(
                    "{name}: document must name the document the reply extracts, one of {}",
                    listed()
                ),
            };
            ensure!(
                documents.contains(document.as_str()),
                "{name}: the input holds no document {document}; it holds {}",
                listed()
            );
            if !current.contains_key(&document) {
                let whole = crate::semantic::packet_in(indexed.get(), &document)?["packet"].clone();
                // Those of the document as it is now.
                let mut own = Vec::new();
                for &i in tasks.get(document.as_str()).into_iter().flatten() {
                    let packet = self.artifact(&self.state.tasks[i].packet)?;
                    if packet["packet"] == whole || packet["parent_packet"] == whole {
                        own.push((i, packet["packet"].clone()));
                    }
                }
                current.insert(document.clone(), (whole, own));
            }
            let (whole, extractions) = &current[&document];
            let packet = match fields.get("packet") {
                None | Some(Value::Null) => None,
                Some(Value::String(reference)) => {
                    let digest = self.referred_digest(reference, &mut others)?;
                    Some(json!(digest.with_context(|| format!(
                        "{name}: no run in .arp/work/workflow/ gave the packet reference {reference}; leave packet out to have the reply checked against the current text of {document}"
                    ))?))
                }
                Some(_) => anyhow::bail!("{name}: packet must be a string"),
            };
            let (packet, task) =
                self.extraction_replied(&name.to_string(), &document, extractions, whole, packet)?;
            ensure!(
                taken.insert((document.clone(), task)),
                "{name}: another file gives a reply for the same extraction of {document}"
            );
            fields.insert("document".into(), json!(document));
            fields.insert("packet".into(), packet);
            given.push(Given {
                document,
                fields,
                task,
            });
        }
        Ok(given)
    }

    /// The packet of a reply file given for `document` and the saved task
    /// whose reply it corrects; None when it replies to the whole document.
    /// `extractions` are the extraction tasks of the document, each with its
    /// packet, `whole` is the packet of the whole document and `packet` that
    /// of the file, if it has one.
    fn extraction_replied(
        &self,
        name: &str,
        document: &str,
        extractions: &[(usize, Value)],
        whole: &Value,
        packet: Option<Value>,
    ) -> Result<(Value, Option<usize>)> {
        let tasks: Vec<(usize, &Task, &Value)> = extractions
            .iter()
            .map(|(i, own)| (*i, &self.state.tasks[*i], own))
            .collect();
        let parts = tasks.iter().any(|(_, task, _)| task.partition.is_some());
        let is_saved = |task: &Task| task.state == TaskState::Complete;
        let read = |task: &Task| {
            format!(
                "read --task {} --pointer reply_template",
                self.short_id(task)
            )
        };
        let chosen = match &packet {
            Some(packet) => tasks.iter().find(|(_, _, own)| *own == packet),
            // The one that has a reply to correct.
            None => {
                let mut saved = tasks.iter().filter(|(_, task, _)| is_saved(task));
                let first = saved.next();
                ensure!(
                    saved.next().is_none(),
                    "{name}: {document} is extracted in {} parts; add the packet of the part the reply is for, as {} gives it",
                    tasks.len(),
                    first.map(|(_, task, _)| read(task)).unwrap_or_default()
                );
                first
            }
        };
        if let Some((i, task, own)) = chosen {
            if is_saved(task) {
                return Ok(((*own).clone(), Some(*i)));
            }
            ensure!(
                *own == whole,
                "{name}: this part of {document} has no accepted reply to correct yet; submit the reply to its task, {}",
                self.short_id(task)
            );
        }
        let packet = packet.unwrap_or_else(|| whole.clone());
        ensure!(
            packet != *whole || !parts,
            "{name}: {document} is being extracted in {} parts, which a reply for the whole document would drop; correct a part (its packet: {}), or the whole once every part is accepted",
            tasks.len(),
            tasks
                .first()
                .map(|(_, task, _)| read(task))
                .unwrap_or_default()
        );
        if packet != *whole {
            return Err(crate::data::Rejection(json!({"code":"reply_validation_failed","document":document,
                "diagnostics":[{"code":"stale_packet","path":"/packet",
                    "message":format!("{name} replies to another text of {document}, or to a part of it")}],
                "next_action":"Compare the reply with the current text. When it still holds, leave packet out: the reply is checked against the current text."}))
            .into());
        }
        Ok((packet, None))
    }

    /// `given` with the names of the modules their items refer to, which other
    /// replies of the run or of `given` define.
    pub(super) fn named_modules(&self, mut given: Vec<Given>) -> Result<Vec<Given>> {
        let mut vocabulary = self.module_vocabulary()?;
        for reply in &given {
            for (slug, name) in reply
                .fields
                .get("modules")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                vocabulary
                    .as_object_mut()
                    .unwrap()
                    .entry(slug.clone())
                    .or_insert_with(|| name.clone());
            }
        }
        for reply in &mut given {
            interaction::name_modules(&mut reply.fields, &vocabulary);
        }
        Ok(given)
    }
}

/// The most documents a refusal lists.
const LISTED_DOCUMENTS: usize = 10;
/// The most items of each kind that [`changes`] lists.
const LISTED_ITEMS: usize = 50;

/// An extraction reply given to `init` or `update` as a file.
pub(super) struct Given {
    pub(super) document: String,
    pub(super) fields: Map<String, Value>,
    /// The saved task whose reply it corrects; None for the whole document.
    task: Option<usize>,
}

/// What `new`, the extraction of `document`, has in place of `old`: the keys
/// of the items added and removed, the fields of each item changed, and the
/// other parts changed. A repair or link that `new` lacks is among them.
fn changes(document: &str, old: &Value, new: &Value) -> Value {
    if old.is_null() {
        return json!({"document":document,"new":true});
    }
    let items = |reply: &Value| -> BTreeMap<String, Value> {
        reply["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| Some((item["key"].as_str()?.to_owned(), item.clone())))
            .collect()
    };
    let differing = |old: &Value, new: &Value| -> Vec<String> {
        let names = |value: &Value| -> BTreeSet<String> {
            value
                .as_object()
                .into_iter()
                .flatten()
                .map(|(key, _)| key.clone())
                .collect()
        };
        names(old)
            .union(&names(new))
            .filter(|key| old.get(key.as_str()) != new.get(key.as_str()))
            .cloned()
            .collect()
    };
    let (before, after) = (items(old), items(new));
    let added: Vec<Value> = after
        .keys()
        .filter(|key| !before.contains_key(*key))
        .map(|key| json!(key))
        .collect();
    let removed: Vec<Value> = before
        .keys()
        .filter(|key| !after.contains_key(*key))
        .map(|key| json!(key))
        .collect();
    let changed: Vec<Value> = after
        .iter()
        .filter_map(|(key, item)| {
            let fields = differing(before.get(key)?, item);
            (!fields.is_empty()).then(|| json!({"key":key,"fields":fields}))
        })
        .collect();
    let other: Vec<Value> = differing(old, new)
        .into_iter()
        .filter(|key| !["items", "packet", "document"].contains(&key.as_str()))
        .map(Value::from)
        .collect();
    let mut result = json!({"document":document});
    for (name, mut list) in [
        ("added", added),
        ("removed", removed),
        ("changed", changed),
        ("other", other),
    ] {
        if list.len() > LISTED_ITEMS {
            result[format!("{name}_omitted")] = json!(list.len() - LISTED_ITEMS);
            list.truncate(LISTED_ITEMS);
        }
        if !list.is_empty() {
            result[name] = json!(list);
        }
    }
    result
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
        assert!(
            refusal(&mut run, vec![path.clone(), path])
                .ends_with("another file gives a reply for the same extraction of doc")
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
