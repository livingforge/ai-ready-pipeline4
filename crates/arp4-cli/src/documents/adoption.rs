use super::*;

/// A step taken for every document of a scope that awaits it.
pub enum Batch<'a> {
    Record {
        model: &'a str,
        actor: &'a str,
        prompt: &'a Path,
    },
    Adopt,
    Review {
        reviewer: &'a str,
    },
}
impl Batch<'_> {
    /// The command, as a plan names it.
    pub fn action(&self) -> &'static str {
        match self {
            Batch::Record { .. } => "record",
            Batch::Adopt => "adopt",
            Batch::Review { .. } => "review",
        }
    }
    /// The key that lists the documents the step was taken for.
    pub fn done(&self) -> &'static str {
        match self {
            Batch::Record { .. } => "recorded",
            Batch::Adopt => "adopted",
            Batch::Review { .. } => "reviewed",
        }
    }
    /// The state a document is left in, as the command on one document reports it.
    pub fn state(&self) -> &'static str {
        match self {
            Batch::Record { .. } => "recorded",
            Batch::Adopt => "needs_review",
            Batch::Review { .. } => "reviewed",
        }
    }
    fn awaits(&self) -> &'static str {
        match self {
            Batch::Record { .. } => "needs_record",
            Batch::Adopt => "ready_to_adopt",
            Batch::Review { .. } => "needs_review",
        }
    }
    fn area(&self) -> &'static str {
        match self {
            Batch::Review { .. } => "documents",
            _ => "changes",
        }
    }
}

/// What adoption reads of an inspection of a proposal.
struct Found {
    /// The ID its document.yml records.
    document_id: Value,
    /// The fingerprint of its content.
    fingerprint: String,
    /// Whether its original is the one extracted.
    source_current: bool,
}

impl Store {
    /// Whether `id` names a folder of documents rather than one document.
    pub fn is_folder(&self, id: &str) -> Result<bool> {
        document_id(id)?;
        let mut ids = self.ids("documents", Some(id))?;
        ids.extend(self.ids("changes", Some(id))?);
        Ok(if ids.is_empty() {
            under(&self.sources()?, id)?.is_dir()
        } else {
            ids.iter().any(|found| found != id)
        })
    }

    /// Takes `batch` for every document at or below `scope`, or for every document,
    /// whose state awaits it; the others are listed as skipped with their state.
    /// With `expect`, a plan saved by a dry run, only the documents it lists are
    /// taken, and only while their content is the one it lists. A document that
    /// fails is listed with the reason and the others go on.
    pub fn batch(
        &self,
        batch: &Batch,
        scope: Option<&str>,
        expect: Option<&Value>,
        dry_run: bool,
    ) -> Result<Value> {
        match batch {
            Batch::Record {
                model,
                actor,
                prompt,
            } => {
                nonempty(model)?;
                nonempty(actor)?;
                fs::read(prompt).with_context(|| format!("read {}", prompt.display()))?;
            }
            Batch::Adopt => {}
            Batch::Review { reviewer } => nonempty(reviewer)?,
        }
        if let Some(scope) = scope {
            document_id(scope)?;
            let mut ids = self.ids("documents", Some(scope))?;
            ids.extend(self.ids("changes", Some(scope))?);
            ensure!(!ids.is_empty(), "no document at or below {scope}");
        }
        let expected = match expect {
            Some(plan) => {
                ensure!(
                    plan["action"] == batch.action(),
                    "the plan is for {}, not {}",
                    plan["action"],
                    batch.action()
                );
                let mut documents = BTreeMap::new();
                for document in array(&plan["documents"])? {
                    documents.insert(
                        string(&document["document_id"])?,
                        string(&document["content"])?,
                    );
                }
                Some(documents)
            }
            None => None,
        };
        let area = under(&self.arp, batch.area())?;
        let mut found = vec![];
        for id in self.ids(batch.area(), scope)? {
            let dir = under(&area, &id)?;
            found.push((id, dir));
        }
        // Each is taken right after it is found to await the step, while what
        // its inspection found is known: only so many inspections are kept.
        let work = |(id, dir): &(String, PathBuf)| -> std::result::Result<Result<Value>, Value> {
            let row = self.awaiting(batch, id, dir, expected.as_ref())?;
            if dry_run {
                return Ok(Ok(json!({"document_id":id,"content":row["content"]})));
            }
            let taken = match batch {
                Batch::Record {
                    model,
                    actor,
                    prompt,
                } => self.record(id, model, actor, prompt).map(|_| ()),
                Batch::Adopt => self.adopt_awaiting(dir, &row),
                Batch::Review { reviewer } => self.review(id, reviewer).map(|_| ()),
            };
            Ok(taken.map(|()| json!(id)))
        };
        let large = |(id, _): &(String, PathBuf)| self.large_source(id);
        let results = if dry_run {
            // Nothing is written, not even the folder of the stages.
            crate::data::in_turn(&found, large, work)
        } else {
            self.beside_each_other(&found, large, work)?
        };
        let mut planned = vec![];
        let mut skipped = vec![];
        let mut done = vec![];
        let mut failed = vec![];
        for ((id, _), result) in found.iter().zip(results) {
            match result {
                Err(skip) => skipped.push(skip),
                Ok(Ok(plan)) if dry_run => planned.push(plan),
                Ok(Ok(taken)) => done.push(taken),
                Ok(Err(error)) => {
                    failed.push(json!({"document_id":id,"reason":format!("{error:#}")}));
                }
            }
        }
        if dry_run {
            return Ok(json!({"planned":planned,"skipped":skipped}));
        }
        let mut result = json!({"skipped":skipped,"failed":failed});
        result[batch.done()] = json!(done);
        Ok(result)
    }

