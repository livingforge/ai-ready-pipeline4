//! Moving, renaming and deleting originals with the records kept of them.
//!
//! A document's ID is its original's path below the sources folder, and the
//! ID is written into more than the folders of its records: `document.yml`
//! and a proposal's `proposal.json` name it, the hashes the reviews of its
//! content and of its structure bind include it, and the registry names the
//! sources its records quote by hashes of it. A move changes all of them in
//! one step, keeping each review and approval of what is still the same, and
//! puts back what it changed when a step fails.
use super::import::extension;
use super::*;
use crate::registry::{self, Moved};

/// Moves the file or folder `from` to `to`, as one of the `changes`. A folder
/// moved where one is already has what it holds moved into that one, and is
/// removed; a path that differs from `to` only in letter case is renamed
/// through another name, as Windows would leave it as it is.
fn move_tree(changes: &mut Transaction, from: &Path, to: &Path) -> Result<()> {
    match fs::symlink_metadata(to) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            changes.make_parents(to)?;
            changes.moves(&[(from.to_owned(), to.to_owned(), "relocate")])
        }
        Err(error) => Err(error.into()),
        Ok(_) if same_path(from, to)? => {
            let through = renamed_through(to);
            // Noted apart: to the disk `from` and `to` are one name.
            changes.moves(&[(from.to_owned(), through.clone(), "relocate")])?;
            changes.moves(&[(through, to.to_owned(), "relocate")])
        }
        Ok(meta) if meta.is_dir() && from.is_dir() => {
            let mut names = vec![];
            for entry in fs::read_dir(from)? {
                names.push(entry?.file_name());
            }
            names.sort();
            for name in names {
                move_tree(changes, &from.join(&name), &to.join(&name))?;
            }
            changes.remove_empty(from)
        }
        Ok(_) => bail!("both {} and {} exist", from.display(), to.display()),
    }
}

/// What a move leaves to be forgotten once it is made.
pub(super) struct Relocated {
    /// Each document and proposal moved, with its new ID.
    ids: Vec<(String, String)>,
    /// Whether what import had made of the moved original made way.
    replaced: bool,
    /// Whether the documents are now those of later versions.
    version: bool,
}

/// Whether `a` and `b` are the same file or folder, as two names differing
/// only in letter case are on Windows.
fn same_path(a: &Path, b: &Path) -> Result<bool> {
    Ok(crate::data::canonicalize(a)? == crate::data::canonicalize(b)?)
}

/// A name beside `path` that nothing has, to rename through.
fn renamed_through(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut n = std::process::id();
    loop {
        let through = path.with_file_name(format!(".{name}.arp-move-{n}"));
        if !through.exists() {
            return through;
        }
        n += 1;
    }
}

/// Fails when moving the file or folder `from` to `to` as
/// [`move_tree`] does would meet a file or link already there.
fn check_tree(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    ensure!(!is_link(&meta), "links are not allowed: {}", from.display());
    match fs::symlink_metadata(to) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) if same_path(from, to)? => Ok(()),
        Ok(target) if target.is_dir() && meta.is_dir() && !is_link(&target) => {
            for entry in fs::read_dir(from)? {
                let name = entry?.file_name();
                check_tree(&from.join(&name), &to.join(&name))?;
            }
            Ok(())
        }
        Ok(_) => bail!(
            "both {} and {} exist; move or delete one of them first",
            from.display(),
            to.display()
        ),
    }
}

/// Fails when the document ID `new` cannot be had beside the existing
/// document `existing`: the same ID, one ID a folder of the other, or a
/// folder or name differing only in letter case, which Windows and macOS
/// take as the same.
fn check_beside(new: &str, existing: &str) -> Result<()> {
    let (mut a, mut b) = (new.split('/'), existing.split('/'));
    loop {
        match (a.next(), b.next()) {
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => {
                ensure!(
                    x.to_lowercase() != y.to_lowercase(),
                    "{new} differs from the existing document {existing} only in letter case"
                );
                return Ok(());
            }
            (None, None) => bail!(
                "a document is already at {new}, and a move joins no two: documents remove drops the one not wanted, once its original is gone"
            ),
            _ => bail!("{new} and the existing document {existing} would be a file and a folder"),
        }
    }
}

/// What a move found of the records of one document or proposal before it
/// moved them: what it carries to the new place.
struct Kept {
    /// `documents` or `changes`.
    area: &'static str,
    from: String,
    to: String,
    /// The hash of the records' files at the earlier place, which they
    /// keep as they move.
    fingerprint: String,
    /// Whether the review of the content was of the content as it was.
    reviewed: bool,
    /// Whether the formation was of the content as it was.
    formed: bool,
    /// The hash the review of the structure interpretation binds.
    structure_review: Option<String>,
    /// For a proposal, whether its base was the adopted document as it was.
    based: bool,
}

