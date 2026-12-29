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

/// What the adoptions of several documents tell together, in the reply of a
/// folder's adopt and of import --adopt.
#[derive(Default)]
pub struct Adoptions {
    adopted: Vec<Value>,
    needs_review: Vec<Value>,
    reviews_kept: Vec<Value>,
    /// The documents each registry record quotes a changed passage of.
    registry_entries: BTreeMap<String, Vec<Value>>,
}
impl Adoptions {
    /// Takes what [`Store::adopt`] and its like replied of the document `id`.
    pub fn add(&mut self, id: &str, reply: &Value) {
        self.adopted.push(json!(id));
        match reply["state"].as_str() {
            Some("adopted_as_extracted") => {}
            // Read as the content its review confirmed, which it keeps.
            Some("reviewed") => self.reviews_kept.push(json!(id)),
            _ => self.needs_review.push(json!(id)),
        }
        for entry in reply["registry_entries"].as_array().into_iter().flatten() {
            if let Some(entry) = entry.as_str() {
                self.registry_entries
                    .entry(entry.to_owned())
                    .or_default()
                    .push(json!(id));
            }
        }
    }
    /// The state the documents are left in, each as the command on it alone
    /// reports it: one to review makes it `needs_review`.
    pub fn state(&self) -> &'static str {
        if self.adopted.is_empty() {
            "unchanged"
        } else if !self.needs_review.is_empty() {
            "needs_review"
        } else if self.reviews_kept.len() == self.adopted.len() {
            "reviewed"
        } else {
            "adopted_as_extracted"
        }
    }
    /// The lists of the reply, and what to tell of the registry records. Of
    /// documents to review among others that need none, which they are.
    pub fn tell(self) -> (Value, Option<String>) {
        let mut told = json!({"adopted":self.adopted});
        let some = self.needs_review.len() < self.adopted.len();
        if some && !self.needs_review.is_empty() {
            told["needs_review"] = json!(self.needs_review);
        }
        if !self.reviews_kept.is_empty() {
            told["reviews_kept"] = json!(self.reviews_kept);
        }
        let detail = (!self.registry_entries.is_empty()).then(|| {
            told["registry_entries"] = json!(self.registry_entries);
            registry_detail("the documents listed with each")
        });
        (told, detail)
    }
}