    /// The status row of the document or proposal `id` in `dir` when it awaits
    /// `batch` and is, with a plan, as `expected` lists it. Otherwise the error
    /// is what the reply lists it as skipped with.
    fn awaiting(
        &self,
        batch: &Batch,
        id: &str,
        dir: &Path,
        expected: Option<&BTreeMap<&str, &str>>,
    ) -> std::result::Result<Value, Value> {
        let row = self.state(id, dir, false);
        let mut skip = json!({"document_id":id,"state":row["state"]});
        // A proposal import made that nobody changed awaits adoption too.
        let as_extracted = matches!(batch, Batch::Adopt)
            && row["state"] == "needs_record"
            && row["content"].as_str().is_some_and(|content| {
                read(&dir.join("proposal.json"), Some("proposal")).is_ok_and(|plan| {
                    self.holds_as_extracted(id, dir, &plan, content)
                        .unwrap_or(false)
                })
            });
        if row["state"] != batch.awaits() && !as_extracted {
            if row["blockers"].as_array().is_some_and(|b| !b.is_empty()) {
                skip["blockers"] = row["blockers"].clone();
            }
            if let Some(error) = row.get("error") {
                skip["error"] = error.clone();
            }
            // As import --adopt says why it left a proposal.
            if matches!(batch, Batch::Adopt)
                && row["state"] == "needs_record"
                && let Ok(Some(reason)) = self.kept_from_proposal(id)
            {
                skip["reason"] = json!(reason);
            }
            return Err(skip);
        }
        if !matches!(batch, Batch::Review { .. }) && row["no_changes"] == true {
            skip["reason"] = json!("no_changes");
            return Err(skip);
        }
        if let Some(expected) = expected {
            let reason = match expected.get(id) {
                None => Some("not_planned"),
                Some(content) if row["content"] != *content => Some("changed_since_plan"),
                Some(_) => None,
            };
            if let Some(reason) = reason {
                skip["reason"] = json!(reason);
                return Err(skip);
            }
        }
        Ok(row)
    }

    /// Adopts the proposal in `dir`, which [`Self::awaiting`] just found to
    /// await it with the status `row`, on what that found.
    fn adopt_awaiting(&self, dir: &Path, row: &Value) -> Result<()> {
        let found = Found {
            document_id: row["document_id"].clone(),
            fingerprint: string(&row["content"])?.to_owned(),
            source_current: row["source_current"] == true,
        };
        let plan = read(&dir.join("proposal.json"), Some("proposal"))?;
        // Not recorded, it awaits adoption only as import extracted it.
        if row["state"] == "needs_record" {
            self.adopt_extracted(dir, &plan, &found)?;
        } else {
            self.adopt_inspected(dir, &plan, &found)?;
        }
        Ok(())
    }