/// Whether the HTML page in `dir`, whose extraction names pictures by paths
/// relative to it, reads other pictures from another folder.
fn relative_pictures(dir: &Path) -> Result<bool> {
    let extraction = crate::extraction::read(dir)?;
    Ok(extraction.sheets.iter().any(|sheet| {
        sheet["images"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|image| {
                let src = image["src"].as_str().unwrap_or("").trim();
                let path = src.split(['?', '#']).next().unwrap_or("");
                let scheme = path.split_once(':').is_some_and(|(name, _)| {
                    name.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                });
                !path.is_empty() && !scheme && !path.starts_with('/') && !path.starts_with('\\')
            })
    }))
}

fn parent_of(id: &str) -> &str {
    id.rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl Store {
    /// Moves the document `from`, or the folder of documents, to `to`: the
    /// original (or the folder holding them, with every file in it), the
    /// records and proposals of each document, and the registry's records
    /// citing them, as one revision by `actor` for `reason`. An original
    /// already moved by hand is found at the new place. Reviews, structure
    /// reviews and approvals of what is still the same are kept.
    pub fn relocate(&self, from: &str, to: &str, actor: &str, reason: &str) -> Result<Value> {
        nonempty("--actor", actor, "who moves the documents")?;
        nonempty_reason(reason, "why they move")?;
        let (out, relocated) = Transaction::run(&self.arp, |changes| {
            self.relocate_records(changes, from, to, actor, reason, false)
        })?;
        self.forget_relocated(from, to, &relocated)?;
        Ok(out)
    }

    /// Removes what only the earlier IDs of `relocated`, moved from `from` to
    /// `to`, named: views, confirmations and the folders the records left.
    /// The views of the structures move along.
    pub(super) fn forget_relocated(
        &self,
        from: &str,
        to: &str,
        relocated: &Relocated,
    ) -> Result<()> {
        if relocated.replaced {
            self.forget_derived(to)?;
        }
        for area in ["documents", "changes"] {
            let records = under(&self.arp, &format!("{area}/{from}"))?;
            if let Some(parent) = records.parent() {
                remove_empty_directories(parent, &self.arp);
            }
        }
        for (id, new) in &relocated.ids {
            self.remove_views(id, true)?;
            self.remove_confirmation(id)?;
            // A later version is another original: a view of the earlier
            // one cannot be saved with it.
            if relocated.version {
                self.remove_structure_view(id)?;
            } else {
                self.move_structure_view(id, new, &self.source_path(new)?)?;
            }
        }
        Ok(())
    }

    /// Fails when the one document `from` cannot be at `to` for its format,
    /// which every command takes from the extension: `to` names a file of
    /// another format, or none import reads, as a folder the document was
    /// meant to go into and a name such as `Ver1.0` do.
    fn check_target(&self, from: &str, to: &str) -> Result<()> {
        if !self.recorded(from)? {
            return Ok(());
        }
        let format = |id: &str| match extension(Path::new(id)).as_str() {
            "htm" => "html".to_owned(),
            other => other.to_owned(),
        };
        let folder = to.trim_end_matches(['/', '\\']);
        let named = folder != to || self.sources()?.join(folder).is_dir();
        let known = extension(Path::new(to));
        let known = crate::document_source::input_formats().contains(&known.as_str())
            || crate::document_source::binary_office_replacement(&known).is_some();
        let into_folder = named || !known;
        if !into_folder && format(from) == format(to) {
            return Ok(());
        }
        let file = from.rsplit('/').next().unwrap_or(from);
        let kept = file.rsplit_once('.').map_or("", |(_, extension)| extension);
        let (message, better) = if into_folder {
            let rename = match named {
                true => String::new(),
                false => format!(", or {folder}.{kept} to rename it"),
            };
            (
                format!(
                    "{to} names no file import reads: give the whole new document ID, {folder}/{file} to move {from} into the folder {folder}{rename}"
                ),
                format!("{folder}/{file}"),
            )
        } else {
            let stem = Path::new(to).with_extension("");
            let stem = stem.to_string_lossy().replace('\\', "/");
            (
                format!(
                    "{from} cannot become {to}: a move keeps the file as it is, and its format is read from its extension (.{kept})"
                ),
                format!("{stem}.{kept}"),
            )
        };
        let mut refusal = json!({"code":"format_changed","message":message});
        if better != from {
            refusal["next_actions"] = json!([Self::move_records(from, &better)]);
        }
        Err(Rejection(refusal).into())
    }

    /// Whether the document or proposal at `to` is only what import made of
    /// the original of `from`, moved there by hand, before `from` followed
    /// it: it holds the same original and no work, and makes way for `from`.
    fn made_of_moved(&self, from: &str, to: &str) -> Result<bool> {
        if !self.recorded(from)?
            || !self.recorded(to)?
            || self.original(&self.source_path(from)?)?.is_some()
        {
            return Ok(false);
        }
        let of = |id: &str| -> Result<BTreeSet<String>> {
            let mut hashes = BTreeSet::new();
            for area in ["documents", "changes"] {
                let meta = under(&self.arp, &format!("{area}/{id}/document.yml"))?;
                if meta.is_file() {
                    let meta = read(&meta, Some("document"))?;
                    hashes.insert(string(&meta["source"]["sha256"])?.to_owned());
                }
            }
            Ok(hashes)
        };
        Ok(of(from)? == of(to)?
            && self.work_of_adopted(to)?.is_empty()
            && self.work_of_proposal(to)?.is_none())
    }

    /// [`Self::relocate`] as one of the `changes`, or with `version` the records of the document
    /// `from` made those of `to`, the original of a later version of it:
    /// both originals stay where they are, and the document is one whose
    /// original changed until `to` is imported. `actor` and `reason` may
    /// then be empty where no registry cites the document. What it returns
    /// beside its reply is for [`Self::forget_relocated`], once the changes
    /// are made.
    pub(super) fn relocate_records(
        &self,
        changes: &mut Transaction,
        from: &str,
        to: &str,
        actor: &str,
        reason: &str,
        version: bool,
    ) -> Result<(Value, Relocated)> {
        document_id(from)?;
        ensure!(from != to, "the document is already at {to}");
        ensure!(
            !to.starts_with(&format!("{from}/")) && !from.starts_with(&format!("{to}/")),
            "cannot move {from} to {to}, inside itself or into a folder holding it"
        );
        if !version {
            self.check_target(from, to)?;
        }
        document_id(to)?;
        let target = |id: &str| format!("{to}{}", &id[from.len()..]);
        let documents = self.ids("documents", Some(from))?;
        let proposals = self.ids("changes", Some(from))?;
        let moving: BTreeSet<String> = documents.iter().chain(&proposals).cloned().collect();
        ensure!(!moving.is_empty(), "{}", self.none_below(from));
        let mut existing: BTreeSet<String> = self.ids("documents", None)?.into_iter().collect();
        existing.extend(self.ids("changes", None)?);
        let replaced = !version && self.made_of_moved(from, to)?;
        if replaced {
            existing.remove(to);
        }
        for id in &moving {
            let new = target(id);
            document_id(&new)?;
            self.ensure_included(&new)?;
            for other in existing.iter().filter(|other| !moving.contains(*other)) {
                check_beside(&new, other)?;
            }
        }
        let runs = crate::workflow::ensure_no_open_run(&self.root, &moving, "move")?;

        // The originals: where they are, and that each is at one place.
        let source_from = under(&self.root, &self.source_path(from)?)?;
        let source_to = under(&self.root, &self.source_path(to)?)?;
        let move_source = !version && fs::symlink_metadata(&source_from).is_ok();
        if move_source {
            check_tree(&source_from, &source_to)?;
        }
        // A folder renamed by hand in letter case may hold others renamed so:
        // its documents follow it, and those next, by the commands `apart`
        // holds for them.
        let letter_case = !version && from.to_lowercase() == to.to_lowercase();
        let mut apart = BTreeMap::new();
        let mut limits = crate::path_limits::PathLimits::new(&self.root);
        let mut originals = BTreeMap::new();
        for id in &moving {
            let new = target(id);
            let state = if version {
                ensure!(
                    self.original(&self.source_path(&new)?)?.is_some(),
                    "the original of {new} is not at {}",
                    self.source_path(&new)?
                );
                "kept"
            } else if self.original(&self.source_path(id)?)?.is_some() {
                "moved"
            } else if self.original(&self.source_path(&new)?)?.is_some() {
                "already_moved"
            } else if letter_case
                && let Ok((path, actual)) = self.resolve(Path::new(&self.source_path(&new)?))
                && path.is_file()
                && actual.to_lowercase() == new.to_lowercase()
            {
                apart.insert(new.clone(), Self::move_records(&new, &actual));
                "already_moved"
            } else {
                bail!(
                    "the original of {id} is at neither {} nor {}",
                    self.source_path(id)?,
                    self.source_path(&new)?
                );
            };
            limits.check(&under(&self.root, &self.source_path(&new)?)?)?;
            originals.insert(id.clone(), state);
        }

        // The records: what each keeps of its reviews.
        let mut kept = vec![];
        for (area, ids) in [("documents", &documents), ("changes", &proposals)] {
            for id in ids.iter() {
                let dir = under(&self.arp, &format!("{area}/{id}"))?;
                let new_dir = under(&self.arp, &format!("{area}/{}", target(id)))?;
                for name in files(&dir)?.keys() {
                    limits.check(&new_dir.join(name))?;
                }
                let fingerprint = self
                    .fingerprint(&dir)?
                    .with_context(|| format!("{area}/{id} has no document.yml"))?;
                let formed = dir.join("formation.json").is_file()
                    && self.names_content(
                        &dir,
                        &self.formation(&dir)?.0,
                        "content",
                        &fingerprint,
                        &Planned::new(),
                    )?;
                let mappings = read_mappings(&dir.join("mappings.yml"))?;
                let structure_review = mappings["interpretation"]["review"]["content_hash"]
                    .as_str()
                    .map(str::to_owned);
                let based = area == "changes"
                    && self.is_base(id, &read(&dir.join("proposal.json"), Some("proposal"))?)?;
                kept.push(Kept {
                    area,
                    from: id.clone(),
                    to: target(id),
                    reviewed: self.current_review(&dir)?.is_some(),
                    formed,
                    structure_review,
                    based,
                    fingerprint,
                });
            }
        }

        // The registry as the move leaves it, made before anything moves.
        let registry_path = under(&self.arp, "registry")?;
        let registry = if registry_path.join("registry.json").is_file() {
            let moved = moving
                .iter()
                .map(|id| {
                    Ok((
                        id.clone(),
                        Moved {
                            to: target(id),
                            path: self.source_path(&target(id))?,
                        },
                    ))
                })
                .collect::<Result<BTreeMap<_, _>>>()?;
            let registry = registry::load(&registry_path)?;
            // A later version names who carries the citations only where
            // there are citations to carry.
            if version && registry::citing(&registry, &moving)?.is_empty() {
                None
            } else {
                ensure!(
                    !crate::data::blank(actor) && !crate::data::blank(reason),
                    "the registry cites {from}: give --actor (the name of who runs this command, an agent its own) and --reason, which its revision records"
                );
                registry::relocate(registry, &moved, actor, reason)?
            }
        } else {
            None
        };

        // The record of the versions names the originals by their IDs too.
        let versions = if version {
            None
        } else {
            self.versions_moved(from, to)?
        };

        for area in ["documents", "changes"] {
            let held = under(&self.arp, &format!("{area}/{to}"))?;
            if replaced && held.exists() {
                changes.remove(&held, "make way for the document moved")?;
            }
        }
        if move_source {
            move_tree(changes, &source_from, &source_to)?;
        }
        for area in ["documents", "changes"] {
            let records = under(&self.arp, &format!("{area}/{from}"))?;
            if records.exists() {
                move_tree(
                    changes,
                    &records,
                    &under(&self.arp, &format!("{area}/{to}"))?,
                )?;
            }
        }
        let mut results = vec![];
        for kept in &kept {
            ensure!(
                apart.contains_key(&kept.to)
                    || self.original(&self.source_path(&kept.to)?)?.is_some(),
                "the original of {} is not at {} after the move; a folder there may differ only in letter case",
                kept.from,
                self.source_path(&kept.to)?
            );
            results.push(self.rebind(changes, kept)?);
        }
        if let Some(registry) = &registry {
            registry::save_with(changes, registry, &registry_path)?;
        }
        if let Some((path, bytes)) = &versions {
            changes.write(path, bytes)?;
        }
        let relocated = Relocated {
            ids: moving.iter().map(|id| (id.clone(), target(id))).collect(),
            replaced,
            version,
        };
        let mut reimport = vec![];
        let mut items = vec![];
        for (kept, mut result) in kept.iter().zip(results) {
            if kept.area == "documents" {
                result["original"] = json!(originals[&kept.from]);
                let dir = under(&self.arp, &format!("documents/{}", kept.to))?;
                if ["html", "htm"].contains(&extension(Path::new(&kept.to)).as_str())
                    && parent_of(&kept.from) != parent_of(&kept.to)
                    && relative_pictures(&dir)?
                {
                    reimport.push(json!(kept.to));
                }
            } else if !documents.contains(&kept.from) {
                result["original"] = json!(originals[&kept.from]);
            }
            items.push(result);
        }
        let mut out = json!({"state":"moved","from":from,"to":to,"moved":items});
        let mut details = vec![];
        if replaced {
            details.push(format!(
                "The document import had made of the moved original at {to} held no work and made way for that of {from}."
            ));
        }
        let next: BTreeSet<String> = apart.into_values().collect();
        if !next.is_empty() {
            details.push(
                "Below it more was renamed by hand in letter case only: next_actions take the documents there too."
                    .into(),
            );
            out["next_actions"] = json!(next);
        }
        if !reimport.is_empty() {
            out["reimport"] = json!(reimport);
            details.push(
                "These HTML pages read pictures by paths relative to their folder, which changed: import each again with documents import <path> --force."
                    .into(),
            );
        }
        if !details.is_empty() {
            out["detail"] = json!(details.join(" "));
        }
        if let Some(registry) = &registry {
            let change = &registry.manifest.last_change;
            out["registry"] = json!({"revision":change.revision,
                "moved_documents":change.moved_documents,"repointed":change.repointed});
        }
        if !runs.is_empty() {
            out["workflows"] = json!(runs);
        }
        Ok((out, relocated))
    }

    /// Makes the records of `kept`, moved to their new place, those of the
    /// document at its new ID, and carries each review of what is the same
    /// as before. A proposal made on its adopted document, which is rebound
    /// before it, is now on that as it is rebound.
    fn rebind(&self, changes: &mut Transaction, kept: &Kept) -> Result<Value> {
        let dir = under(&self.arp, &format!("{}/{}", kept.area, kept.to))?;
        ensure!(
            self.fingerprint(&dir)?.as_deref() == Some(kept.fingerprint.as_str()),
            "the records of {} changed while they moved",
            kept.from
        );
        // What the records say of the content as it was, read before it is
        // renamed.
        let formation = dir
            .join("formation.json")
            .is_file()
            .then(|| self.formation(&dir))
            .transpose()?;
        let review = super::reading::recorded_review(&dir.join("review.json"))?.filter(|review| {
            formation
                .as_ref()
                .is_some_and(|(_, key)| review["formation"] == key.as_str())
        });
        let extracted = kept.area == "changes"
            && self.names_content(
                &dir,
                &read(&dir.join("proposal.json"), Some("proposal"))?,
                "extracted",
                &kept.fingerprint,
                &Planned::new(),
            )?;
        let path = dir.join("document.yml");
        let mut meta = read(&path, Some("document"))?;
        meta["document_id"] = json!(kept.to);
        meta["source"]["path"] = json!(self.source_path(&kept.to)?);
        changes.write(&path, &serialized(&path, &meta)?)?;
        let mut result = json!({"from":kept.from,"to":kept.to});
        if kept.area == "changes" {
            result["proposal"] = json!(true);
        }
        let mut rebound = None;
        if let Some(earlier) = &kept.structure_review {
            let structure = self.rebind_structure(changes, kept, &dir, earlier)?;
            rebound = (structure == "kept").then_some(earlier);
            result["structure_review"] = json!(structure);
        }
        let fingerprint = self.fingerprint(&dir)?.context("document.yml missing")?;
        // A record of the content as it is names it under its new ID. One of
        // the content before edits the document still holds stays as it is,
        // with the ID it is of, as the edits may be taken back.
        let rename = |record: &mut Value, key: &str, current: bool| {
            if current {
                record[key] = json!(fingerprint);
            }
            let earlier = record["moved_from"]["document_id"].as_str();
            if current || earlier == Some(kept.to.as_str()) {
                if let Some(record) = record.as_object_mut() {
                    record.remove("moved_from");
                }
            } else if earlier.is_none() {
                record["moved_from"] = json!({"document_id":kept.from});
                if let Some(hash) = rebound {
                    record["moved_from"]["structure_review"] = json!(hash);
                }
            }
        };
        if kept.area == "changes" {
            let path = dir.join("proposal.json");
            let mut proposal = read(&path, Some("proposal"))?;
            proposal["document_id"] = json!(kept.to);
            rename(&mut proposal, "extracted", extracted);
            if kept.based {
                proposal["base"] = json!(self.base_of(&self.document(&kept.to)?)?);
            }
            changes.write(&path, &serialized(&path, &proposal)?)?;
        }
        if let Some((mut formation, _)) = formation {
            rename(&mut formation, "content", kept.formed);
            let path = dir.join("formation.json");
            changes.write(&path, &serialized(&path, &formation)?)?;
        }
        if let Some(mut review) = review {
            rename(&mut review, "content", kept.reviewed);
            review["formation"] = json!(self.formation(&dir)?.1);
            let path = dir.join("review.json");
            changes.write(&path, &serialized(&path, &review)?)?;
        }
        ensure!(
            !kept.reviewed || self.current_review(&dir)?.is_some(),
            "the review of {} did not follow it to {}",
            kept.from,
            kept.to
        );
        result["reviewed"] = json!(kept.reviewed);
        Ok(result)
    }

    /// Makes the review of the structure interpretation of the moved records
    /// in `dir`, which bound the hash `earlier` of the structure at the
    /// earlier ID, bind the same structure at the new ID. Returns `kept`, or
    /// `lapsed` when the review was not of the structure as it was. The
    /// structure is that of the original the records were made from: whether
    /// the review holds for one changed since is for its import to tell.
    fn rebind_structure(
        &self,
        changes: &mut Transaction,
        kept: &Kept,
        dir: &Path,
        earlier: &str,
    ) -> Result<&'static str> {
        let inspected = self.inspect(dir, false)?;
        let Some((mut structure, _)) = self.recorded_interpretation(&inspected)? else {
            return Ok("lapsed");
        };
        let was = crate::document_structure::content_hash_at(
            &mut structure,
            &kept.from,
            &self.source_path(&kept.from)?,
        );
        if was != earlier {
            return Ok("lapsed");
        }
        let now = crate::document_structure::content_hash(&structure);
        let path = dir.join("mappings.yml");
        let mut mappings = read_mappings(&path)?;
        mappings["interpretation"]["review"]["content_hash"] = json!(now);
        changes.write(&path, &stored_mappings(&path, &mappings)?)?;
        Ok("kept")
    }

    fn remove_confirmation(&self, id: &str) -> Result<()> {
        let folder = under(&self.arp, &format!("cache/confirmations/{id}"))?;
        if folder.exists() {
            remove_folder(&folder, "remove the export confirmation")?;
            remove_empty_directories(folder.parent().unwrap(), &self.arp);
        }
        Ok(())
    }

    /// Documents and proposals at or below `scope` whose original no longer exists.
    pub fn missing(&self, scope: Option<&str>) -> Result<Vec<String>> {
        let mut ids: BTreeSet<String> = self.ids("documents", scope)?.into_iter().collect();
        ids.extend(self.ids("changes", scope)?);
        let mut missing = vec![];
        if ids.is_empty() {
            return Ok(missing);
        }
        let sources = self.source_path("")?;
        for id in ids {
            if self.original(&format!("{sources}{id}"))?.is_none() {
                missing.push(id);
            }
        }
        Ok(missing)
    }

    /// Removes what the records of the documents and proposals `ids`, removed
    /// now, left: the folders they stood in alone, their views and export
    /// confirmations.
    pub(super) fn forget_removed(&self, ids: &BTreeSet<String>) -> Result<()> {
        for id in ids {
            for area in ["documents", "changes"] {
                let dir = under(&self.arp, &format!("{area}/{id}"))?;
                remove_empty_directories(dir.parent().unwrap(), &self.arp);
            }
            self.forget_derived(id)?;
        }
        Ok(())
    }

    /// Removes the views and the export confirmation the records of `id` had.
    pub(super) fn forget_derived(&self, id: &str) -> Result<()> {
        self.remove_views(id, true)?;
        self.remove_structure_view(id)?;
        self.remove_confirmation(id)
    }

    /// Removes the documents and proposals at or below `scope`. Their
    /// originals must be gone already, or with `delete_originals` are deleted
    /// with them, when each holds what was imported. The registry's records
    /// citing them are listed, for them to be retired or cite another
    /// document; a moved original is moved with `relocate` instead.
    pub fn remove(&self, scope: &str, delete_originals: bool) -> Result<Value> {
        let (out, ids) = Transaction::run(&self.arp, |changes| {
            self.remove_records(changes, scope, delete_originals)
        })?;
        self.forget_removed(&ids)?;
        Ok(out)
    }

    /// [`Self::remove`] as one of the `changes`. The IDs it returns are for
    /// [`Self::forget_removed`], once the changes are made.
    pub(super) fn remove_records(
        &self,
        changes: &mut Transaction,
        scope: &str,
        delete_originals: bool,
    ) -> Result<(Value, BTreeSet<String>)> {
        document_id(scope)?;
        let mut ids: BTreeSet<String> = self.ids("documents", Some(scope))?.into_iter().collect();
        ids.extend(self.ids("changes", Some(scope))?);
        ensure!(!ids.is_empty(), "{}", self.none_below(scope));
        let missing: BTreeSet<_> = self.missing(Some(scope))?.into_iter().collect();
        // An excluded or superseded original is not a document, so it stays
        // where it is.
        let exclusion = self.exclusion()?;
        let superseded = self.superseded()?;
        let (excluded, present): (Vec<&String>, Vec<&String>) = ids
            .iter()
            .filter(|id| !missing.contains(*id))
            .partition(|id| exclusion.pattern(id).is_some() || superseded.contains_key(*id));
        if !delete_originals && !present.is_empty() {
            let present: Vec<&str> = present.iter().map(|id| id.as_str()).collect();
            return Err(Rejection(json!({"code":"originals_exist","message":format!(
                "originals still exist: {}; move them with documents move, or delete them too with --delete-originals",
                present.join(", ")
            )}))
            .into());
        }
        let mut originals = vec![];
        for id in &present {
            let path = self
                .original(&self.source_path(id)?)?
                .context("original missing")?;
            let held = crate::data::hash_file(&path, false)?;
            let mut imported = vec![];
            for area in ["documents", "changes"] {
                let meta = under(&self.arp, &format!("{area}/{id}/document.yml"))?;
                if meta.is_file() {
                    imported.push(read(&meta, Some("document"))?["source"]["sha256"].clone());
                }
            }
            ensure!(
                imported.contains(&json!(held)),
                "the original of {id} holds changes not imported; import it first, or delete it yourself"
            );
            originals.push(path);
        }
        let runs = crate::workflow::ensure_no_open_run(&self.root, &ids, "remove")?;
        let registry_path = under(&self.arp, "registry")?;
        let citing = if registry_path.join("registry.json").is_file() {
            registry::citing(&registry::load(&registry_path)?, &ids)?
        } else {
            BTreeMap::new()
        };
        let mut gone: Vec<_> = originals
            .into_iter()
            .map(|path| (path, changes.place(), "delete the original"))
            .collect();
        for area in ["documents", "changes"] {
            for id in &ids {
                let dir = under(&self.arp, &format!("{area}/{id}"))?;
                if dir.exists() {
                    gone.push((dir, changes.place(), "remove the document"));
                }
            }
        }
        changes.moves(&gone)?;
        let mut out = json!({"removed":ids});
        if !present.is_empty() {
            out["deleted_originals"] = json!(present);
        }
        if !excluded.is_empty() {
            out["kept_originals"] = json!(excluded);
        }
        // The originals the removed documents superseded stay out of import.
        let earlier: Vec<&String> = superseded
            .iter()
            .filter(|(_, by)| ids.contains(*by))
            .map(|(old, _)| old)
            .collect();
        if !earlier.is_empty() {
            out["still_superseded"] = json!(earlier);
        }
        if !runs.is_empty() {
            out["workflows"] = json!(runs);
        }
        if !citing.is_empty() {
            out["registry_entries"] = json!(citing);
            out["detail"] = json!(
                "These registry records quote the removed documents: retire them, or cite another document, with spec registry apply."
            );
        }
        Ok((out, ids))
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_project::*;
    use super::*;

    fn error<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => panic!("not refused"),
            Err(error) => format!("{error:#}"),
        }
    }

    fn page(text: &str) -> Vec<u8> {
        format!("<p>{text}</p>").into_bytes()
    }

    fn held(root: &Path) -> Vec<String> {
        crate::data::files(root).unwrap().into_keys().collect()
    }

    fn put(root: &Path, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    #[test]
    fn an_id_is_free_only_beside_ids_it_can_stand_with() {
        check_beside("a/b.xlsx", "a/c.xlsx").unwrap();
        check_beside("a/b.xlsx", "b/b.xlsx").unwrap();
        for (new, existing, says) in [
            ("a/b.xlsx", "a/b.xlsx", "already at a/b.xlsx"),
            ("a/B.xlsx", "a/b.xlsx", "only in letter case"),
            ("A/c.xlsx", "a/b.xlsx", "only in letter case"),
            ("a", "a/b.xlsx", "a file and a folder"),
            ("a/b.xlsx/c", "a/b.xlsx", "a file and a folder"),
        ] {
            let error = error(check_beside(new, existing));
            assert!(error.contains(says), "{new} beside {existing}: {error}");
        }
    }

    #[test]
    fn the_folder_of_an_id_is_what_stands_before_its_name() {
        assert_eq!(parent_of("a/b/c.xlsx"), "a/b");
        assert_eq!(parent_of("c.xlsx"), "");
    }

    #[test]
    fn a_tree_moves_into_folders_there_and_comes_back_whole() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(
            root,
            &[
                ("from/x/1.txt", "1"),
                ("from/2.txt", "2"),
                ("to/x/3.txt", "3"),
            ],
        );
        let before = held(root);
        let (from, to) = (root.join("from"), root.join("to"));
        check_tree(&from, &to).unwrap();
        fs::create_dir(root.join(".arp")).unwrap();
        let undone = Transaction::run(&root.join(".arp"), |changes| -> Result<()> {
            move_tree(changes, &from, &to)?;
            move_tree(
                changes,
                &root.join("to/2.txt"),
                &root.join("new/deep/2.txt"),
            )?;
            changes.write(&root.join("to/x/3.txt"), b"three")?;
            let mut files = held(root);
            files.retain(|file| !file.starts_with(".arp"));
            assert_eq!(files, ["new/deep/2.txt", "to/x/1.txt", "to/x/3.txt"]);
            assert!(!from.exists());
            bail!("taken back")
        });
        assert_eq!(error(undone), "taken back");
        assert_eq!(held(root), before);
        assert_eq!(fs::read(root.join("to/x/3.txt")).unwrap(), b"3");
        assert!(!root.join("new").exists(), "the folders made are gone");
    }

    #[test]
    fn a_tree_meeting_a_file_of_its_name_is_not_moved() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(root, &[("from/x/1.txt", "1"), ("to/x/1.txt", "1")]);
        let from = root.join("from");
        assert!(error(check_tree(&from, &root.join("to"))).contains("both"));
        // A name apart is no meeting, and neither is the path itself.
        check_tree(&from, &root.join("other")).unwrap();
        check_tree(&from, &from).unwrap();
    }

    #[test]
    fn a_document_moves_with_its_original_records_and_review() {
        let project = Project::empty();
        project.adopt("a/one.html", &page("一"));
        let store = &project.store;
        store.review("a/one.html", "確認者").unwrap();
        let out = store
            .relocate("a/one.html", "b/c/two.html", "test", "整理")
            .unwrap();
        assert_eq!(out["state"], "moved");
        assert_eq!(out["moved"][0]["original"], "moved");
        assert!(out.get("reimport").is_none());
        assert!(!project.original("a/one.html").exists());
        assert_eq!(
            fs::read(project.original("b/c/two.html")).unwrap(),
            page("一")
        );
        assert_eq!(store.ids("documents", None).unwrap(), ["b/c/two.html"]);
        assert!(!store.arp.join("documents/a").exists(), "no empty folder");
        let dir = store.document("b/c/two.html").unwrap();
        let moved = store.inspect(&dir, true).unwrap();
        assert!(moved.reviewed && moved.source_current);
        assert_eq!(moved.meta["document_id"], "b/c/two.html");
        let reviewer = store.reviewer("b/c/two.html").unwrap();
        assert_eq!(reviewer.as_deref(), Some("確認者"));
    }

    #[test]
    fn a_folder_moves_with_its_documents_and_proposals() {
        let project = Project::empty();
        project.adopt("old/one.html", &page("一"));
        project.import("old/sub/two.html", &page("二"));
        let store = &project.store;
        store.relocate("old", "new", "test", "整理").unwrap();
        assert_eq!(store.ids("documents", None).unwrap(), ["new/one.html"]);
        assert_eq!(store.ids("changes", None).unwrap(), ["new/sub/two.html"]);
        // The proposal is still one to adopt.
        store
            .adopt_import("new/sub/two.html")
            .expect("adopt the proposal moved");
        assert!(store.missing(None).unwrap().is_empty());
    }

    #[test]
    fn an_original_moved_by_hand_is_found_at_the_new_place() {
        let project = Project::empty();
        project.adopt("one.html", &page("一"));
        fs::rename(project.original("one.html"), project.original("two.html")).unwrap();
        let store = &project.store;
        assert_eq!(store.missing(None).unwrap(), ["one.html"]);
        let out = store
            .relocate("one.html", "two.html", "test", "改名")
            .unwrap();
        assert_eq!(out["moved"][0]["original"], "already_moved");
        assert!(store.missing(None).unwrap().is_empty());
    }

    #[test]
    fn a_move_changing_only_letter_case_is_made() {
        let project = Project::empty();
        project.adopt("one.html", &page("一"));
        let store = &project.store;
        store
            .relocate("one.html", "One.html", "test", "改名")
            .unwrap();
        assert_eq!(store.ids("documents", None).unwrap(), ["One.html"]);
        assert!(held(&store.sources().unwrap()).contains(&"One.html".to_owned()));
    }

    #[test]
    fn pictures_read_by_relative_paths_ask_for_an_import_in_another_folder() {
        let project = Project::empty();
        let html = r#"<p>図</p><img src="fig.png" alt="図1">"#;
        project.adopt("a/one.html", html.as_bytes());
        let store = &project.store;
        let out = store
            .relocate("a/one.html", "a/two.html", "test", "改名")
            .unwrap();
        assert!(out.get("reimport").is_none(), "the folder is the same");
        let out = store
            .relocate("a/two.html", "b/two.html", "test", "移動")
            .unwrap();
        assert_eq!(out["reimport"], json!(["b/two.html"]));
    }

    #[test]
    fn moves_that_cannot_be_made_change_nothing() {
        let project = Project::empty();
        project.adopt("a/one.html", &page("一"));
        project.adopt("two.html", &page("二"));
        fs::write(project.original("free.html"), "他").unwrap();
        let store = &project.store;
        let before = held(project.temp.path());
        for (from, to, says) in [
            ("a/one.html", "a/one.html", "already at"),
            ("a", "a/b", "inside itself"),
            ("a/one.html", "a", "into a folder holding it"),
            ("none.html", "x.html", "no document at or below none.html"),
            ("a/one.html", "two.html", "already at two.html"),
            ("a/one.html", "free.html", "both"),
        ] {
            let error = error(store.relocate(from, to, "test", "r"));
            assert!(error.contains(says), "{from} to {to}: {error}");
        }
        assert!(store.relocate("a/one.html", "b.html", " ", "r").is_err());
        assert!(store.relocate("a/one.html", "b.html", "test", "").is_err());
        fs::remove_file(project.original("a/one.html")).unwrap();
        let error = error(store.relocate("a/one.html", "b.html", "test", "r"));
        assert!(error.contains("is at neither"), "{error}");
        fs::write(project.original("a/one.html"), page("一")).unwrap();
        assert_eq!(held(project.temp.path()), before);
    }

    #[test]
    fn documents_are_removed_once_their_originals_are_gone_or_with_them() {
        let project = Project::empty();
        project.adopt("a/one.html", &page("一"));
        project.adopt("two.html", &page("二"));
        let store = &project.store;
        assert!(error(store.remove("a/one.html", false)).contains("originals still exist"));
        fs::remove_file(project.original("a/one.html")).unwrap();
        assert_eq!(
            store.remove("a", false).unwrap(),
            json!({"removed":["a/one.html"]})
        );
        assert!(!store.arp.join("documents/a").exists());
        assert_eq!(
            store.remove("two.html", true).unwrap(),
            json!({"removed":["two.html"],"deleted_originals":["two.html"]})
        );
        assert!(!project.original("two.html").exists());
        assert!(store.ids("documents", None).unwrap().is_empty());
        assert!(error(store.remove("two.html", true)).contains("no document at or below"));
    }

    #[test]
    fn an_original_changed_since_import_is_not_deleted() {
        let project = Project::empty();
        project.adopt("one.html", &page("一"));
        fs::write(project.original("one.html"), page("変更")).unwrap();
        let store = &project.store;
        assert!(error(store.remove("one.html", true)).contains("holds changes not imported"));
        assert!(project.original("one.html").exists());
        assert_eq!(store.ids("documents", None).unwrap(), ["one.html"]);
    }
}