/// What to do about the registry records an adoption tells of, which quote
/// `documents`.
fn registry_detail(documents: &str) -> String {
    format!(
        "The registry records in registry_entries quote passages this adoption changed or removed, or passages beside them, or depend on records that do; their evidence and approvals stay as they were: tell the user, then capture {documents} again and check them with spec registry apply"
    )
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
                nonempty("--model", model, "the model that formed the proposal")?;
                nonempty("--actor", actor, "who formed the proposal")?;
                fs::read(prompt).with_context(|| format!("read {}", prompt.display()))?;
            }
            Batch::Adopt => {}
            Batch::Review { reviewer } => nonempty(
                "--reviewer",
                reviewer,
                "who compared the documents with their originals",
            )?,
        }
        if let Some(scope) = scope {
            document_id(scope)?;
            let mut ids = self.ids("documents", Some(scope))?;
            ids.extend(self.ids("changes", Some(scope))?);
            ensure!(!ids.is_empty(), "{}", self.none_below(scope));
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
                // What the adoption would refuse is no part of the plan.
                if matches!(batch, Batch::Adopt)
                    && let Err(error) = self.ensure_no_strays(id)
                {
                    return Err(json!({"document_id":id,"state":row["state"],
                        "error":crate::data::reason(&error)}));
                }
                return Ok(Ok(json!({"document_id":id,"content":row["content"]})));
            }
            Ok(match batch {
                Batch::Record {
                    model,
                    actor,
                    prompt,
                } => self.record(id, model, actor, prompt),
                Batch::Adopt => self.adopt_awaiting(dir, &row),
                Batch::Review { reviewer } => self.review(id, reviewer),
            })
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
        let mut adoptions = Adoptions::default();
        let mut failed = vec![];
        for ((id, _), result) in found.iter().zip(results) {
            match result {
                Err(skip) => skipped.push(skip),
                Ok(Ok(plan)) if dry_run => planned.push(plan),
                Ok(Ok(reply)) if matches!(batch, Batch::Adopt) => {
                    if reply["state"] == "skipped" {
                        skipped.push(json!({"document_id":id,"state":"ready_to_adopt","reason":reply["reason"]}));
                    } else {
                        adoptions.add(id, &reply);
                    }
                }
                Ok(Ok(_)) => done.push(json!(id)),
                Ok(Err(error)) => {
                    failed.push(import::failure(id, &error));
                }
            }
        }
        if dry_run {
            return Ok(json!({"planned":planned,"skipped":skipped}));
        }
        let mut result = json!({"skipped":skipped,"failed":failed});
        if matches!(batch, Batch::Adopt) {
            result["state"] = json!(adoptions.state());
            let (told, detail) = adoptions.tell();
            result
                .as_object_mut()
                .unwrap()
                .extend(told.as_object().unwrap().clone());
            if let Some(detail) = detail {
                result["detail"] = json!(detail);
            }
        } else {
            result["state"] = json!(if done.is_empty() {
                "unchanged"
            } else {
                batch.done()
            });
            result[batch.done()] = json!(done);
        }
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
    /// await it with the status `row`, on what that found; replies as
    /// [`Self::adopt`].
    fn adopt_awaiting(&self, dir: &Path, row: &Value) -> Result<Value> {
        let found = Found {
            document_id: row["document_id"].clone(),
            fingerprint: string(&row["content"])?.to_owned(),
            source_current: row["source_current"] == true,
        };
        let plan = read(&dir.join("proposal.json"), Some("proposal"))?;
        // Not recorded, it awaits adoption only as import extracted it.
        if row["state"] == "needs_record" {
            self.adopt_extracted(dir, &plan, &found)
        } else {
            self.adopt_recorded(dir, &plan, &found)
        }
    }
    /// Adopts the recorded proposal in `dir`. What apply or supersede
    /// extracted holds no edits to review: status lists it adopted as
    /// extracted, and so does the reply.
    fn adopt_recorded(&self, dir: &Path, plan: &Value, found: &Found) -> Result<Value> {
        let extracted = self.formation(dir).is_ok_and(|(f, _)| formed_by_arp(&f));
        let mut adopted = self.adopt_inspected(dir, plan, found)?;
        if extracted && adopted.get("state").is_none() {
            adopted["state"] = json!("adopted_as_extracted");
        }
        Ok(adopted)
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
                "the proposal of {id} is not recorded and holds more than import extracted: `{}` records how it was formed, then adopt it (a proposal nobody changed since import is adopted as extracted by `{}` alone)",
                record_proposal(&id),
                suggest("documents adopt", &[&id], "")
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
    /// import: `reviewed` when it has a review of it as it is, or one of
    /// another version of ARP, `edited` when its content is not
    /// what import or apply extracted from its original. None when there is no
    /// adopted document, or it holds what was extracted, so adopting a new
    /// import loses nothing, or the new import reads as the content its review
    /// confirmed, which adopting it keeps.
    pub(super) fn kept_from_import(&self, id: &str) -> Result<Option<&'static str>> {
        let dir = self.document(id)?;
        if !dir.join("document.yml").is_file() {
            return Ok(None);
        }
        if let Some(review) = self.current_review(&dir)? {
            let kept = review["reading"] == self.reading(&self.proposal(id)?)?;
            return Ok((!kept).then_some("reviewed"));
        }
        // What one of another version of ARP is of cannot be told. One of this
        // version that lapsed is of edits since taken back or changed: what
        // the document holds now decides.
        let review = dir.join("review.json");
        if review.is_file() && reading::recorded_review(&review)?.is_none() {
            return Ok(Some("reviewed"));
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
    pub fn adoption_over_work(&self, id: &str, reason: &str) -> Result<(String, Vec<String>)> {
        if let Some(lost) = self.lost_comparison(id)? {
            return Ok(lost);
        }
        let (strays, alone) = self.strays_of_adopted(id)?;
        if let Some(strays) = strays.as_deref().filter(|_| alone && reason != "reviewed") {
            return Ok((
                format!(
                    "The adopted document of {id} holds files put into .arp/documents/{id}/assets that no operation shows ({strays}), which adopting the proposal would delete: move them elsewhere, then adopt the proposal."
                ),
                vec![
                    suggest("documents diff", &[id], "--proposal"),
                    suggest("documents adopt", &[id], ""),
                ],
            ));
        }
        let work = if reason == "reviewed" {
            "has a review, of what it holds with any edits not written to its original"
        } else {
            "holds edits not written to its original, or content someone formed"
        };
        let strays = match strays {
            Some(strays) => format!(
                " Files put into .arp/documents/{id}/assets that no operation shows ({strays}) would go with it, so adopt refuses until they are moved elsewhere."
            ),
            None => self.assets_untold(id)?,
        };
        let keep = match self.of_same_original(id).unwrap_or(false) {
            true => {
                "drop the proposal with documents discard: the original is the one the document was made from"
            }
            false => {
                "drop the proposal with documents discard and put back the original the document was made from, from Git or a copy: discard leaves the original as it is now, and the document stays blocked (source_changed) until then"
            }
        };
        Ok((
            format!(
                "The adopted document of {id} {work}, which adopting the proposal replaces: see what changes with documents diff, ask the user whether the original as it is now takes its place, then record and adopt the proposal and make again the edits still wanted. To keep the document instead, {keep}.{strays}"
            ),
            vec![
                suggest("documents diff", &[id], "--proposal"),
                record_proposal(id),
                suggest("documents adopt", &[id], ""),
            ],
        ))
    }
    /// Why the proposal of `id` cannot be compared with the adopted document,
    /// and the commands that go on without: the stored extraction of the
    /// document is gone, and its original, now another, gives it no more.
    pub(super) fn lost_comparison(&self, id: &str) -> Result<Option<(String, Vec<String>)>> {
        let current = self.document(id)?;
        let record = current.join("document.yml");
        if !record.is_file() || crate::extraction::named_by(&current)?.0.is_file() {
            return Ok(None);
        }
        // Of the same original, import puts the extraction back.
        let source = &read(&record, Some("document"))?["source"];
        if let Some(original) = self.original(string(&source["path"])?)?
            && source["sha256"] == crate::data::hash_file(&original, false)?
        {
            return Ok(None);
        }
        let assets = self.assets_untold(id)?;
        Ok(Some((
            format!(
                "The stored extraction of the adopted document of {id} is gone and its original has changed since, so what the document held cannot be shown or compared with the proposal: put .arp/extractions back from Git or a copy, or, once the user agrees to lose what was edited or reviewed in the document, record and adopt the proposal.{assets}"
            ),
            vec![record_proposal(id), suggest("documents adopt", &[id], "")],
        )))
    }
    /// The commands that show what the proposal of `id` changes before it is
    /// adopted, and where nothing can show it ([`Self::lost_comparison`]),
    /// those that go on without, with why.
    pub fn seen_first(&self, id: &str) -> Result<(Vec<String>, Option<String>)> {
        Ok(match self.lost_comparison(id)? {
            Some((why, commands)) => (commands, Some(why)),
            None => (vec![suggest("documents diff", &[id], "--proposal")], None),
        })
    }
    /// The command showing what the proposal of `id` changes, where it can be
    /// shown, before those of `rest`.
    pub(super) fn shown_before(&self, id: &str, rest: Vec<String>) -> Result<Vec<String>> {
        let mut commands = match self.seen_first(id)? {
            (shown, None) => shown,
            _ => vec![],
        };
        commands.extend(rest);
        Ok(commands)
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
    /// [`Self::adopt_import`] of a proposal an earlier import left of `id`,
    /// also of one whose adoption failed then. None when it is no longer what
    /// import made, or the adopted document keeps its work from it:
    /// [`Self::pending_step`] tells what to do with it.
    pub fn adopt_pending(&self, id: &str) -> Result<Option<Value>> {
        let dir = self.proposal(id)?;
        let formation = dir.join("formation.json");
        let left_by_import =
            !formation.is_file() || read(&formation, Some("formation"))?["by"] == "import";
        if !left_by_import
            || self.work_of_proposal(id)?.is_some()
            || self.kept_from_import(id)?.is_some()
        {
            return Ok(None);
        }
        self.adopt(id).map(Some)
    }
    /// [`Self::adopt_pending`] of each of `ids`, as [`Self::adopt_imports`].
    pub fn adopt_pendings(&self, ids: &[String]) -> Result<Vec<Result<Option<Value>>>> {
        let large = |id: &String| self.large_source(id);
        self.beside_each_other(ids, large, |id| self.adopt_pending(id))
    }
    /// What waits with the proposal of `id`, whose original is the one it was
    /// made from: why import --adopt leaves it (`edited` or `reviewed`, for
    /// what the adopted document keeps, or `proposal_formed`, for what the
    /// proposal holds), what to tell of it and the commands that adopt it.
    pub fn pending_step(&self, id: &str) -> Result<(Option<&'static str>, String, Vec<String>)> {
        let plan = read(&self.proposal(id)?.join("proposal.json"), Some("proposal"))?;
        if let Err(error) = self.ensure_base(id, &plan) {
            let Some(Rejection(refusal)) = error.downcast_ref::<Rejection>() else {
                return Err(error);
            };
            // Import made the proposal of one without work anew.
            return Ok((
                Some("proposal_formed"),
                string(&refusal["message"])?.to_owned(),
                serde_json::from_value(refusal["next_actions"].clone())?,
            ));
        }
        if let Some(reason) = self.kept_from_proposal(id)? {
            let (detail, next) = self.adoption_over_work(id, reason)?;
            return Ok((Some(reason), detail, next));
        }
        let adopt = suggest("documents adopt", &[id], "");
        let dir = self.proposal(id)?;
        let formed = dir.join("formation.json").is_file();
        if !formed && self.work_of_proposal(id)?.is_none() {
            return Ok((
                None,
                format!("The proposal of {id}, made before, is not adopted yet."),
                vec![adopt],
            ));
        }
        let content = self.fingerprint(&dir)?.context("document.yml missing")?;
        let recorded = formed
            && self.names_content(
                &dir,
                &self.formation(&dir)?.0,
                "content",
                &content,
                &Planned::new(),
            )?;
        let (told, next) = match recorded {
            true => ("adopt it", vec![adopt]),
            false => ("record and adopt it", vec![record_proposal(id), adopt]),
        };
        Ok((
            Some("proposal_formed"),
            format!(
                "The proposal of {id} was formed since it was imported and is not adopted yet: see what it changes, then {told}."
            ),
            self.shown_before(id, next)?,
        ))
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
    /// records the extraction it makes. Returns what it inspected of it.
    pub(super) fn record_formed_by_arp(&self, id: &str, by: &str) -> Result<Inspection> {
        let dir = self.proposal(id)?;
        let (formed, _) = self.inspect_records(&dir, false, false)?;
        write(
            &dir.join("formation.json"),
            &json!({"schema_version":"1","content":formed.fingerprint,"by":by}),
        )?;
        Ok(formed)
    }
    pub fn record(&self, id: &str, model: &str, actor: &str, prompt: &Path) -> Result<Value> {
        nonempty("--model", model, "the model that formed the proposal")?;
        nonempty("--actor", actor, "who formed the proposal")?;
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
        nonempty(
            "--reviewer",
            reviewer,
            "who compared the document with its original",
        )?;
        let dir = self.document(id)?;
        let (result, _) = self.inspect_records(&dir, false, false)?;
        // A review records what was compared with the original.
        self.ensure_original(&result)?;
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
        self.ensure_base(id, &plan)?;
        let found = self.found(&proposal)?;
        if self.holds_as_extracted(id, &proposal, &plan, &found.fingerprint)? {
            return self.adopt_extracted(&proposal, &plan, &found);
        }
        if let Some(reason) = self.kept_from_proposal(id)? {
            let (message, next) = self.adoption_over_work(id, reason)?;
            return Err(
                Rejection(json!({"code":"adopted_document_kept","message":message,
                "not_adopted":reason,"next_actions":next}))
                .into(),
            );
        }
        self.adopt_recorded(&proposal, &plan, &found)
    }
    /// Whether the adopted document of `id` is as it was when its proposal,
    /// whose proposal.json is `plan`, was made.
    pub(super) fn is_base(&self, id: &str, plan: &Value) -> Result<bool> {
        let dir = self.document(id)?;
        self.holds_base(&dir, self.fingerprint(&dir)?.as_deref(), plan)
    }
    /// Whether the adopted document and the proposal of `id` are of the same
    /// original, as after an import with --force.
    fn of_same_original(&self, id: &str) -> Result<bool> {
        let adopted = self.document(id)?;
        Ok(adopted.join("document.yml").is_file()
            && source_hash(&adopted)? == source_hash(&self.proposal(id)?)?)
    }
    /// Refuses the proposal of `id`, whose proposal.json is `plan`, when the
    /// adopted document was edited or adopted anew since it was imported: it
    /// is not a change of what the document holds now, and recording it does
    /// not make it one.
    fn ensure_base(&self, id: &str, plan: &Value) -> Result<()> {
        if self.is_base(id, plan)? {
            return Ok(());
        }
        // An original adopted as it is now is imported again with --force
        // alone, as the proposal was.
        let (adopted, proposal) = (self.document(id)?, self.proposal(id)?);
        let forced = self.of_same_original(id)?;
        let import = suggest(
            "documents import",
            &[&self.source_path(id)?],
            if forced { "--force" } else { "" },
        );
        let how = match forced {
            true => " with --force, as it is the one the document was made from",
            false => "",
        };
        let discard = suggest("documents discard", &[id], "");
        let worked = self.work_of_proposal(id)?.is_some();
        let held = match worked {
            true => {
                "; the proposal holds work too, which has to be discarded first: ask the user, and make again what is still wanted of it"
            }
            false => "",
        };
        // Import makes no proposal anew of a workbook over operations not
        // written to the original the document is of, as it matches rows and
        // columns with those of the document.
        let source = self.source_path(id)?;
        let excel = crate::document_source::is_excel(&extension(Path::new(&source)));
        let pending = match excel && adopted.join("document.yml").is_file() {
            true => read_mappings(&adopted.join("mappings.yml"))?["operations"].take(),
            false => Value::Null,
        };
        let pending = pending.as_array().map_or(&[][..], Vec::as_slice);
        let (how, next) = if pending.is_empty() || !(forced || worked) {
            let next = match worked {
                true => vec![discard, import],
                false => vec![import],
            };
            (
                format!(
                    "Import the original again{how}, which makes the proposal anew beside what the document holds now, and go on as its reply says{held}"
                ),
                next,
            )
        } else if forced {
            (
                format!(
                    "The original has not changed since the document was made from it, and import makes no proposal anew of it while operations of the document are not written to it: discard the proposal and go on with the document; to extract the original again all the same, write the operations to it first (documents export, then documents apply) or take them back (documents operations remove), then import it{held}"
                ),
                vec![discard],
            )
        } else {
            let refusal =
                identity::pending_operations(&adopted, pending, &source_hash(&proposal)?)?;
            let refusal = crate::data::rejection(&refusal).context("a refusal")?;
            let mut next = vec![discard];
            next.extend(serde_json::from_value::<Vec<String>>(
                refusal["next_actions"].clone(),
            )?);
            (
                format!(
                    "The proposal cannot be made anew as it is: {}{held}",
                    string(&refusal["message"])?
                ),
                next,
            )
        };
        let (next, strays) = match worked {
            true => (self.shown_before(id, next)?, self.strays_discarded(id)?),
            false => (next, String::new()),
        };
        Err(Rejection(json!({"code":"authority_changed","message":format!(
            "authority changed since import: the adopted document of {id} was changed after its proposal was made, so adopting the proposal would lose that. {how}{strays}"),
            "next_actions":next}))
        .into())
    }
    /// Refuses to put the proposal of `id` in place of the adopted document
    /// while files put beside the pictures of that would go with it
    /// ([`Self::strays_named`]). Records of an earlier version, which
    /// are not read, tell of none.
    fn ensure_no_strays(&self, id: &str) -> Result<()> {
        let dir = self.document(id)?;
        if !dir.join("document.yml").is_file() {
            return Ok(());
        }
        let Ok(Some(strays)) = self.strays_named(&dir) else {
            return Ok(());
        };
        Err(Rejection(json!({"code":"adopted_document_kept","message":format!(
            "The adopted document of {id} holds files put into .arp/documents/{id}/assets that no operation shows ({strays}), which adopting the proposal would delete, so it is not adopted: move them elsewhere (delete one only when the user agrees), then adopt the proposal with documents adopt"),
            "not_adopted":"edited",
            "next_actions":[suggest("documents adopt", &[id], "")]}))
        .into())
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
        self.ensure_base(doc_id, plan)?;
        let base = plan["base"].as_str();
        if !source_current {
            let meta = read(&proposal.join("document.yml"), Some("document"))?;
            self.ensure_original_of(&meta, false)?;
        }
        if base == Some(fingerprint) {
            self.discard_folder(
                proposal,
                "remove the proposal holding what the document holds",
            )?;
            remove_empty_directories(proposal.parent().unwrap(), &self.arp);
            self.remove_views(doc_id, false)?;
            return Ok(
                json!({"state":"skipped","reason":"no_changes","document_id":doc_id,"document":current}),
            );
        }
        self.ensure_no_strays(doc_id)?;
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
            adopted["detail"] = json!(registry_detail(doc_id));
            adopted["registry_entries"] = json!(registry_entries);
        }
        Ok(adopted)
    }
    /// Moves the folder `proposal` to `dest`, in place of the adopted document
    /// there, with `review` as its review and without its proposal.json. Its
    /// files are those import and record flushed to the disk: copied, each
    /// would be flushed again, which took most of the time of an adoption.
    /// Unless every step is made, the proposal and the adopted document are as
    /// they were.
    fn put_in_place(&self, proposal: &Path, dest: &Path, review: Option<&Value>) -> Result<()> {
        Transaction::run(&self.arp, |changes| {
            let ready = changes.place();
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
                        changes.place(),
                        "set a record of the proposal aside",
                    ));
                }
            }
            if let Some(review) = review {
                // Written before anything moves: the steps only rename.
                let kept = changes.folder()?.join("review.json");
                write(&kept, review)?;
                steps.push((kept, ready.join("review.json"), "keep the review"));
            }
            if dest.exists() {
                steps.push((
                    dest.to_owned(),
                    changes.place(),
                    "set the adopted document aside",
                ));
            }
            steps.push((
                ready,
                dest.to_owned(),
                "put the proposal in place of the document",
            ));
            // Only the adopted current document survives. Git owns its prior versions.
            changes.last_moves(&steps)
        })
    }
    /// Removes the folder of records `dir` whole, as `what`: never a part of
    /// its files.
    pub(super) fn discard_folder(&self, dir: &Path, what: &str) -> Result<()> {
        Transaction::run(&self.arp, |changes| {
            let gone = changes.place();
            changes.last_moves(&[(dir.to_owned(), gone, what)])
        })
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
/// The hash of the original the document or proposal in `dir` was made from.
fn source_hash(dir: &Path) -> Result<Value> {
    Ok(read(&dir.join("document.yml"), Some("document"))?["source"]["sha256"].take())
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
        self.ensure_exportable(id)?;
        nonempty_reason(
            reason,
            "what was looked at in the images, and what they show",
        )?;
        let inspected = self.inspect(&self.document(id)?, true)?;
        self.ensure_original(&inspected)?;
        self.ensure_approved(id, &inspected.fingerprint)?;
        // The original written is extracted as the proposal.
        self.ensure_replaceable(id, None)?;
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        // The interpretation of the original as it is now, carried onto the one
        // written below. Its replay checks the original, so it is taken first.
        let excel = inspected.extraction["parser"]
            .as_str()
            .is_some_and(|parser| parser.contains(";cells/"));
        let carry = match self.interpretation(&inspected)? {
            Some((structure, _)) if excel => {
                let recorded = array(&inspected.mappings["operations"])?;
                let mut operations =
                    excel::parse_operations(recorded, &inspected.extraction.sheets)?;
                let mut extraction = inspected.original_extraction().clone();
                let mut structure = structure;
                // The sheets are carried where they are written, by the names
                // they are given there.
                if recorded.iter().any(excel::is_sheet_operation) {
                    let added = excel::parse_sheet_operations(recorded, &extraction.sheets)?;
                    let changes = excel::parse_sheet_changes(recorded, &extraction.sheets)?;
                    let written = excel::written_sheets(&extraction.sheets, &added, &changes)?;
                    let names: HashMap<&str, &String> = written
                        .iter()
                        .map(|sheet| (sheet.called.as_str(), &sheet.name))
                        .collect();
                    for operation in &mut operations {
                        let name = *names
                            .get(operation.sheet.as_str())
                            .context("operation sheet missing")?;
                        operation.sheet.clone_from(name);
                    }
                    extraction.sheets =
                        excel::sheets_as_written(&extraction.sheets, &added, &changes)?;
                    structure = crate::document_structure::place_sheets(&structure, &written)?;
                }
                Some(Carry {
                    structure,
                    operations,
                    extraction,
                    carrier: crate::document_structure::Carrier::Apply,
                })
            }
            _ => None,
        };
        let before = crate::data::read_original(&source)?;
        let (updated, report) = self.confirm_export(
            id,
            &inspected,
            reviewer,
            reason,
            layout_reviewed,
            form_differences_accepted,
        )?;
        ensure!(
            crate::data::read_original(&source)? == before,
            "source changed during apply"
        );
        // An original written back as it was is the version adopted, so
        // nothing is written or extracted again, as an import of it would not.
        if updated == before {
            return Ok(
                json!({"state":"unchanged", "document_id":id, "source":inspected.meta["source"]["path"], "report":report}),
            );
        }
        let shown = if excel {
            vec![]
        } else {
            rows_shown(&inspected)?
        };
        // The original, its proposal and the approval change together: an
        // apply that fails or is ended leaves the original as it was, to be
        // applied again.
        let (proposal, written, renumbered) = Transaction::run(&self.arp, |changes| {
            changes.write(&source, &updated)?;
            let proposal = self.import_applied(changes, &source, id, carry.as_ref())?;
            // Nobody formed the new extraction: it is recorded as formed by
            // apply, ready to adopt, unless its content is changed before.
            let formed = self.record_formed_by_arp(id, "apply")?;
            self.spend_approval(changes, id)?;
            let written = super::export::written_changes(&report, formed.original_extraction());
            let renumbered = rows_renumbered(&shown, &formed.extraction)?;
            Ok((proposal, written, renumbered))
        })?;
        self.forget_spent_approvals()?;
        let mut result = json!({"state":"ready_to_adopt", "document_id":id, "source":inspected.meta["source"]["path"], "proposal":proposal["proposal"], "report":report});
        if let Some(written) = written {
            result["written"] = written;
        }
        if let Some(structure) = proposal.get("structure") {
            result["structure"] = structure.clone();
        }
        if !renumbered.is_empty() {
            result["warnings"] = json!(renumbered);
        }
        Ok(result)
    }
}