    pub(super) fn formation(&self, dir: &Path) -> Result<(Value, String)> {
        let path = self.management(dir)?.join("formation.json");
        if !path.is_file()
            && let Ok(id) = dir.strip_prefix(self.arp.join("changes"))
        {
            // Agents adopted proposals they had not recorded and met a bare
            // "file not found" for this file.
            let id = id.to_string_lossy().replace('\\', "/");
            bail!(
                "the proposal of {id} is not recorded and holds more than import extracted: `documents record {id} --model <model> --actor <actor> --prompt <file>` records how it was formed, then adopt it (a proposal nobody changed since import is adopted as extracted by `documents adopt {id}` alone)"
            );
        }
        let f = read(&path, Some("formation"))?;
        let key = hash(&encoded(&f));
        if formed_by_arp(&f) {
            ensure!(
                !dir.join("prompt.txt").exists(),
                "prompt.txt beside a formation by {}",
                f["by"].as_str().unwrap_or_default()
            );
        } else {
            ensure!(
                hash(&fs::read(dir.join("prompt.txt"))?) == f["prompt_sha256"],
                "formation prompt changed"
            );
        }
        Ok((f, key))
    }
    /// Why the adopted document of `id` keeps what it holds against a new
    /// import: `reviewed` when it has a review, `edited` when its content is not
    /// what import or apply extracted from its original. None when there is no
    /// adopted document, or it holds what was extracted, so adopting a new
    /// import loses nothing, or the new import reads as the content its review
    /// confirmed, which adopting it keeps.
    pub(super) fn kept_from_import(&self, id: &str) -> Result<Option<&'static str>> {
        let dir = self.document(id)?;
        if !dir.join("document.yml").is_file() {
            return Ok(None);
        }
        if dir.join("review.json").exists() {
            let kept = match self.current_review(&dir)? {
                Some(review) => review["reading"] == self.reading(&self.proposal(id)?)?,
                None => false,
            };
            return Ok((!kept).then_some("reviewed"));
        }
        let (f, _) = self.formation(&dir)?;
        Ok(
            if formed_by_arp(&f)
                && self.fingerprint(&dir)?.is_some_and(|content| {
                    self.names_content(&dir, &f, "content", &content, &Planned::new())
                        .unwrap_or(false)
                })
            {
                None
            } else {
                Some("edited")
            },
        )
    }
    /// Why the proposal of `id`, not recorded and holding what import
    /// extracted, is not adopted as extracted: what the adopted document keeps
    /// (see [`Self::kept_from_import`]). None for a proposal that is recorded
    /// or was changed, or that is adopted as extracted.
    pub fn kept_from_proposal(&self, id: &str) -> Result<Option<&'static str>> {
        let dir = self.proposal(id)?;
        if dir.join("formation.json").exists() {
            return Ok(None);
        }
        let plan = read(&dir.join("proposal.json"), Some("proposal"))?;
        let Some(content) = self.fingerprint(&dir)? else {
            return Ok(None);
        };
        if !self.names_content(&dir, &plan, "extracted", &content, &Planned::new())? {
            return Ok(None);
        }
        self.kept_from_import(id)
    }
    /// What adopting the proposal of `id` takes when the adopted document
    /// keeps its work from it for `reason`: what it tells and the commands.
    pub fn adoption_over_work(id: &str, reason: &str) -> (String, [String; 3]) {
        let word = command_word(id);
        let work = if reason == "reviewed" {
            "has a review, of what it holds with any edits not written to its original"
        } else {
            "holds edits not written to its original, or content someone formed"
        };
        (
            format!(
                "The adopted document of {id} {work}, which adopting the proposal replaces: see what changes with documents diff, ask the user whether the original as it is now takes its place, then record and adopt the proposal and make again the edits still wanted. To keep the document instead, documents discard drops the proposal, and the original it was made from is put back."
            ),
            [
                format!("arp4 documents diff {word} --proposal"),
                format!(
                    "arp4 documents record {word} --model <model> --actor <actor> --prompt <file>"
                ),
                format!("arp4 documents adopt {word}"),
            ],
        )
    }
    /// Whether the original of `id` is one worked on with no other large one
    /// beside it.
    fn large_source(&self, id: &str) -> bool {
        self.source_path(id)
            .is_ok_and(|source| import::large_original(&self.root.join(source)))
    }
    /// [`Self::adopt_import`] of each of `ids`, several at once, with the
    /// results in their order.
    pub fn adopt_imports(&self, ids: &[String]) -> Result<Vec<Result<Value>>> {
        let large = |id: &String| self.large_source(id);
        self.beside_each_other(ids, large, |id| self.adopt_import(id))
    }
    /// Adopts the proposal import just made of `id` as it is, recorded as formed
    /// by import rather than by an actor, model and prompt. The adopted document
    /// is then `imported` until its content is edited. A proposal is left for
    /// record and adopt, with the reason, when the adopted document keeps edits
    /// or a review (see [`Self::kept_from_import`]).
    pub fn adopt_import(&self, id: &str) -> Result<Value> {
        if let Some(reason) = self.kept_from_import(id)? {
            return Ok(json!({"document_id":id,"state":"needs_record","not_adopted":reason}));
        }
        let dir = self.proposal(id)?;
        ensure!(
            !dir.join("formation.json").exists(),
            "proposal already recorded; adopt it"
        );
        let found = self.found(&dir)?;
        let plan = read(&dir.join("proposal.json"), Some("proposal"))?;
        self.adopt_extracted(&dir, &plan, &found)
    }
    /// What adoption reads of an inspection of the proposal in `dir`; the rest
    /// of the inspection is let go.
    fn found(&self, dir: &Path) -> Result<Found> {
        let (inspected, _) = self.inspect_records(dir, false, false)?;
        Ok(Found {
            document_id: inspected.meta["document_id"].clone(),
            fingerprint: inspected.fingerprint,
            source_current: inspected.source_current,
        })
    }
    /// Adopts the proposal in `dir`, whose `plan` is its proposal.json and
    /// which was found to hold what import extracted, recorded as formed by
    /// import. It is not inspected again: the formation written here is no part
    /// of what inspection reads of a proposal.
    fn adopt_extracted(&self, dir: &Path, plan: &Value, found: &Found) -> Result<Value> {
        let f = json!({"schema_version":"1","content":found.fingerprint,"by":"import"});
        write(&dir.join("formation.json"), &f)?;
        let mut adopted = self.adopt_inspected(dir, plan, found)?;
        if adopted.get("state").is_none() {
            adopted["state"] = json!("adopted_as_extracted");
        }
        Ok(adopted)
    }
    /// Records the proposal of `id`, which ARP made by `by` without anyone
    /// forming it, as formed so, ready to adopt with no record, as apply
    /// records the extraction it makes.
    pub(super) fn record_formed_by_arp(&self, id: &str, by: &str) -> Result<()> {
        let dir = self.proposal(id)?;
        let (formed, _) = self.inspect_records(&dir, false, false)?;
        write(
            &dir.join("formation.json"),
            &json!({"schema_version":"1","content":formed.fingerprint,"by":by}),
        )
    }
    pub fn record(&self, id: &str, model: &str, actor: &str, prompt: &Path) -> Result<Value> {
        nonempty(model)?;
        nonempty(actor)?;
        let dir = self.proposal_to(id, "record")?;
        let (result, _) = self.inspect_records(&dir, false, false)?;
        // Agents gave the prompt itself for the file that holds it.
        ensure!(
            prompt.is_file(),
            "--prompt names the file that holds the prompt the proposal was formed with, and {} is no file: write the prompt to a file and give its path",
            prompt.display()
        );
        let raw = fs::read(prompt)?;
        let prompt_hash = hash(&raw);
        let f = json!({"schema_version":"1","content":result.fingerprint,"actor":actor,"model":model,"prompt_sha256":prompt_hash});
        replace(&dir.join("prompt.txt"), &raw)?;
        write(&dir.join("formation.json"), &f)?;
        Ok(f)
    }
    pub fn review(&self, id: &str, reviewer: &str) -> Result<Value> {
        nonempty(reviewer)?;
        let dir = self.document(id)?;
        let (result, _) = self.inspect_records(&dir, false, false)?;
        let (_, key) = self.formation(&dir)?;
        let reading = self.reading(&dir)?;
        let r = json!({"schema_version":reading::REVIEW_VERSION,"content":result.fingerprint,
            "reading":reading,"reviewer":reviewer,"formation":key});
        ensure!(
            self.fingerprint(&dir)?.as_deref() == Some(&result.fingerprint),
            "document changed during review"
        );
        write(&self.management(&dir)?.join("review.json"), &r)?;
        Ok(r)
    }
    /// Who the review of the document `id` records, when it has one: the
    /// reviewer an apply given none writes the export back for.
    pub fn reviewer(&self, id: &str) -> Result<Option<String>> {
        let dir = self.document(id)?;
        let Ok(bytes) = fs::read(self.management(&dir)?.join("review.json")) else {
            return Ok(None);
        };
        let review: Value = serde_json::from_slice(&bytes).context("review.json")?;
        Ok(review["reviewer"].as_str().map(str::to_owned))
    }
    pub fn adopt(&self, id: &str) -> Result<Value> {
        let proposal = self.proposal_to(id, "adopt")?;
        let plan = read(&proposal.join("proposal.json"), Some("proposal"))?;
        let found = self.found(&proposal)?;
        if self.holds_as_extracted(id, &proposal, &plan, &found.fingerprint)? {
            return self.adopt_extracted(&proposal, &plan, &found);
        }
        if let Some(reason) = self.kept_from_proposal(id)? {
            let (message, next) = Self::adoption_over_work(id, reason);
            return Err(
                Rejection(json!({"code":"adopted_document_kept","message":message,
                "not_adopted":reason,"next_actions":next}))
                .into(),
            );
        }
        // What apply or supersede extracted holds no edits to review: status
        // lists it adopted as extracted, and so does the reply.
        let extracted = self
            .formation(&proposal)
            .is_ok_and(|(f, _)| formed_by_arp(&f));
        let mut adopted = self.adopt_inspected(&proposal, &plan, &found)?;
        if extracted && adopted.get("state").is_none() {
            adopted["state"] = json!("adopted_as_extracted");
        }
        Ok(adopted)
    }
    /// Whether the proposal of `id` holds what import extracted, not
    /// recorded, so that `documents adopt` takes it as extracted.
    pub fn proposal_as_extracted(&self, id: &str) -> Result<bool> {
        let dir = self.proposal(id)?;
        let plan = read(&dir.join("proposal.json"), Some("proposal"))?;
        let Some(content) = self.fingerprint(&dir)? else {
            return Ok(false);
        };
        self.holds_as_extracted(id, &dir, &plan, &content)
    }
    /// Whether the proposal of `id` at `dir`, whose `plan` is its
    /// proposal.json and whose content has the fingerprint `content`, is not
    /// recorded and holds what import extracted, so adopt takes it as
    /// extracted, as import --adopt does, with no record. Not when the adopted
    /// document keeps edits or a review that adopting it would lose.
    pub(super) fn holds_as_extracted(
        &self,
        id: &str,
        dir: &Path,
        plan: &Value,
        content: &str,
    ) -> Result<bool> {
        Ok(!dir.join("formation.json").exists()
            && self.names_content(dir, plan, "extracted", content, &Planned::new())?
            && self.kept_from_import(id)?.is_none())
    }
    /// Adopts `proposal`, whose `plan` is its proposal.json, on what its
    /// inspection `found`. The files of both are hashed again before the
    /// proposal is put in place, as they may have changed since.
    fn adopt_inspected(&self, proposal: &Path, plan: &Value, found: &Found) -> Result<Value> {
        let Found {
            document_id,
            fingerprint,
            source_current,
        } = found;
        let (f, formation) = self.formation(proposal)?;
        ensure!(
            plan["document_id"] == *document_id
                && self.names_content(proposal, &f, "content", fingerprint, &Planned::new())?,
            "proposal changed after record; record again"
        );
        let doc_id = string(&plan["document_id"])?;
        let current = self.document(doc_id)?;
        let base = plan["base"].as_str();
        let held = self.fingerprint(&current)?;
        ensure!(held.as_deref() == base, "authority changed since import");
        ensure!(source_current, "source changed; re-import before adoption");
        if held.as_ref() == Some(fingerprint) {
            remove_folder(
                proposal,
                "remove the proposal holding what the document holds",
            )?;
            remove_empty_directories(proposal.parent().unwrap(), &self.arp);
            self.remove_views(doc_id, false)?;
            return Ok(
                json!({"state":"skipped","reason":"no_changes","document_id":doc_id,"document":current}),
            );
        }
        let review = self.kept_review(&current, proposal, &formation)?;
        let registry_entries = self.registry_entries_changed(&current, proposal)?;
        ensure!(
            self.fingerprint(&current)?.as_deref() == base
                && self.fingerprint(proposal)?.as_ref() == Some(fingerprint),
            "document changed during adoption"
        );
        let dest = current.clone();
        self.put_in_place(proposal, &dest, review.as_ref())?;
        remove_empty_directories(proposal.parent().unwrap(), &self.arp);
        self.remove_views(doc_id, false)?;
        let mut adopted = json!({"document_id":doc_id,"document":dest});
        if review.is_some() {
            adopted["state"] = json!("reviewed");
            adopted["review"] = json!("kept");
        }
        if !registry_entries.is_empty() {
            adopted["detail"] = json!(format!(
                "The registry records in registry_entries quote passages this adoption changed or removed, or passages beside them, or depend on records that do; their evidence and approvals stay as they were: tell the user, then capture {doc_id} again and check them with spec registry apply"
            ));
            adopted["registry_entries"] = json!(registry_entries);
        }
        Ok(adopted)
    }
    /// Moves the folder `proposal` to `dest`, in place of the adopted document
    /// there, with `review` as its review and without its proposal.json. Its
    /// files are those import and record flushed to the disk: copied, each
    /// would be flushed again, which took most of the time of an adoption.
    /// When a step fails, the proposal and the adopted document are put back
    /// as they were.
    fn put_in_place(&self, proposal: &Path, dest: &Path, review: Option<&Value>) -> Result<()> {
        let stage = Stage::new_in(&under(&self.arp, "work")?, &self.arp)?;
        let ready = stage.path().join("ready");
        // Written before anything moves: the steps after it only rename.
        let kept = stage.path().join("review.json");
        if let Some(review) = review {
            write(&kept, review)?;
        }
        let mut steps = vec![(
            proposal.to_owned(),
            ready.clone(),
            "take the proposal to adopt it",
        )];
        // Records of the proposal that are none of the document.
        for name in ["proposal.json", "review.json"] {
            if proposal.join(name).exists() {
                steps.push((
                    ready.join(name),
                    stage.path().join(format!("proposal-{name}")),
                    "set a record of the proposal aside",
                ));
            }
        }
        if review.is_some() {
            steps.push((kept, ready.join("review.json"), "keep the review"));
        }
        if dest.exists() {
            steps.push((
                dest.to_owned(),
                stage.path().join("previous"),
                "set the adopted document aside",
            ));
        }
        steps.push((
            ready,
            dest.to_owned(),
            "put the proposal in place of the document",
        ));
        let parent = dest.parent().unwrap();
        let _placing = import::placing();
        fs::create_dir_all(parent)?;
        for (done, (from, to, what)) in steps.iter().enumerate() {
            let Err(error) = move_path(from, to, what) else {
                continue;
            };
            for (from, to, what) in steps[..done].iter().rev() {
                if let Err(restore) = move_path(to, from, &format!("undo: {what}")) {
                    let recovery = stage.keep();
                    anyhow::bail!(
                        "adoption failed: {error:#}; rollback failed: {restore:#}; recovery data: {}",
                        recovery.display()
                    );
                }
            }
            remove_empty_directories(parent, &self.arp);
            return Err(error);
        }
        // Only the adopted current document survives. Git owns its prior versions.
        Ok(())
    }
}
impl Store {
    /// The registry records that adopting the proposal at `proposal` leaves
    /// to be checked again: those quoting passages of the document at
    /// `current` it changes or removes, or passages under the same headings,
    /// and those depending on them, as diff --proposal tells in source_impact.
    /// Only text originals are compared so.
    fn registry_entries_changed(&self, current: &Path, proposal: &Path) -> Result<Vec<String>> {
        if !under(&self.arp, "registry")?
            .join("registry.json")
            .is_file()
        {
            return Ok(vec![]);
        }
        let after = self.inspect_records(proposal, false, false)?.0.extraction;
        let Some(impact) = self.source_impact(current, &after)? else {
            return Ok(vec![]);
        };
        let mut entries = BTreeSet::new();
        for change in array(&impact["changes"])? {
            if change["review_required"] == true {
                for entry in array(&change["affected_entries"])? {
                    entries.insert(string(entry)?.to_owned());
                }
            }
        }
        Ok(entries.into_iter().collect())
    }
}
/// Whether formation `f` records content ARP extracted, by import or by
/// apply, rather than formed by an actor with a model and prompt.
pub(super) fn formed_by_arp(f: &Value) -> bool {
    f["by"].is_string()
}

impl Store {
    /// Writes the latest export of the reviewed document `id` to its
    /// original, once the `reviewer` confirms its layout with `reason`, then
    /// extracts the original again as a proposal recorded as formed by apply,
    /// ready to adopt. When the original written is the one there, the
    /// document is `unchanged`.
    pub fn apply(
        &self,
        id: &str,
        reviewer: &str,
        reason: &str,
        layout_reviewed: bool,
        form_differences_accepted: bool,
    ) -> Result<Value> {
        let inspected = self.inspect(&self.document(id)?, true)?;
        ensure!(
            inspected.source_current,
            "source changed; re-import before apply"
        );
        self.ensure_approved(id, &inspected.fingerprint)?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        // The interpretation of the original as it is now, carried onto the one
        // written below. Its replay checks the original, so it is taken first.
        let excel = inspected.extraction["parser"]
            .as_str()
            .is_some_and(|parser| parser.contains(";cells/"));
        let carry = match self.interpretation(&inspected)? {
            Some((structure, _)) if excel => Some(Carry {
                structure,
                operations: excel::parse_operations(
                    array(&inspected.mappings["operations"])?,
                    &inspected.extraction.sheets,
                )?,
                extraction: inspected.extraction.clone(),
                carrier: crate::document_structure::Carrier::Apply,
            }),
            _ => None,
        };
        let before = fs::read(&source)?;
        let (updated, report) = self.confirm_export(
            id,
            &inspected,
            reviewer,
            reason,
            layout_reviewed,
            form_differences_accepted,
        )?;
        ensure!(fs::read(&source)? == before, "source changed during apply");
        // An original written back as it was is the version adopted, so
        // nothing is written or extracted again, as an import of it would not.
        if updated == before {
            return Ok(
                json!({"state":"unchanged", "document_id":id, "source":inspected.meta["source"]["path"], "report":report}),
            );
        }
        replace(&source, &updated)?;
        self.spend_approval(id)?;
        let proposal = match self.import_original(&source, id, carry.as_ref()) {
            Ok(proposal) => proposal,
            Err(error) => {
                ensure!(
                    fs::read(&source)? == updated,
                    "apply failed and source changed; restore using Git"
                );
                replace(&source, &before)?;
                return Err(error);
            }
        };
        // Nobody formed the new extraction: it is recorded as formed by apply,
        // ready to adopt, unless its content is changed before.
        let dir = self.proposal(id)?;
        let (formed, _) = self.inspect_records(&dir, false, false)?;
        write(
            &dir.join("formation.json"),
            &json!({"schema_version":"1","content":formed.fingerprint,"by":"apply"}),
        )?;
        let mut result = json!({"state":"ready_to_adopt", "document_id":id, "source":inspected.meta["source"]["path"], "proposal":proposal["proposal"], "report":report});
        if let Some(structure) = proposal.get("structure") {
            result["structure"] = structure.clone();
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn page(text: &str) -> Vec<u8> {
        format!("<p>{text}</p>").into_bytes()
    }

    fn error(result: Result<Value>) -> String {
        format!("{:#}", result.expect_err("not refused"))
    }

    /// A file holding a prompt, apart from the originals.
    fn prompt(project: &Project) -> PathBuf {
        let path = project.temp.path().join("prompt.txt");
        fs::write(&path, "整理する").unwrap();
        path
    }

    /// Changes the value A1 of the proposal of [`BOOK`] from `before`.
    fn edit_proposal(project: &Project, before: &str, after: &str) {
        let (base, sha) = project.store.edit_bases(BOOK, true).unwrap();
        let request = json!({"base":base,"source_sha256":sha,"actor":"test","reason":"test",
            "edits":[{"sheet":"S","cell":"A1","before":before,"after":after}]});
        project
            .store
            .edit_values(BOOK, true, &request, false)
            .unwrap();
    }

    fn one_cell(text: &str) -> Vec<u8> {
        book(&cells(&[("A1", text)])).bytes()
    }

    #[test]
    fn an_untouched_proposal_is_adopted_without_a_record() {
        let project = Project::empty();
        project.import("one.html", &page("一"));
        let store = &project.store;
        assert!(store.proposal_as_extracted("one.html").unwrap());
        let adopted = store.adopt("one.html").unwrap();
        assert_eq!(adopted["state"], "adopted_as_extracted");
        assert!(store.ids("changes", None).unwrap().is_empty());
        assert!(!store.arp.join("changes").exists(), "no empty folder");
        assert_eq!(store.reviewer("one.html").unwrap(), None);
        // Nothing is left to adopt.
        assert!(store.adopt("one.html").is_err());
    }

    #[test]
    fn an_edited_proposal_is_recorded_before_it_is_adopted() {
        let project = Project::empty();
        project.import(BOOK, &one_cell("前"));
        edit_proposal(&project, "前", "後");
        let store = &project.store;
        assert!(!store.proposal_as_extracted(BOOK).unwrap());
        assert!(error(store.adopt(BOOK)).contains("is not recorded and holds more than import"));
        let prompt = prompt(&project);
        assert!(error(store.record(BOOK, " ", "actor", &prompt)).contains("nonempty"));
        let given = store.record(BOOK, "model", "actor", Path::new("整理する"));
        assert!(error(given).contains("--prompt names the file"));
        let formed = store.record(BOOK, "model", "actor", &prompt).unwrap();
        assert_eq!(formed["prompt_sha256"], hash("整理する".as_bytes()));
        // An edit after the record is not what was recorded.
        edit_proposal(&project, "後", "再");
        assert!(error(store.adopt(BOOK)).contains("proposal changed after record"));
        store.record(BOOK, "model", "actor", &prompt).unwrap();
        let adopted = store.adopt(BOOK).unwrap();
        assert!(adopted.get("state").is_none());
        assert_eq!(project.shown("S"), ["A1=再"]);
        assert!(store.document(BOOK).unwrap().join("prompt.txt").is_file());
    }

    #[test]
    fn edits_of_the_adopted_document_are_kept_from_a_new_import() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        let store = &project.store;
        assert_eq!(store.kept_from_import("none.xlsx").unwrap(), None);
        assert_eq!(store.kept_from_import(BOOK).unwrap(), None);
        project
            .values(json!([{"sheet":"S","cell":"A1","before":"一","after":"二"}]))
            .unwrap();
        assert_eq!(store.kept_from_import(BOOK).unwrap(), Some("edited"));
        project.import(BOOK, &one_cell("三"));
        assert_eq!(
            store.adopt_import(BOOK).unwrap(),
            json!({"document_id":BOOK,"state":"needs_record","not_adopted":"edited"})
        );
        assert_eq!(store.ids("changes", None).unwrap(), [BOOK]);
    }

    #[test]
    fn a_review_is_kept_from_a_new_import_that_reads_otherwise() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        let store = &project.store;
        store.review(BOOK, "確認者").unwrap();
        project.import(BOOK, &one_cell("三"));
        assert_eq!(store.kept_from_import(BOOK).unwrap(), Some("reviewed"));
        let kept = store.adopt_import(BOOK).unwrap();
        assert_eq!(kept["not_adopted"], "reviewed");
    }