/// The rows of each page of the document `inspected`, whose text is laid out
/// as rows, that its pending edits leave text in.
fn rows_shown(inspected: &Inspection) -> Result<Vec<BTreeSet<u32>>> {
    let recorded = &inspected.mappings["operations"];
    let operated = operated_extraction(&inspected.extraction, recorded)?;
    let structural = excel::parse_operations(array(recorded)?, &operated.sheets)?;
    let map = excel::CoordinateMap::new(&structural);
    let mut rows: HashMap<&str, BTreeSet<u32>> = HashMap::default();
    for (index, entry) in inspected.entries().enumerate() {
        let Some(field) = inspected.content.get(index) else {
            continue;
        };
        let Some(target) = entry.target()? else {
            continue;
        };
        if field.value.as_str().is_none_or(str::is_empty) {
            continue;
        }
        let (sheet, at) = match &target {
            MappingTarget::Cell { sheet, cell } => (*sheet, map.map_point(sheet, cell)?),
            MappingTarget::InsertionRow { sheet, .. } => {
                let address = target.shown_at(&structural)?;
                let at = address.map(|a| excel::cell_coordinate(&a)).transpose()?;
                (*sheet, at)
            }
            _ => continue,
        };
        if let Some((_, row)) = at {
            rows.entry(sheet).or_default().insert(row);
        }
    }
    Ok(operated
        .sheets
        .iter()
        .map(|sheet| {
            let name = sheet["name"].as_str().unwrap_or_default();
            rows.remove(name).unwrap_or_default()
        })
        .collect())
}