    #[test]
    fn a_proposal_is_adopted_only_on_the_original_it_was_made_from() {
        let project = Project::empty();
        project.import("one.html", &page("一"));
        fs::write(project.original("one.html"), page("二")).unwrap();
        assert!(error(project.store.adopt("one.html")).contains("source changed"));
    }

    #[test]
    fn a_proposal_is_adopted_only_on_the_document_it_was_made_for() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        project.import(BOOK, &one_cell("二"));
        let store = &project.store;
        store
            .record(BOOK, "model", "actor", &prompt(&project))
            .unwrap();
        // The adopted document is edited after the proposal was made.
        let current = fs::read(project.original(BOOK)).unwrap();
        fs::write(project.original(BOOK), one_cell("一")).unwrap();
        project
            .values(json!([{"sheet":"S","cell":"A1","before":"一","after":"別"}]))
            .unwrap();
        let shown = project.shown("S");
        fs::write(project.original(BOOK), current).unwrap();
        assert!(error(store.adopt(BOOK)).contains("authority changed since import"));
        fs::write(project.original(BOOK), one_cell("一")).unwrap();
        assert_eq!(project.shown("S"), shown);
    }

    /// The adopted document takes the files of the proposal, and nothing of
    /// the adoption is left beside it.
    #[test]
    fn an_adopted_proposal_leaves_only_the_document() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        project.import(BOOK, &one_cell("二"));
        let store = &project.store;
        let mut proposed = store.snapshot_files(BOOK, true).unwrap();
        assert!(proposed.remove("proposal.json").is_some());
        store.adopt(BOOK).unwrap();
        let mut adopted = project.files();
        assert!(adopted.remove("formation.json").is_some());
        assert_eq!(adopted, proposed);
        assert!(!store.arp.join("changes").exists());
        assert!(!store.arp.join("work").exists());
    }

    /// An adoption Windows refuses, as another program holds a file open,
    /// leaves the proposal and the adopted document as they were, whichever
    /// of the two the file is of, and goes through once it is let go.
    #[cfg(windows)]
    #[test]
    fn an_adoption_that_fails_puts_the_proposal_and_the_document_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        project.import(BOOK, &one_cell("二"));
        let store = &project.store;
        store
            .record(BOOK, "model", "actor", &prompt(&project))
            .unwrap();
        let proposed = store.snapshot_files(BOOK, true).unwrap();
        let adopted = project.files();
        for (folder, step) in [
            (store.proposal(BOOK).unwrap(), "take the proposal"),
            (
                store.document(BOOK).unwrap(),
                "set the adopted document aside",
            ),
        ] {
            let held = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(folder.join("layout.yml"))
                .unwrap();
            let refused = error(store.adopt(BOOK));
            assert!(refused.contains(step), "{refused}");
            drop(held);
            assert_eq!(store.snapshot_files(BOOK, true).unwrap(), proposed);
            assert_eq!(project.files(), adopted);
            assert!(!store.arp.join("work").exists());
        }
        store.adopt(BOOK).unwrap();
        assert_eq!(project.shown("S"), ["A1=二"]);
    }

    #[test]
    fn a_batch_takes_what_awaits_it_and_lists_the_rest() {
        let project = Project::empty();
        project.adopt("a/done.html", &page("済"));
        project.import("a/new.html", &page("新"));
        project.import("b/other.html", &page("他"));
        let store = &project.store;
        let adopt = |scope, dry_run| store.batch(&Batch::Adopt, Some(scope), None, dry_run);
        let planned = adopt("a", true).unwrap();
        assert_eq!(planned["planned"].as_array().unwrap().len(), 1);
        assert_eq!(planned["planned"][0]["document_id"], "a/new.html");
        assert_eq!(store.ids("changes", None).unwrap().len(), 2, "only planned");
        let done = adopt("a", false).unwrap();
        assert_eq!(done["adopted"], json!(["a/new.html"]));
        assert_eq!(done["failed"], json!([]));
        assert_eq!(store.ids("changes", None).unwrap(), ["b/other.html"]);
        assert!(error(adopt("c", false)).contains("no document at or below c"));
        let blank = Batch::Review { reviewer: " " };
        assert!(store.batch(&blank, None, None, false).is_err());
        let reviewed = store
            .batch(&Batch::Review { reviewer: "者" }, None, None, false)
            .unwrap();
        // Documents adopted as extracted await no review.
        assert_eq!(reviewed["reviewed"], json!([]));
        assert_eq!(reviewed["skipped"].as_array().unwrap().len(), 2);
    }

    /// A batch adopts proposals recorded and those import extracted alike, as
    /// adopting each does.
    #[test]
    fn a_batch_adopts_recorded_and_extracted_proposals() {
        let project = Project::empty();
        project.import(BOOK, &one_cell("前"));
        project.import("one.html", &page("一"));
        edit_proposal(&project, "前", "後");
        let store = &project.store;
        let adopt = || store.batch(&Batch::Adopt, None, None, false).unwrap();
        // The edited one is left until it is recorded.
        let first = adopt();
        assert_eq!(first["adopted"], json!(["one.html"]));
        assert_eq!(first["skipped"][0]["state"], "needs_record");
        store
            .record(BOOK, "model", "actor", &prompt(&project))
            .unwrap();
        assert_eq!(adopt()["adopted"], json!([BOOK]));
        assert_eq!(project.shown("S"), ["A1=後"]);
        let state = |id| {
            let dir = store.document(id).unwrap();
            store.state(id, &dir, false)["state"].clone()
        };
        assert_eq!(state("one.html"), "adopted_as_extracted");
        assert_eq!(state(BOOK), "needs_review");
    }

    /// A batch works on several documents at once: its lists stay in the order
    /// of the IDs, one that cannot be adopted stops no other, and no folder of
    /// the adoptions is left.
    #[test]
    fn a_batch_of_many_lists_them_in_order_and_leaves_no_folder() {
        let project = Project::empty();
        let ids: Vec<String> = (0..12).map(|n| format!("f{}/{n:02}.html", n % 3)).collect();
        for id in &ids {
            project.import(id, &page(id));
        }
        fs::write(project.original(&ids[4]), page("changed")).unwrap();
        let mut expected = ids.clone();
        expected.remove(4);
        expected.sort();
        let store = &project.store;
        let planned = store.batch(&Batch::Adopt, None, None, true).unwrap();
        assert!(!store.arp.join("work").exists());
        let listed: Vec<&str> = array(&planned["planned"])
            .unwrap()
            .iter()
            .map(|plan| plan["document_id"].as_str().unwrap())
            .collect();
        assert_eq!(listed, expected);
        let done = store.batch(&Batch::Adopt, None, None, false).unwrap();
        assert_eq!(done["adopted"], json!(expected));
        assert_eq!(done["failed"], json!([]));
        assert_eq!(done["skipped"][0]["document_id"], ids[4].as_str());
        assert_eq!(done["skipped"][0]["blockers"], json!(["source_changed"]));
        assert_eq!(store.ids("documents", None).unwrap(), expected);
        assert_eq!(store.ids("changes", None).unwrap(), [ids[4].as_str()]);
        assert!(!store.arp.join("work").exists());
    }

    /// Adoption on what an inspection found hashes the files again: neither a
    /// proposal nor an adopted document changed since is lost.
    #[test]
    fn a_batch_adopts_nothing_changed_after_it_was_inspected() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        project.import(BOOK, &one_cell("二"));
        let store = &project.store;
        let dir = store.proposal(BOOK).unwrap();
        let row = store.awaiting(&Batch::Adopt, BOOK, &dir, None).unwrap();
        for folder in [dir.clone(), store.document(BOOK).unwrap()] {
            let path = folder.join("layout.yml");
            let kept = fs::read(&path).unwrap();
            fs::write(&path, [&kept[..], b"# changed\n"].concat()).unwrap();
            let refused = error(store.adopt_awaiting(&dir, &row).map(Value::from));
            assert!(refused.contains("changed"), "{refused}");
            assert!(dir.join("proposal.json").is_file());
            fs::write(&path, kept).unwrap();
        }
        store.adopt_awaiting(&dir, &row).unwrap();
        assert_eq!(project.shown("S"), ["A1=二"]);
    }

    /// A plan saved by a dry run takes only what it lists, as it was.
    #[test]
    fn a_batch_by_plan_leaves_what_the_plan_did_not_see() {
        let project = Project::empty();
        project.import("one.html", &page("一"));
        project.import("two.html", &page("二"));
        let store = &project.store;
        let planned = store.batch(&Batch::Adopt, None, None, true).unwrap();
        let plan = json!({"action":"adopt","documents":planned["planned"]});
        project.import("two.html", &page("二改"));
        project.import("three.html", &page("三"));
        let other = Batch::Review { reviewer: "者" };
        assert!(error(store.batch(&other, None, Some(&plan), false)).contains("the plan is for"));
        let done = store
            .batch(&Batch::Adopt, None, Some(&plan), false)
            .unwrap();
        assert_eq!(done["adopted"], json!(["one.html"]));
        let reasons: BTreeMap<&str, &str> = array(&done["skipped"])
            .unwrap()
            .iter()
            .map(|skip| {
                (
                    skip["document_id"].as_str().unwrap(),
                    skip["reason"].as_str().unwrap_or("none"),
                )
            })
            .collect();
        assert_eq!(
            reasons,
            BTreeMap::from([
                ("three.html", "not_planned"),
                ("two.html", "changed_since_plan")
            ])
        );
    }

    #[test]
    fn an_id_is_a_folder_when_documents_are_below_it() {
        let project = Project::empty();
        project.import("a/one.html", &page("一"));
        fs::create_dir(project.original("空")).unwrap();
        for (id, folder) in [
            ("a", true),
            ("a/one.html", false),
            ("空", true),
            ("無", false),
        ] {
            assert_eq!(project.store.is_folder(id).unwrap(), folder, "{id}");
        }
    }
}