/// What to tell of the pages of `extraction` whose rows are numbered
/// otherwise than before the apply, when the edits left text in the rows
/// `shown` of each: a paragraph cleared has no row in the document written,
/// and a placeholder all of whose paragraphs are deleted has an empty one.
fn rows_renumbered(shown: &[BTreeSet<u32>], extraction: &Extraction) -> Result<Vec<String>> {
    let mut told = vec![];
    if shown.len() != extraction.sheets.len() {
        return Ok(told);
    }
    for (shown, sheet) in shown.iter().zip(&extraction.sheets) {
        let mut rows = BTreeSet::new();
        for cell in &sheet.cells {
            if !matches!(cell.value(), CellValue::Null)
                && !matches!(cell.value(), CellValue::String(text) if text.is_empty())
            {
                rows.insert(excel::coordinate(cell.address())?.1);
            }
        }
        if let Some((before, now)) = shown.iter().zip(&rows).find(|(before, now)| before != now) {
            told.push(format!(
                "{}: the row numbered {before} before this apply is row {now} now, and those below it have other numbers too; read the page again (documents extraction-read) before naming its rows",
                sheet["name"].as_str().unwrap_or_default()
            ));
        }
    }
    Ok(told)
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
        assert!(
            error(store.record(BOOK, " ", "actor", &prompt)).contains("--model must not be empty")
        );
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

    /// The review of an edit that is taken back is of nothing the document
    /// holds, which is what import extracted again.
    #[test]
    fn a_review_of_an_edit_taken_back_keeps_no_import_out() {
        let project = Project::workbook(&book(&cells(&[("A1", "一"), ("A2", "二")])));
        let store = &project.store;
        project
            .insert_rows("new", Position::After("1".into()), 1)
            .unwrap();
        store.review(BOOK, "確認者").unwrap();
        store
            .remove_operation(BOOK, false, "new", None, false)
            .unwrap();
        assert_eq!(store.kept_from_import(BOOK).unwrap(), None);
        // What a review of another version of ARP confirmed is not known.
        let path = store.document(BOOK).unwrap().join("review.json");
        let kept = fs::read(&path).unwrap();
        let mut earlier = read(&path, None).unwrap();
        earlier["schema_version"] = json!("1");
        write(&path, &earlier).unwrap();
        assert_eq!(store.kept_from_import(BOOK).unwrap(), Some("reviewed"));
        fs::write(&path, kept).unwrap();
        project.import(BOOK, &one_cell("三"));
        let adopted = store.adopt_import(BOOK).unwrap();
        assert_eq!(adopted["state"], "adopted_as_extracted");
    }

    #[test]
    fn a_proposal_is_adopted_only_on_the_original_it_was_made_from() {
        let project = Project::empty();
        project.import("one.html", &page("一"));
        fs::write(project.original("one.html"), page("二")).unwrap();
        let refused = error(project.store.adopt("one.html"));
        assert!(refused.contains("source_changed"), "{refused}");
        assert!(
            refused.contains("import docs/one.html --adopt"),
            "{refused}"
        );
    }

    #[test]
    fn a_proposal_is_adopted_only_on_the_document_it_was_made_for() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        let store = &project.store;
        // Edits the adopted document of the original `text` once the original
        // `next` has a proposal, which adopt refuses then.
        let stale = |text: &str, next: &str, record: bool| {
            project.import(BOOK, &one_cell(next));
            if record {
                store
                    .record(BOOK, "model", "actor", &prompt(&project))
                    .unwrap();
            }
            fs::write(project.original(BOOK), one_cell(text)).unwrap();
            project
                .values(json!([{"sheet":"S","cell":"A1","before":text,"after":"別"}]))
                .unwrap();
            fs::write(project.original(BOOK), one_cell(next)).unwrap();
            let stale = refused(store.adopt(BOOK));
            assert_eq!(stale["code"], "authority_changed", "{stale}");
            assert_eq!(project.shown("S"), ["A1=別"]);
            stale["next_actions"].as_array().unwrap().len()
        };
        // The import it names makes the proposal anew, to be adopted.
        assert_eq!(stale("一", "二", false), 1);
        project.import(BOOK, &one_cell("二"));
        assert_eq!(code(store.adopt(BOOK)), "adopted_document_kept");
        store
            .record(BOOK, "model", "actor", &prompt(&project))
            .unwrap();
        store.adopt(BOOK).unwrap();
        assert_eq!(project.shown("S"), ["A1=二"]);
        // One that holds work is looked at and discarded first.
        assert_eq!(stale("二", "三", true), 3);

        // One made with --force of the original the document is of is made
        // anew with --force alone.
        store.discard(BOOK).unwrap();
        fs::write(project.original(BOOK), one_cell("二")).unwrap();
        let import = || {
            let path = project.original(BOOK);
            store.import_with_force(&path, true).unwrap()
        };
        assert!(import().get("proposal").is_some());
        store
            .record(BOOK, "model", "actor", &prompt(&project))
            .unwrap();
        project
            .values(json!([{"sheet":"S","cell":"A1","before":"別","after":"外"}]))
            .unwrap();
        let next = refused(store.adopt(BOOK))["next_actions"].clone();
        assert!(next[2].as_str().unwrap().ends_with(" --force"), "{next}");
        store.discard(BOOK).unwrap();
        assert!(import().get("proposal").is_some());
    }

    /// The adopted document takes the files of the proposal, and nothing of
    /// the adoption is left beside it.
    #[test]
    fn an_adopted_proposal_leaves_only_the_document() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        project.import(BOOK, &one_cell("二"));
        let store = &project.store;
        let mut proposed = store.document_files(BOOK, true).unwrap();
        assert!(proposed.remove("proposal.json").is_some());
        store.adopt(BOOK).unwrap();
        let mut adopted = project.files();
        assert!(adopted.remove("formation.json").is_some());
        assert_eq!(adopted, proposed);
        assert!(!store.arp.join("changes").exists());
        assert!(!store.arp.join("work").exists());
    }

    /// What apply extracts again is its proposal once it is formed: when that
    /// fails there is the proposal there was before, or none and no folder.
    #[test]
    fn an_applied_original_that_cannot_be_formed_leaves_the_records_as_they_were() {
        let project = Project::workbook(&book(&cells(&[("A1", "一")])));
        let store = &project.store;
        let original = project.original(BOOK);
        let apply = || {
            error(Transaction::run(&store.arp, |changes| {
                store.import_applied(changes, &original, BOOK, None)?;
                assert!(store.proposal(BOOK).is_ok());
                bail!("not formed")
            }))
        };
        assert_eq!(apply(), "not formed");
        assert!(!store.arp.join("changes").exists());
        project.import(BOOK, &one_cell("二"));
        let proposed = store.document_files(BOOK, true).unwrap();
        fs::write(&original, one_cell("三")).unwrap();
        assert_eq!(apply(), "not formed");
        assert!(store.document_files(BOOK, true).unwrap() == proposed);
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
        let proposed = store.document_files(BOOK, true).unwrap();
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
            assert_eq!(store.document_files(BOOK, true).unwrap(), proposed);
            assert_eq!(project.files(), adopted);
            assert!(!store.arp.join("work").exists());
        }
        store.adopt(BOOK).unwrap();
        assert_eq!(project.shown("S"), ["A1=二"]);
    }

    /// Every file of the project but the caches, the views and the locks.
    fn kept(project: &Project) -> BTreeMap<String, Vec<u8>> {
        crate::data::files(&project.store.root)
            .unwrap()
            .into_iter()
            .filter(|(name, _)| {
                !name.starts_with(".arp/cache/")
                    && !name.starts_with(".arp/view/")
                    && !name.starts_with(".arp/extractions/")
            })
            .map(|(name, path)| (name, fs::read(path).unwrap()))
            .collect()
    }

    /// Ends `change` at each of its steps as a killed process does: the next
    /// command finds the documents and the originals as they were before.
    fn whole_or_not_at_all(project: &Project, what: &str, change: &dyn Fn(&Store) -> Result<()>) {
        let store = &project.store;
        let before = kept(project);
        let left = || {
            let made = fs::read_dir(store.arp.join("work")).into_iter().flatten();
            made.flatten()
                .any(|entry| entry.file_name().to_string_lossy().starts_with(".tmp"))
        };
        let ended = crate::data::transaction::stop::at_each_step(
            || change(store),
            |step| {
                Store::open(&store.root).unwrap();
                assert!(kept(project) == before, "{what} ended at step {step}");
                assert!(!left(), "{what} at {step}");
            },
        );
        assert!(ended > 0, "{what} is made in steps");
        assert!(kept(project) != before, "{what} is made");
        assert!(!left(), "{what} leaves nothing");
    }

    #[test]
    fn commands_ended_at_any_step_leave_the_documents_as_they_were() {
        let project = Project::orders();
        let store = &project.store;
        store.review(BOOK, "確認者").unwrap();
        whole_or_not_at_all(&project, "an edit", &|_| {
            project.values(json!([{"sheet":"S","cell":"B2","before":2,"after":4}]))?;
            Ok(())
        });
        project
            .insert_rows("add", Position::After("2".into()), 1)
            .unwrap();

        // The approval is used up with the apply alone.
        let config = store.arp.join("config.yml");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(
            &config,
            text.replace("apply_approval: reviewer", "apply_approval: person"),
        )
        .unwrap();
        store.review(BOOK, "確認者").unwrap();
        store.approve(BOOK, "利用者").unwrap();
        let out = store.export_output(BOOK, Path::new("o.xlsx")).unwrap();
        store.export(BOOK, Some(&out), false).unwrap();
        whole_or_not_at_all(&project, "an apply", &|store| {
            store.apply(BOOK, "確認者", "見た", true, true)?;
            Ok(())
        });
        assert!(!store.arp.join("approvals").exists());
        whole_or_not_at_all(&project, "an adoption", &|store| {
            store.adopt(BOOK)?;
            Ok(())
        });

        // An import over the proposal of an earlier one.
        project.adopt("page.html", &page("一"));
        project.import("page.html", &page("二"));
        fs::write(project.original("page.html"), page("三")).unwrap();
        whole_or_not_at_all(&project, "an import", &|store| {
            store.import(&project.original("page.html"))?;
            Ok(())
        });
        store.adopt("page.html").unwrap();

        whole_or_not_at_all(&project, "a move", &|store| {
            store.relocate(BOOK, "new/deep/moved.xlsx", "担当", "整理")?;
            Ok(())
        });
        whole_or_not_at_all(&project, "a removal", &|store| {
            store.remove("new", true)?;
            Ok(())
        });
        assert_eq!(store.ids("documents", None).unwrap(), ["page.html"]);
    }

    /// A command ended between the apply and the adoption of what it wrote
    /// leaves the proposal, which adopting takes; the other commands say so.
    #[test]
    fn an_apply_ended_before_the_adoption_is_finished_by_adopt() {
        let project = Project::orders();
        let store = &project.store;
        project
            .values(json!([{"sheet":"S","cell":"B2","before":2,"after":4}]))
            .unwrap();
        store.review(BOOK, "確認者").unwrap();
        let out = store.export_output(BOOK, Path::new("o.xlsx")).unwrap();
        store.export(BOOK, Some(&out), false).unwrap();
        store.apply(BOOK, "確認者", "見た", true, true).unwrap();
        let again = error(store.apply(BOOK, "確認者", "見た", true, true));
        assert!(again.contains("adopt it"), "{again}");
        store.adopt(BOOK).unwrap();
        assert_eq!(project.shown("S")[4], "B2=4");
    }

    /// An edit made of several others is ended between two of them too, where
    /// the document holds the first alone.
    #[test]
    fn edits_made_of_several_ended_at_any_step_leave_the_document_as_it_was() {
        let project = Project::orders();
        whole_or_not_at_all(&project, "a move of rows", &|store| {
            let edit = MoveRequest {
                sheet: "S".into(),
                from: 2,
                count: 1,
                position: Position::After("3".into()),
                id: Some("m".into()),
                reason: "test".into(),
                base: None,
                dry_run: false,
                vba_unchanged: false,
            };
            store.move_rows(BOOK, false, &edit)?;
            Ok(())
        });
        let run = |to: u32| {
            let store = &project.store;
            let (files, content) = (project.files(), project.content());
            store.edits_as_one(BOOK, false, false, |changes| {
                for after in [to, to + 1] {
                    let before = project.shown("S")[4][3..].parse::<u32>()?;
                    project
                        .values(json!([{"sheet":"S","cell":"B2","before":before,"after":after}]))?;
                }
                let run = ScriptRun {
                    source: "pass",
                    name: "n.py",
                    reason: "test",
                    changes: 2,
                };
                store.keep_script_run(changes, BOOK, false, &files, &content, &run)?;
                Ok(())
            })
        };
        whole_or_not_at_all(&project, "a run of a script", &|_| run(20));
        whole_or_not_at_all(&project, "a run taken back", &|store| {
            store.step_script(BOOK, false, false)?;
            Ok(())
        });
        // It takes the place of the run undone.
        whole_or_not_at_all(&project, "another run", &|_| run(30));
        let history = project.store.script_history(BOOK, false).unwrap();
        assert_eq!(array(&history["runs"]).unwrap().len(), 1);
    }

    /// The export copied over the original by hand is the state an apply cut
    /// short once left: the refusal of the import tells what it is.
    #[test]
    fn an_export_put_in_the_place_of_the_original_by_hand_is_told_as_such() {
        let project = Project::orders();
        let store = &project.store;
        project
            .insert_rows("add", Position::After("2".into()), 1)
            .unwrap();
        store.review(BOOK, "確認者").unwrap();
        let out = store.export_output(BOOK, Path::new("o.xlsx")).unwrap();
        store.export(BOOK, Some(&out), false).unwrap();
        let mine = fs::read(project.original(BOOK)).unwrap();
        fs::copy(&out, project.original(BOOK)).unwrap();
        let told = error(store.import(&project.original(BOOK)));
        assert!(told.contains("nothing is to be recorded again"), "{told}");
        // Putting back the original is a way out, as told.
        fs::write(project.original(BOOK), mine).unwrap();
        store.apply(BOOK, "確認者", "見た", true, true).unwrap();
        let other = one_cell("他");
        let project = Project::orders();
        project
            .insert_rows("add", Position::After("2".into()), 1)
            .unwrap();
        fs::write(project.original(BOOK), other).unwrap();
        let told = error(project.store.import(&project.original(BOOK)));
        assert!(!told.contains("nothing is to be recorded again"), "{told}");
    }

    #[test]
    fn a_version_taking_over_ended_at_any_step_leaves_both_documents() {
        for (work, by_adopted) in [(true, true), (true, false), (false, true)] {
            let project = Project::empty();
            project.adopt("v1.html", &page("一"));
            fs::write(project.original("v2.html"), page("二")).unwrap();
            if by_adopted {
                project.adopt("v2.html", &page("二"));
            }
            if work {
                project.store.review("v1.html", "確認者").unwrap();
            }
            whole_or_not_at_all(&project, "a version", &|store| {
                let how = Supersession {
                    actor: "担当",
                    reason: "改版",
                    discard: false,
                };
                store.supersede(
                    &project.original("v1.html"),
                    &project.original("v2.html"),
                    &how,
                )?;
                Ok(())
            });
            assert_eq!(project.store.ids("documents", None).unwrap(), ["v2.html"]);
        }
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
        // Neither names anyone.
        for blank in [" ", "\u{200b}", "\u{3164}\u{2060}"] {
            let blank = Batch::Review { reviewer: blank };
            assert!(store.batch(&blank, None, None, false).is_err());
        }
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
            let refused = error(store.adopt_awaiting(&dir, &row));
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
