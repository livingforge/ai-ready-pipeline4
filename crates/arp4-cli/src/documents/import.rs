use super::*;
use crate::data::reason;
use crate::document_source::encryption::{self, Protected, Protection};
use crate::document_structure::Carrier;
use crate::office_conversion::Converted;
use crate::office_session::Office;
use crate::project::{BinaryOriginals, ProtectedOriginals};
use crate::rights_management::{Application, Unprotected};
use encoding_rs::Encoding;
use foldhash::HashSet;
use std::io::Read as _;

/// The entry of `failed` for the document `id`, which `error` kept from being
/// imported, converted, adopted or shown.
pub(super) fn failure(id: &str, error: &anyhow::Error) -> Value {
    let mut record = json!({"document_id":id,"reason":reason(error)});
    if let Some(payload) = crate::data::rejection(error) {
        for key in ["code", "stage", "candidates", "next_actions"] {
            if let Some(value) = payload.get(key) {
                record[key] = value.clone();
            }
        }
    }
    record
}

/// What `import` of one original returns, with a panic in it as an error:
/// a defect one original meets does not keep the others from being imported.
fn contained<T>(import: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(import)).unwrap_or_else(|panic| {
        let told = crate::data::panic_message(&*panic);
        Err(Rejection(json!({"code":"internal_error",
            "message":format!("ARP failed while reading the original: {told}. This is a defect of ARP, not of the file; report it with the place in ARP's source that standard error names")}))
        .into())
    })
}

/// What [`Store::import_changed`] did with an original.
enum Change {
    /// The document or its proposal is of the original as it is.
    Unchanged,
    /// The proposal held what the adopted document holds, and is removed; its
    /// empty folders are left to [`Store::settled`].
    AsAdopted,
    /// The result telling of the proposal made.
    Proposed(Value),
}

/// The originals over this many bytes are imported and adopted one at a time,
/// as reading one takes many times its size in memory.
const LARGE_ORIGINAL: u64 = 8 << 20;

/// Whether each of `ids`, or a folder it lies in, differs from one before it
/// only in letter case. Which of the two is imported depends on their order.
fn differing_in_case<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<bool> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    ids.map(|id| {
        id.match_indices('/')
            .map(|(end, _)| &id[..end])
            .chain([id])
            .fold(false, |differs, path| {
                differs | (*seen.entry(path.to_lowercase()).or_insert(path) != path)
            })
    })
    .collect()
}

/// Records written after import, which the proposal does not contain yet.
const LATER_RECORDS: [&str; 3] = ["formation.json", "review.json", "prompt.txt"];

/// How the encryption of an Office original is removed, by `documents
/// unprotect` or by an import the project lets remove it: a
/// password-encrypted original is decrypted with the first of `passwords`
/// that opens it, and rights management protection (IRM and sensitivity
/// labels) is removed by desktop Office.
pub struct Unprotection {
    passwords: Vec<String>,
    rights_management: Remover,
}

/// Removes the rights management protection of an original: given desktop
/// Office, the original and a folder for its files, as
/// [`crate::rights_management::remove`] is.
pub type Remover = fn(&mut Office, &Path, &Path) -> Result<Unprotected>;

impl Default for Unprotection {
    fn default() -> Self {
        Self::new(vec![])
    }
}

impl Unprotection {
    pub fn new(passwords: Vec<String>) -> Self {
        Self::with_rights_management(passwords, crate::rights_management::remove)
    }

    /// Removes rights management protection with `remove` in place of desktop
    /// Office.
    pub fn with_rights_management(passwords: Vec<String>, remove: Remover) -> Self {
        Self {
            passwords,
            rights_management: remove,
        }
    }
}

/// Saves a binary Office original as Open XML: given desktop Office, the
/// original and a folder for its files, as
/// [`crate::office_conversion::convert`] is.
pub type Converter = fn(&mut Office, &Path, &Path) -> Result<Converted>;

/// An original desktop Office made readable before its import.
struct Readable {
    /// The original and its document ID, which a conversion changes.
    path: PathBuf,
    id: String,
    /// The record of the conversion.
    converted: Option<Value>,
    /// The record of the protection removed.
    unprotected: Option<Value>,
}

/// What `work` returns for each of `items`, in their order. Those the same
/// Office application handles are worked on one after another, so that it
/// starts once; `application` tells which does, if any.
fn by_application<T, R>(
    items: Vec<T>,
    application: impl Fn(&T) -> Option<Application>,
    mut work: impl FnMut(T) -> R,
) -> Vec<R> {
    let mut items: Vec<(usize, T)> = items.into_iter().enumerate().collect();
    items.sort_by_key(|(_, item)| application(item));
    let mut done: Vec<(usize, R)> = items
        .into_iter()
        .map(|(place, item)| (place, work(item)))
        .collect();
    done.sort_by_key(|(place, _)| *place);
    done.into_iter().map(|(_, result)| result).collect()
}

/// How the Office original at `path` is encrypted, if it is.
fn office_protection(path: &Path) -> Result<Option<Protection>> {
    // An encrypted package is an OLE compound file; a ZIP is not read.
    let mut start = vec![];
    crate::data::open_original(path)?
        .take(8)
        .read_to_end(&mut start)?;
    if !encryption::compound_file(&start) {
        return Ok(None);
    }
    Ok(encryption::protection(&crate::data::read_original(path)?))
}

/// How the protection `protected` is removed: with its `password` or by
/// desktop `office`, both by `documents unprotect`, or `manual`ly outside ARP.
fn removal(protected: &Protected) -> &'static str {
    match protected.protection {
        _ if !protected.removable => "manual",
        Protection::Password => "password",
        Protection::RightsManagement => "office",
    }
}

/// The originals below the sources folder that are no documents: those the
/// project excludes and those another version supersedes.
pub(super) struct LeftOut {
    sources: PathBuf,
    exclusion: crate::project::Exclusion,
    superseded: BTreeMap<String, String>,
}

impl LeftOut {
    /// What the folder `dir` of the sources holds that is not left out. Its
    /// entries are read from the listing of the folder alone, not opened: a
    /// name Windows reserves opens a device or another file.
    pub(super) fn entries(&self, dir: &Path) -> Result<Entries> {
        let mut entries = Entries::default();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // Hidden files and Office lock files are not documents.
            if name.starts_with('.') || name.starts_with("~$") {
                continue;
            }
            let meta = entry.metadata()?;
            // Excluded and superseded originals are not documents and are
            // not listed.
            let id = id_below(path.strip_prefix(&self.sources)?);
            let folder = meta.is_dir() || is_link(&meta);
            if self.exclusion.pattern(&id).is_some()
                || folder && self.exclusion.pattern(&format!("{id}/")).is_some()
                || self.superseded.contains_key(&id)
            {
                continue;
            }
            if is_link(&meta) {
                let error = anyhow::anyhow!("links are not allowed: {}", path.display());
                entries.refused.push((id, error));
            } else if let Err(error) = usable_name(&id) {
                entries.refused.push((id, error));
            } else if meta.is_dir() {
                entries.folders.push(path);
            } else if meta.is_file() {
                entries.files.push((path, id));
            }
        }
        Ok(entries)
    }
}

/// What a folder of the sources holds that may be documents.
#[derive(Default)]
pub(super) struct Entries {
    pub(super) folders: Vec<PathBuf>,
    /// The originals, each with its document ID.
    pub(super) files: Vec<(PathBuf, String)>,
    /// The links and the originals and folders whose names no document can
    /// have, by the IDs they would have, with why. They are neither read nor
    /// followed, and keep no other original from being read.
    refused: Vec<(String, anyhow::Error)>,
}

/// The originals below a folder of the sources, each with its document ID,
/// and those refused, as [`Entries`] has them, in the order of their paths.
#[derive(Default)]
pub(super) struct Originals {
    pub(super) files: Vec<(PathBuf, String)>,
    refused: Vec<(String, anyhow::Error)>,
}

/// The document ID of the original at `relative`, its path below the sources
/// folder.
fn id_below(relative: &Path) -> String {
    let names = relative.components();
    let names = names.map(|name| name.as_os_str().to_string_lossy());
    names.collect::<Vec<_>>().join("/")
}

/// Fails when no document can have the ID `id`, for a name Windows or Git
/// does not take.
pub(super) fn usable_name(id: &str) -> Result<()> {
    document_id(id).map_err(|error| {
        anyhow::anyhow!("{error}; have the user rename the original or its folder, then import it")
    })
}

/// How the rows and columns of an Excel original are found to be those of the
/// document made from the version before.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Matching {
    /// Only where they are known to be the same: an original changed so that
    /// they may have moved is refused while the document holds work on them,
    /// and is matched by its values when it holds none.
    Known,
    /// By their values where they are not known to be the same, as the user
    /// chose with --force.
    Chosen,
    /// By their values: a later version of the original the user named.
    Version,
}

impl Store {
    /// The original named on the command line and its document ID: an absolute path,
    /// a path from the project root, or a path from the sources folder.
    pub fn resolve(&self, source: &Path) -> Result<(PathBuf, String)> {
        let sources = self.sources()?;
        let path = if source.is_absolute() {
            source.to_owned()
        } else {
            let direct = self.root.join(source);
            if direct.exists() {
                direct
            } else {
                sources.join(source)
            }
        };
        let path = crate::data::canonicalize(&path).map_err(|error| {
            // A name Windows reads otherwise is not found under it.
            let named = source.components().filter_map(|name| match name {
                std::path::Component::Normal(name) => Some(name.to_string_lossy()),
                _ => None,
            });
            match named.map(|name| usable_name(&name)).find(Result::is_err) {
                Some(Err(refusal)) => refusal,
                _ => anyhow::Error::from(error)
                    .context(format!("original not found: {}", source.display())),
            }
        })?;
        let sources = crate::data::canonicalize(&sources).context("sources folder missing")?;
        let below = crate::data::below(&path, &sources)?.with_context(|| {
            format!(
                "place the original under the sources folder {}: {} lies outside it",
                sources.display(),
                source.display()
            )
        })?;
        Ok((path, id_below(&below)))
    }
    /// The document ID of the original, or of the folder of originals, that
    /// `source` names as [`Self::resolve`] takes it, also when it is not there
    /// any more; none for the sources folder itself and for a place outside it.
    pub fn id_at(&self, source: &Path) -> Option<String> {
        let id = self.resolve(source).map(|(_, id)| id).ok().or_else(|| {
            // Where it was: below the nearest folder that is still there.
            let folders = source.ancestors().skip(1);
            let there = folders
                .filter(|folder| !folder.as_os_str().is_empty())
                .find_map(|folder| {
                    let (_, id) = self.resolve(folder).ok()?;
                    Some((id, id_below(source.strip_prefix(folder).ok()?)))
                });
            match there {
                Some((folder, below)) if folder.is_empty() => Some(below),
                Some((folder, below)) => Some(format!("{folder}/{below}")),
                None if source.is_absolute() => None,
                None => Some(id_below(source)),
            }
        })?;
        document_id(&id).is_ok().then_some(id)
    }
    /// The project-relative path of the original a document ID names.
    pub fn source_path(&self, id: &str) -> Result<String> {
        let config = read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?;
        Ok(format!("{}/{id}", string(&config["sources"])?))
    }

    /// Import every original below a folder of the sources. Originals whose proposal or
    /// adopted document already has their hash are left alone, originals moved by hand
    /// are listed under `moved` for `documents move` (see [`Self::moved_originals`]),
    /// and documents whose original is gone are listed for `documents remove`. An
    /// original that cannot be imported, also for its name or as it is a link, is
    /// listed under `failed` and the others are still imported. A protected original is listed under `skipped` with its
    /// `protection`, unless the project lets import remove it. A binary Office
    /// original is listed under `skipped` too, unless the project lets import
    /// convert it: it is then listed under `converted` and the Open XML file
    /// that took its place is imported. So is a text original in another
    /// encoding than UTF-8, which `documents convert` converts.
    pub fn import_folder(
        &self,
        source: &Path,
        force: bool,
        unprotection: &Unprotection,
    ) -> Result<Value> {
        let (dir, scope) = self.resolve(source)?;
        ensure!(dir.is_dir(), "import a folder or use a file: {scope}");
        self.ensure_folder_included(&scope)?;
        let unprotection = self.unprotection_at_import(unprotection)?;
        let exclusion = self.exclusion()?;
        let convert = self.binary_originals()? == BinaryOriginals::Convert;
        let formats = crate::document_source::input_formats();
        let mut converted = vec![];
        let mut imported = vec![];
        let mut unchanged = vec![];
        let mut pending_proposals = vec![];
        let mut skipped = vec![];
        let mut unprotected = vec![];
        let mut findings = vec![];
        let mut structure_pending = vec![];
        let Originals {
            files: mut remaining,
            refused,
        } = self.originals_below(&dir)?;
        let mut failed: Vec<Value> = refused
            .iter()
            .map(|(id, error)| failure(id, error))
            .collect();
        let moved = self.moved_originals(&remaining)?;
        let moved_to: BTreeSet<&str> = moved.values().map(String::as_str).collect();
        remaining.retain(|(_, id)| !moved_to.contains(id.as_str()));
        // All that needs Office is done first: it is not kept open while the
        // originals are read.
        let readable = self.make_readable(remaining, convert, unprotection);
        let changes = self.import_each(&readable, force, unprotection)?;
        for ((id, readable), change) in readable.into_iter().zip(changes) {
            let Readable {
                path,
                id,
                converted: conversion,
                ..
            } = match readable {
                Ok(readable) => readable,
                Err(error) => {
                    failed.push(failure(&id, &error));
                    continue;
                }
            };
            converted.extend(conversion);
            let ext = extension(&path);
            if let Some(replacement) = crate::document_source::binary_office_replacement(&ext) {
                skipped.push(json!({"document_id":id,"reason":format!("binary Office format; save as {replacement}, or convert it with documents convert once the user approves")}));
                continue;
            }
            if !formats.contains(&ext.as_str()) {
                skipped.push(json!({"document_id":id,"reason":"unsupported format"}));
                continue;
            }
            let change = change.expect("an original of a format import reads is imported");
            match change.and_then(|change| self.settled(&id, change)) {
                Ok(Some(result)) => {
                    if let Some(record) = result.get("unprotected") {
                        let mut record = record.clone();
                        record["document_id"] = json!(id);
                        unprotected.push(record);
                    }
                    for finding in result["findings"].as_array().into_iter().flatten() {
                        let mut finding = finding.clone();
                        finding["document_id"] = json!(id);
                        findings.push(finding);
                    }
                    if result["structure"]["review"] == "pending" {
                        structure_pending.push(json!(id));
                    }
                    imported.push(json!(id));
                }
                Ok(None) => {
                    if self.proposal_path(&id)?.exists() {
                        pending_proposals.push(json!(id));
                    }
                    unchanged.push(json!(id));
                }
                Err(error) => match error.downcast_ref::<Protected>() {
                    Some(protected) => skipped.push(json!({"document_id":id,
                        "reason":protected.to_string(),
                        "protection":protected.protection.name()})),
                    None => match crate::data::rejection(&error) {
                        Some(payload)
                            if payload["code"] == crate::document_source::TEXT_NOT_UTF8 =>
                        {
                            skipped.push(json!({"document_id":id,"reason":payload["message"]}));
                        }
                        _ => failed.push(failure(&id, &error)),
                    },
                },
            }
        }
        let missing: Vec<String> = self
            .missing(Some(scope.as_str()).filter(|s| !s.is_empty()))?
            .into_iter()
            .filter(|id| !moved.contains_key(id))
            .collect();
        let mut result = json!({"imported":imported,"unchanged":unchanged,"pending_proposals":pending_proposals,"skipped":skipped,"failed":failed,"unprotected":unprotected,"converted":converted,"missing":missing});
        // Documents imported before their originals were excluded, for
        // `documents remove`, which keeps the originals.
        let scope = Some(scope.as_str()).filter(|s| !s.is_empty());
        let mut held: BTreeSet<String> = self.ids("documents", scope)?.into_iter().collect();
        held.extend(self.ids("changes", scope)?);
        let superseded = self.superseded()?;
        let excluded: Vec<&String> = held
            .iter()
            .filter(|id| {
                (exclusion.pattern(id).is_some() || superseded.contains_key(*id))
                    && !missing.contains(id)
            })
            .collect();
        if !excluded.is_empty() {
            result["excluded"] = json!(excluded);
        }
        // The originals as import leaves them: a converted one has another name.
        let left = self.originals_below(&dir)?.files;
        let ids: Vec<String> = left.into_iter().map(|(_, id)| id).collect();
        let candidates = self.version_candidates(&ids)?;
        if !candidates.is_empty() {
            result["version_candidates"] = json!(candidates);
            result["detail"] = json!(versions::CANDIDATES_DETAIL);
        }
        if let Some(history) = self.version_histories(&ids, 1)? {
            result["version_history"] = history;
        }
        if !findings.is_empty() {
            result["findings"] = json!(findings);
        }
        if !structure_pending.is_empty() {
            result["structure_pending"] = json!(structure_pending);
        }
        if !moved.is_empty() {
            result["moved"] = json!(
                moved
                    .iter()
                    .map(|(from, to)| json!({"from":from,"to":to}))
                    .collect::<Vec<_>>()
            );
        }
        Ok(result)
    }

    /// Imports each of the `originals` in a format import reads, several at
    /// once: most of the time of a small one is spent waiting for its records
    /// to be written. What each gave is in their order, `None` for those not
    /// imported.
    fn import_each(
        &self,
        originals: &[(String, Result<Readable>)],
        force: bool,
        unprotection: Option<&Unprotection>,
    ) -> Result<Vec<Option<Result<Change>>>> {
        let formats = crate::document_source::input_formats();
        let readable: Vec<(usize, &Readable)> = originals
            .iter()
            .enumerate()
            .filter_map(|(at, (_, readable))| Some((at, readable.as_ref().ok()?)))
            .filter(|(_, readable)| {
                let ext = extension(&readable.path);
                crate::document_source::binary_office_replacement(&ext).is_none()
                    && formats.contains(&ext.as_str())
            })
            .collect();
        let import = |(at, readable): &(usize, &Readable)| {
            let Readable { path, id, .. } = readable;
            let removed = readable.unprotected.clone();
            let change = contained(|| self.import_changed(path, id, force, unprotection, removed));
            (*at, change)
        };
        let large = |(_, readable): &(usize, &Readable)| large_original(&readable.path);
        let later = differing_in_case(readable.iter().map(|(_, readable)| readable.id.as_str()));
        let (first, later): (Vec<_>, Vec<_>) = readable
            .into_iter()
            .zip(later)
            .partition(|(_, later)| !later);
        let first: Vec<_> = first.into_iter().map(|(original, _)| original).collect();
        let mut changes: Vec<Option<Result<Change>>> = originals.iter().map(|_| None).collect();
        let mut done = self.beside_each_other(&first, large, import)?;
        done.extend(later.iter().map(|(original, _)| import(original)));
        for (at, change) in done {
            changes[at] = Some(change);
        }
        Ok(changes)
    }

    /// The results of `work`, which imports or adopts a document, on each of
    /// `items`, as [`crate::data::in_turn`] gives them. The folder of the
    /// stages is held meanwhile, as one that ends removes it when empty.
    pub(super) fn beside_each_other<T: Sync, R: Send>(
        &self,
        items: &[T],
        large: impl Fn(&T) -> bool + Sync,
        work: impl Fn(&T) -> R + Sync,
    ) -> Result<Vec<R>> {
        let _held = (items.len() > 1)
            .then(|| Stage::new_in(&under(&self.arp, "work")?, &self.arp))
            .transpose()?;
        Ok(crate::data::in_turn(items, large, work))
    }

    /// The result of `change`, which the import of `id` made, once what it
    /// left is removed: `None` when there is no proposal to tell of.
    fn settled(&self, id: &str, change: Change) -> Result<Option<Value>> {
        match change {
            Change::Unchanged => Ok(None),
            Change::AsAdopted => {
                self.tidy_after_proposal(&self.proposal_path(id)?, id)?;
                Ok(None)
            }
            Change::Proposed(result) => Ok(Some(result)),
        }
    }

    /// Has desktop Office make those of `originals`, given with their document
    /// IDs, readable that import cannot read: binary Office originals are
    /// converted where `convert` lets it, and rights management protection is
    /// removed with `unprotection`. Returns every original in its place, with
    /// the ID it had. Office has quit by then.
    fn make_readable(
        &self,
        originals: Vec<(PathBuf, String)>,
        convert: bool,
        unprotection: Option<&Unprotection>,
    ) -> Vec<(String, Result<Readable>)> {
        let mut office = Office::default();
        let originals = originals
            .into_iter()
            .map(|(path, id)| {
                let ext = extension(&path);
                let application = match crate::office_conversion::application(&ext) {
                    Some(application) => convert.then_some(application),
                    // One that cannot be read fails when it is imported.
                    None => Application::of(&ext).ok().filter(|_| {
                        unprotection.is_some()
                            && matches!(
                                office_protection(&path),
                                Ok(Some(Protection::RightsManagement))
                            )
                    }),
                };
                (path, id, application)
            })
            .collect();
        by_application(
            originals,
            |(_, _, application)| *application,
            |(path, id, application)| {
                let readable = contained(|| {
                    let mut readable = Readable {
                        path: path.clone(),
                        id: id.clone(),
                        converted: None,
                        unprotected: None,
                    };
                    if application.is_none() {
                        return Ok(readable);
                    }
                    if crate::document_source::binary_office_replacement(&extension(&path))
                        .is_some()
                    {
                        let (saved, record) = self.convert_original(
                            &path,
                            &id,
                            crate::office_conversion::convert,
                            unprotection,
                            &mut office,
                        )?;
                        readable.path = saved;
                        readable.id = string(&record["document_id"])?.to_owned();
                        readable.converted = Some(record);
                    } else if let Some(unprotection) = unprotection {
                        let (_, record) = self.remove_protection(
                            &path,
                            &crate::data::read_original(&path)?,
                            Protection::RightsManagement,
                            unprotection,
                            &mut office,
                        )?;
                        readable.unprotected = Some(record);
                    }
                    Ok(readable)
                });
                (id, readable)
            },
        )
    }

    /// `unprotection` when the project lets import remove the protection of
    /// originals, which import otherwise leaves alone.
    fn unprotection_at_import<'a>(
        &self,
        unprotection: &'a Unprotection,
    ) -> Result<Option<&'a Unprotection>> {
        Ok((self.protected_originals()? == ProtectedOriginals::Unprotect).then_some(unprotection))
    }

    /// The files below the folder `dir` of the sources that the project does
    /// not exclude, and those refused, in the order of their paths.
    pub(super) fn originals_below(&self, dir: &Path) -> Result<Originals> {
        let left_out = self.left_out()?;
        let mut pending = vec![dir.to_owned()];
        let mut originals = Originals::default();
        while let Some(dir) = pending.pop() {
            let entries = left_out.entries(&dir)?;
            pending.extend(entries.folders);
            originals.files.extend(entries.files);
            originals.refused.extend(entries.refused);
        }
        originals.files.sort();
        originals.refused.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(originals)
    }

    /// What tells the originals below the sources folder that are no
    /// documents from those that are.
    pub(super) fn left_out(&self) -> Result<LeftOut> {
        Ok(LeftOut {
            sources: crate::data::canonicalize(self.sources()?)?,
            exclusion: self.exclusion()?,
            superseded: self.superseded()?,
        })
    }

    /// The originals at or below `source` (the sources folder without one)
    /// that open only with their protection removed, which import leaves
    /// alone: each with its document ID, `protection`, `format` and how the
    /// protection is removed (`removal`): `password` and `office` by
    /// `documents unprotect`, `manual` outside ARP.
    pub fn protected(&self, source: Option<&Path>) -> Result<Vec<Value>> {
        let mut protected = vec![];
        for (path, id) in self.originals_at(source)? {
            if let Some(found) = self.protection_of(&path, &id)? {
                protected.push(json!({"document_id":id,
                    "format":extension(&path),
                    "protection":found.protection.name(),
                    "removal":removal(&found)}));
            }
        }
        Ok(protected)
    }

    /// Removes the protection of the Office original `source`, or of every
    /// protected Office original below the folder `source`, and saves each
    /// over unprotected; import then reads them. Lists the originals
    /// `unprotected`, those whose protection ARP does not remove
    /// (`not_removable`) and, below a folder, those whose protection could
    /// not be removed (`failed`), which stay as they were.
    pub fn unprotect(&self, source: &Path, unprotection: &Unprotection) -> Result<Value> {
        let (path, id) = self.resolve(source)?;
        let named = path.is_file();
        let mut unprotected = vec![];
        let mut not_removable = vec![];
        let mut failed = vec![];
        let mut removable = vec![];
        for (path, id) in self.originals_at(Some(source))? {
            let Some(found) = self.protection_of(&path, &id)? else {
                continue;
            };
            if !found.removable {
                ensure!(!named, "{found}");
                not_removable.push(json!({"document_id":id,
                    "protection":found.protection.name(),"reason":found.to_string()}));
                continue;
            }
            removable.push((path, id, found.protection));
        }
        let mut office = Office::default();
        let removed = by_application(
            removable,
            |(path, _, protection)| {
                Application::of(&extension(path))
                    .ok()
                    .filter(|_| *protection == Protection::RightsManagement)
            },
            |(path, id, protection)| {
                let removed = crate::data::read_original(&path).and_then(|raw| {
                    self.remove_protection(&path, &raw, protection, unprotection, &mut office)
                });
                (id, removed.map(|(_, record)| record))
            },
        );
        for (id, removed) in removed {
            match removed {
                Ok(mut record) => {
                    record["document_id"] = json!(id);
                    unprotected.push(record);
                }
                Err(error) if named => return Err(error),
                Err(error) => {
                    failed.push(failure(&id, &error));
                }
            }
        }
        ensure!(!named || !unprotected.is_empty(), "{id} is not protected");
        Ok(json!({"unprotected":unprotected,"not_removable":not_removable,"failed":failed}))
    }

    /// Converts the original `source`, or every original below the folder
    /// `source`, that import does not read for its format: a binary Office
    /// original to Open XML with desktop Office, the Open XML file taking its
    /// place and the binary file deleted, and a text original (.txt, .md,
    /// .csv, .tsv) in another encoding than UTF-8 to UTF-8 under the same
    /// name, read in `encoding` when given, else in the encoding found as
    /// [`crate::text_conversion::convert`] finds it. Import then reads them.
    /// Lists the originals `converted`: a binary Office original with the
    /// document ID of the Open XML file, the ID it is `from`, its `format` and
    /// whether it holds `macros`; a text original with its document ID,
    /// `format`, the `encoding` it was read in, whether the UTF-8 text starts
    /// with a byte order mark (`bom`) and its first lines with other
    /// characters than ASCII (`sample`). Below a folder, the originals that
    /// could not be converted are listed under `failed`, with the `code` and
    /// the `candidates` of an encoding not found unambiguously; they stay as
    /// they were. An Open XML file Office saves encrypted by IRM or a
    /// sensitivity label is unprotected with `unprotection`, and the original
    /// then lists what was removed under `unprotected`; without it the
    /// conversion is refused.
    pub fn convert(
        &self,
        source: &Path,
        encoding: Option<&'static Encoding>,
        unprotection: Option<&Unprotection>,
    ) -> Result<Value> {
        self.convert_with(
            source,
            crate::office_conversion::convert,
            encoding,
            unprotection,
        )
    }

    /// [`Self::convert`] with `converter` in place of desktop Office.
    pub fn convert_with(
        &self,
        source: &Path,
        converter: Converter,
        encoding: Option<&'static Encoding>,
        unprotection: Option<&Unprotection>,
    ) -> Result<Value> {
        let (path, id) = self.resolve(source)?;
        let named = path.is_file();
        let mut converted = vec![];
        let mut failed = vec![];
        let mut office = Office::default();
        let outcomes = by_application(
            self.originals_at(Some(source))?,
            |(path, _)| crate::office_conversion::application(&extension(path)),
            |(path, id)| {
                let format = extension(&path);
                let outcome = if crate::office_conversion::application(&format).is_some() {
                    self.convert_original(&path, &id, converter, unprotection, &mut office)
                        .map(|(_, record)| Some(record))
                } else if crate::text_conversion::is_text(&format) {
                    self.convert_text(&path, &id, encoding)
                } else {
                    Ok(None)
                };
                (id, outcome)
            },
        );
        for (id, outcome) in outcomes {
            match outcome {
                Ok(Some(record)) => converted.push(record),
                Ok(None) => {}
                Err(error) if named => return Err(error),
                Err(error) => failed.push(failure(&id, &error)),
            }
        }
        if named && converted.is_empty() {
            if crate::text_conversion::is_text(&extension(&path)) {
                bail!("{id} is UTF-8 already; import it as it is");
            }
            bail!(
                "{id} is neither a binary Office file (.xls/.xlsb/.xlt/.doc/.dot/.ppt/.pot/.pps) nor a text file (.txt/.md/.csv/.tsv) in another encoding than UTF-8"
            );
        }
        Ok(json!({"converted":converted,"failed":failed}))
    }

    /// Writes the text original at `path`, of the ID `id`, over in UTF-8, read
    /// in `encoding` or the encoding found. Returns the record of the
    /// conversion, or `None` when the original is UTF-8 already. Nothing
    /// changes when its encoding is not found or does not read it.
    fn convert_text(
        &self,
        path: &Path,
        id: &str,
        encoding: Option<&'static Encoding>,
    ) -> Result<Option<Value>> {
        let raw = crate::data::read_original(path)?;
        let format = extension(path);
        let limit = self.text_original_limit()?;
        let Some(converted) = crate::text_conversion::convert(&raw, &format, encoding)? else {
            return Ok(None);
        };
        // UTF-8 takes three bytes for a kana or kanji the original wrote in two.
        limit.ensure_within(id, converted.bytes.len() as u64)?;
        ensure!(
            crate::data::read_original(path)? == raw,
            "source changed while it was converted"
        );
        replace(path, &converted.bytes)?;
        Ok(Some(json!({"document_id":id,"format":format,
            "encoding":crate::text_conversion::label(converted.encoding),
            "bom":converted.bom,"sample":converted.sample})))
    }

    /// Saves the binary Office original at `path`, of the ID `id`, as Open
    /// XML beside it and deletes it. Returns the path of the Open XML file
    /// and the record of the conversion. Rights management protection on the
    /// Open XML file is removed with `unprotection`, and refused without it.
    /// Nothing changes when the conversion fails or a file already has the
    /// Open XML file's name.
    fn convert_original(
        &self,
        path: &Path,
        id: &str,
        converter: Converter,
        unprotection: Option<&Unprotection>,
        office: &mut Office,
    ) -> Result<(PathBuf, Value)> {
        let raw = crate::data::read_original(path)?;
        let stage = Stage::new_in(&under(&self.arp, "work")?, &self.arp)?;
        let mut converted = converter(office, path, stage.path())?;
        let mut unprotected = None;
        if encryption::protection(&converted.bytes) == Some(Protection::RightsManagement) {
            let format = &converted.format;
            let Some(unprotection) = unprotection else {
                return Err(crate::office_conversion::protected(format));
            };
            // Apart from the files the conversion left in its stage.
            let work = stage.path().join("unprotect");
            fs::create_dir(&work)?;
            let copy = stage.path().join(format!("encrypted.{format}"));
            fs::write(&copy, &converted.bytes)?;
            let plain = (unprotection.rights_management)(office, &copy, &work)
                .map_err(|error| crate::office_conversion::still_protected(format, &error))?;
            converted.bytes = plain.bytes;
            unprotected = Some(
                json!({"protection":Protection::RightsManagement.name(),"removed":plain.removed}),
            );
        }
        // Only a package ARP opens takes the place of the original.
        if let Err(error) = crate::document_source::office_package(&converted.bytes) {
            bail!("the converted file is not an Open XML package: {error:#}");
        }
        let target = path.with_extension(&converted.format);
        let target_id = Path::new(id)
            .with_extension(&converted.format)
            .to_string_lossy()
            .replace('\\', "/");
        self.ensure_included(&target_id)?;
        ensure!(
            !target.exists(),
            "{target_id} already exists; move or remove one of the two files, then convert again"
        );
        ensure!(
            crate::data::read_original(path)? == raw,
            "source changed while it was converted"
        );
        Transaction::run(&self.arp, |changes| {
            changes.write(&target, &converted.bytes)?;
            changes.remove(path, "delete the binary file")
        })?;
        let mut record = json!({"document_id":target_id,"from":id,"format":converted.format,"macros":converted.macros});
        if let Some(unprotected) = unprotected {
            record["unprotected"] = unprotected;
        }
        Ok((target, record))
    }

    /// The import that starts a project with no document and no proposal
    /// whose sources folder holds originals: all of them, adopted as
    /// extracted.
    pub fn first_import(&self) -> Result<Option<String>> {
        let sources = self.sources()?;
        if !sources.is_dir()
            || !self.ids("documents", None)?.is_empty()
            || !self.ids("changes", None)?.is_empty()
            || self
                .originals_below(&crate::data::canonicalize(&sources)?)?
                .files
                .is_empty()
        {
            return Ok(None);
        }
        let folder = sources
            .strip_prefix(&self.root)
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| sources.to_string_lossy().into_owned());
        Ok(Some(suggest("documents import", &[&folder], "--adopt")))
    }

    /// Fails for the folder `scope` of the sources when no document can lie
    /// in it, for its name or as the project excludes it.
    fn ensure_folder_included(&self, scope: &str) -> Result<()> {
        if scope.is_empty() {
            return Ok(());
        }
        usable_name(scope)?;
        self.ensure_included(&format!("{scope}/"))
    }

    /// The original `source` names, or the originals below the folder it
    /// names (the sources folder without one) that the project does not
    /// exclude, with their document IDs.
    fn originals_at(&self, source: Option<&Path>) -> Result<Vec<(PathBuf, String)>> {
        let sources = self.sources()?;
        let (path, scope) = self.resolve(source.unwrap_or(&sources))?;
        if path.is_file() {
            self.ensure_included(&scope)?;
            return Ok(vec![(path, scope)]);
        }
        ensure!(path.is_dir(), "not a file or folder: {scope}");
        self.ensure_folder_included(&scope)?;
        Ok(self.originals_below(&path)?.files)
    }

    /// The protection that keeps the original at `path`, of the document
    /// `id`, from being read. A PDF is loaded to find out, unless the document
    /// or its proposal was imported from these bytes.
    pub(super) fn protection_of(&self, path: &Path, id: &str) -> Result<Option<Protected>> {
        let ext = extension(path);
        if crate::document_source::is_office(&ext) {
            return Ok(office_protection(path)?.map(Protected::office));
        }
        if ext != "pdf" {
            return Ok(None);
        }
        let raw = crate::data::read_original(path)?;
        let sha = hash(&raw);
        for dir in [self.proposal_path(id)?, self.document(id)?] {
            let meta = dir.join("document.yml");
            if meta.is_file()
                && read(&meta, Some("document")).is_ok_and(|meta| meta["source"]["sha256"] == sha)
            {
                return Ok(None);
            }
        }
        Ok(crate::document_source::protection(&ext, &raw))
    }

    /// The originals among `originals` that are documents moved by hand, by
    /// the documents' IDs: an original no document or proposal has, holding
    /// the bytes that one document whose original is gone, and only that
    /// one, was imported from. Import leaves them for `documents move`,
    /// which keeps their records, reviews and the registry records citing
    /// them; imported, they would be documents of their own. An original of
    /// which the project holds another new copy is none, wherever that lies:
    /// which of the two was moved is not known.
    fn moved_originals(&self, originals: &[(PathBuf, String)]) -> Result<BTreeMap<String, String>> {
        let mut new = vec![];
        for original in originals {
            if !self.recorded(&original.1)? {
                new.push(original);
            }
        }
        if new.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut gone: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for id in self.missing(None)? {
            for area in ["documents", "changes"] {
                let meta = under(&self.arp, &format!("{area}/{id}/document.yml"))?;
                if meta.is_file() {
                    let sha = read(&meta, Some("document"))?["source"]["sha256"].clone();
                    gone.entry(string(&sha)?.to_owned())
                        .or_default()
                        .insert(id.clone());
                }
            }
        }
        if gone.is_empty() {
            return Ok(BTreeMap::new());
        }
        // Each document gone, by the hash of its original, with the new
        // originals holding its bytes, and the sizes of those originals.
        let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut sizes = BTreeSet::new();
        for (path, id) in &new {
            let sha = crate::data::hash_file(path, false)?;
            if gone.get(&sha).is_some_and(|ids| ids.len() == 1) {
                sizes.insert(fs::metadata(path)?.len());
                found.entry(sha).or_default().push(id.clone());
            }
        }
        if found.is_empty() {
            return Ok(BTreeMap::new());
        }
        let looked: HashSet<&str> = originals.iter().map(|(_, id)| id.as_str()).collect();
        let sources = crate::data::canonicalize(self.sources()?)?;
        for (path, id) in self.originals_below(&sources)?.files {
            if looked.contains(id.as_str())
                || !sizes.contains(&fs::metadata(&path)?.len())
                || self.recorded(&id)?
            {
                continue;
            }
            if let Some(copies) = found.get_mut(&crate::data::hash_file(&path, false)?) {
                copies.push(id);
            }
        }
        let mut moved = BTreeMap::new();
        for (sha, to) in found {
            if let ([to], Some(from)) = (&to[..], gone[&sha].first()) {
                moved.insert(from.clone(), to.clone());
            }
        }
        Ok(moved)
    }

    /// Whether a document or a proposal has the ID `id`, in the same letter case.
    pub(super) fn recorded(&self, id: &str) -> Result<bool> {
        let held = |record: String| Ok::<_, anyhow::Error>(self.original(&record)?.is_some());
        Ok(held(format!(".arp/documents/{id}/document.yml"))?
            || held(format!(".arp/changes/{id}/proposal.json"))?)
    }

    /// The command that makes the records of the document `from` those of the
    /// original at `to`, where it was moved by hand. A folder renamed only in
    /// letter case is moved whole, as its documents cannot part into both; what
    /// is renamed so below it is moved next.
    pub fn move_records(from: &str, to: &str) -> String {
        let (mut old, mut new) = (from, to);
        let folders =
            |id: &str| -> Vec<usize> { id.match_indices('/').map(|(at, _)| at).collect() };
        for (a, b) in folders(from).into_iter().zip(folders(to)) {
            if from[..a] != to[..b] {
                if from[..a].to_lowercase() == to[..b].to_lowercase()
                    && from[a..].to_lowercase() == to[b..].to_lowercase()
                {
                    (old, new) = (&from[..a], &to[..b]);
                }
                break;
            }
        }
        let options = "--actor <your-own-name> --reason <reason>";
        suggest("documents move", &[old, new], options)
    }

    /// The document the original at `path`, of the ID `id`, is, when it was
    /// moved by hand (see [`Self::moved_originals`]).
    fn moved_from(&self, path: &Path, id: &str) -> Result<Option<String>> {
        let moved = self.moved_originals(&[(path.to_owned(), id.to_owned())])?;
        Ok(moved.into_iter().next().map(|(from, _)| from))
    }

    /// Why the original of the ID `id`, which no document has, is not
    /// imported as it is, and the commands to run: the one that imports it
    /// when nothing keeps import from it.
    pub(super) fn import_step(
        &self,
        path: &Path,
        id: &str,
    ) -> Result<(Option<String>, Vec<String>)> {
        let shown = self.source_path(id)?;
        let format = extension(path);
        let refused = |reason: String, next: Vec<String>| Ok((Some(reason), next));
        if let Err(error) = usable_name(id).and_then(|()| self.ensure_included(id)) {
            return refused(reason(&error), vec![]);
        }
        if let Some(from) = self.moved_from(path, id)? {
            return refused(
                format!(
                    "it is the original of the document {from}, moved by hand: documents move takes the document to it"
                ),
                vec![Self::move_records(&from, id)],
            );
        }
        if let Some(replacement) = crate::document_source::binary_office_replacement(&format) {
            if self.binary_originals()? == BinaryOriginals::Skip {
                return refused(
                    format!(
                        "it is in a binary Office format, which import does not read: ask the user whether it may be converted to {replacement}"
                    ),
                    vec![suggest(
                        "documents convert",
                        &[&shown],
                        "--approved-by <the-user-who-approved>",
                    )],
                );
            }
        } else if !crate::document_source::input_formats().contains(&format.as_str()) {
            return refused("import does not read its format".into(), vec![]);
        } else if let Some(protected) = self.protection_of(path, id)?
            && (!protected.removable || self.protected_originals()? == ProtectedOriginals::Skip)
        {
            let options = match removal(&protected) {
                "manual" => None,
                "password" => Some("--approved-by <the-user-who-approved> --password-stdin"),
                _ => Some("--approved-by <the-user-who-approved>"),
            };
            let next = options.map(|options| suggest("documents unprotect", &[&shown], options));
            return refused(protected.to_string(), next.into_iter().collect());
        } else if crate::text_conversion::is_text(&format) {
            let raw = crate::data::read_original(path)?;
            if let Err(error) = crate::document_source::text(&raw) {
                // UTF-16 without a byte order mark is converted only when named.
                let options = match raw.contains(&0)
                    && !raw.starts_with(b"\xFF\xFE")
                    && !raw.starts_with(b"\xFE\xFF")
                {
                    true => {
                        "--approved-by <the-user-who-approved> --encoding <utf-16le-or-utf-16be>"
                    }
                    false => "--approved-by <the-user-who-approved>",
                };
                let next = suggest("documents convert", &[&shown], options);
                return refused(reason(&error), vec![next]);
            }
        }
        Ok((
            None,
            vec![suggest("documents import", &[&shown], "--adopt")],
        ))
    }

    /// The folder of the proposal of `id`, whether or not it is there.
    fn proposal_path(&self, id: &str) -> Result<PathBuf> {
        self.entry("changes", id)
    }

    /// Imports an original unless its proposal or adopted document already
    /// has its hash. A proposal holding work is not replaced (see
    /// [`Self::ensure_replaceable`]).
    ///
    /// An encrypted Office original fails as [`Protected`] without
    /// `unprotection`, as a protected PDF always does. With it the original
    /// is saved over without its encryption first; the result then records
    /// the protection removed under `unprotected`, as it does `removed`, the
    /// record of what [`Self::make_readable`] removed before.
    fn import_changed(
        &self,
        path: &Path,
        id: &str,
        force: bool,
        unprotection: Option<&Unprotection>,
        removed: Option<Value>,
    ) -> Result<Change> {
        // Records an earlier version of ARP wrote are not read: with --force the
        // document is made anew from the original, without them. Only --force
        // reads every record to find out.
        let earlier = if force {
            self.unreadable_records(id)?
        } else {
            None
        };
        let raw = crate::data::read_original(path)?;
        let protection = Some(extension(path))
            .filter(|ext| crate::document_source::is_office(ext))
            .and_then(|_| encryption::protection(&raw));
        let (raw, unprotected) = match protection {
            Some(protection) => {
                let Some(unprotection) = unprotection else {
                    return Err(Protected::office(protection).into());
                };
                // Refused before the original is written over.
                if earlier.is_none() {
                    self.ensure_replaceable(id, Some((&raw, force)))?;
                }
                let (plain, record) = self.remove_protection(
                    path,
                    &raw,
                    protection,
                    unprotection,
                    &mut Office::default(),
                )?;
                (plain, Some(record))
            }
            None => (raw, removed),
        };
        let sha = hash(&raw);
        let proposal = self.proposal_path(id)?.join("document.yml");
        let adopted = self.document(id)?.join("document.yml");
        let recorded = if proposal.is_file() {
            proposal
        } else {
            adopted
        };
        if !force
            && unprotected.is_none()
            && recorded.is_file()
            && read(&recorded, Some("document"))?["source"]["sha256"] == sha
            && !self.outdated_proposal(id)?
        {
            self.restore_extraction(path, id, raw)?;
            return Ok(Change::Unchanged);
        }
        if earlier.is_none() {
            self.ensure_replaceable(id, Some((&raw, force)))?;
        }
        let matching = match force {
            true => Matching::Chosen,
            false => Matching::Known,
        };
        let Some(record) = unprotected else {
            let imported =
                self.import_original_with_bytes(path, id, Some(raw), earlier, matching)?;
            if imported.as_adopted {
                self.discard_folder(&self.proposal_path(id)?, "discard the proposal")?;
                return Ok(Change::AsAdopted);
            }
            return Ok(Change::Proposed(imported.result));
        };
        let mut result = self
            .import_original_with_bytes(path, id, Some(raw), earlier, matching)
            .map_err(|error| {
                crate::data::told_first(
                    error,
                    "the encryption was removed from the original, but its import failed",
                )
            })?
            .result;
        result["unprotected"] = record;
        Ok(Change::Proposed(result))
    }

    /// Whether the proposal of `id` is as import made it of a document edited
    /// since, which adopt refuses: importing the original makes it anew.
    fn outdated_proposal(&self, id: &str) -> Result<bool> {
        let plan = self.proposal_path(id)?.join("proposal.json");
        Ok(plan.is_file()
            && !self.is_base(id, &read(&plan, Some("proposal"))?)?
            && self.work_of_proposal(id)?.is_none())
    }

    /// Puts back the stored extractions the document and the proposal of `id`
    /// name when they are gone, extracting the original at `path` again,
    /// whose bytes `raw` are those they were made from. Nothing is read while
    /// they are there.
    fn restore_extraction(&self, path: &Path, id: &str, raw: Vec<u8>) -> Result<()> {
        let sha = json!(hash(&raw));
        let mut gone = vec![];
        for dir in [self.document(id)?, self.proposal_path(id)?] {
            let record = dir.join("document.yml");
            if record.is_file()
                && !crate::extraction::named_by(&dir)?.0.is_file()
                && read(&record, Some("document"))?["source"]["sha256"] == sha
            {
                gone.push(dir);
            }
        }
        if gone.is_empty() {
            return Ok(());
        }
        let stage = Stage::new_in(&under(&self.arp, "work")?, &self.arp)?;
        self.extract(path, id, Some(raw), stage.path())?;
        for dir in gone {
            ensure!(
                crate::extraction::named_by(&dir)?.0.is_file(),
                "the stored extraction that {} names is gone, and this version of ARP extracts the original otherwise than the one that made it: put .arp/extractions back from Git or a copy, or import the original again with `{}`, which makes the document anew",
                dir.display(),
                suggest(
                    "documents import",
                    &[&self.source_path(id)?],
                    "--force --adopt"
                )
            );
        }
        Ok(())
    }

    /// Fails when the proposal of `id` holds work an extraction of its
    /// original in its place would lose: edits, a structure interpretation or
    /// the record of who formed it. `import` gives the bytes of the original
    /// and whether --force is given, when an import is what would replace it.
    pub(super) fn ensure_replaceable(&self, id: &str, import: Option<(&[u8], bool)>) -> Result<()> {
        let Some(work) = self.work_of_proposal(id)? else {
            return Ok(());
        };
        let meta = read(
            &self.proposal_path(id)?.join("document.yml"),
            Some("document"),
        )?;
        let same = import.is_some_and(|(raw, _)| meta["source"]["sha256"] == hash(raw));
        let keep = match same {
            true => "record and adopt it",
            false => "put back the original it was made from, then record and adopt it",
        };
        let discard = vec![suggest("documents discard", &[id], "")];
        let mut next = match work {
            versions::ASSETS => discard,
            _ => self.shown_before(id, discard)?,
        };
        if let Some((_, force)) = import {
            next.push(suggest(
                "documents import",
                &[&self.source_path(id)?],
                if force { "--force --adopt" } else { "--adopt" },
            ));
        }
        let message = match work {
            versions::ASSETS => format!(
                "the proposal of {id} has files put into .arp/changes/{id}/assets that no operation shows ({}), which extracting the original again would delete: nothing was changed. Move the files elsewhere and run the command again; to give them up, which the user is asked first, discard the proposal and run the command again",
                self.strays_named(&self.proposal_path(id)?)?
                    .unwrap_or_default()
            ),
            _ => format!(
                "the proposal of {id} holds work not adopted ({work}), which extracting the original again would replace: nothing was changed. documents diff shows it. Ask the user whether it is still wanted: to keep it, {keep}; to give it up, discard it and run the command again{}",
                self.strays_discarded(id)?
            ),
        };
        Err(Rejection(json!({"code":"proposal_formed","message":message,
            "work":work,"next_actions":next}))
        .into())
    }

    /// Why the records of the adopted document or the proposal of `id` cannot
    /// be read by this version, when they cannot: an earlier version wrote them.
    fn unreadable_records(&self, id: &str) -> Result<Option<String>> {
        for dir in [self.document(id)?, self.proposal_path(id)?] {
            if !dir.join("document.yml").is_file() {
                continue;
            }
            let readable = || -> Result<()> {
                read(&dir.join("document.yml"), Some("document"))?;
                read(&dir.join("layout.yml"), Some("document-layout"))?;
                read_mappings(&dir.join("mappings.yml"))?;
                crate::extraction::read_record(&dir)?;
                if dir.join("content").is_dir() {
                    for page in fs::read_dir(dir.join("content"))? {
                        read(&page?.path(), Some("content"))?;
                    }
                }
                Ok(())
            };
            if let Err(error) = readable() {
                return Ok(Some(reason(&error)));
            }
        }
        Ok(None)
    }

    /// Removes the encryption of the original at `path`, whose bytes are `raw`,
    /// and saves the decrypted package over it. Returns the package and the
    /// record of the protection removed.
    fn remove_protection(
        &self,
        path: &Path,
        raw: &[u8],
        protection: Protection,
        unprotection: &Unprotection,
        office: &mut Office,
    ) -> Result<(Vec<u8>, Value)> {
        let (plain, mut record) = match protection {
            Protection::Password => (
                encryption::decrypt(raw, &unprotection.passwords)?,
                json!({}),
            ),
            Protection::RightsManagement => {
                let stage = Stage::new_in(&under(&self.arp, "work")?, &self.arp)?;
                let unprotected = (unprotection.rights_management)(office, path, stage.path())?;
                (unprotected.bytes, json!({"removed":unprotected.removed}))
            }
        };
        record["protection"] = json!(protection.name());
        // Only a package ARP opens replaces the original.
        if let Err(error) = crate::document_source::office_package(&plain) {
            bail!("the decrypted original is not an Open XML package: {error:#}");
        }
        ensure!(
            crate::data::read_original(path)? == raw,
            "source changed while its encryption was removed"
        );
        replace(path, &plain)?;
        Ok((plain, record))
    }

    /// Discard one pending proposal without changing its adopted document or original.
    pub fn discard(&self, id: &str) -> Result<Value> {
        let proposal = self.proposal_to(id, "discard")?;
        self.discard_folder(&proposal, "discard the proposal")?;
        self.tidy_after_proposal(&proposal, id)?;
        self.drop_outdated_structure_view(id)?;
        Ok(json!({"state":"discarded","document_id":id}))
    }

    /// Removes the empty folders and the views the `proposal` of `id` left.
    fn tidy_after_proposal(&self, proposal: &Path, id: &str) -> Result<()> {
        remove_empty_directories(proposal.parent().unwrap(), &self.arp);
        self.remove_views(id, false)
    }

    /// Import one original as the proposal for its document ID, replacing an earlier
    /// proposal of the same document.
    pub fn import(&self, source: &Path) -> Result<Value> {
        self.import_with_force(source, false)
    }

    pub fn import_with_force(&self, source: &Path, force: bool) -> Result<Value> {
        self.import_with(source, force, &Unprotection::default())
    }

    /// Imports one original as `import_with_force` does. Its encryption is
    /// removed with `unprotection` when the project lets import remove it;
    /// otherwise a protected original is refused. A binary Office original
    /// is converted to Open XML first when the project lets import convert
    /// it, and the result then records the conversion under `converted`;
    /// otherwise it is refused. So is the original of a document moved by
    /// hand, which `documents move` takes the document to.
    pub fn import_with(
        &self,
        source: &Path,
        force: bool,
        unprotection: &Unprotection,
    ) -> Result<Value> {
        let (source, id) = self.resolve(source)?;
        ensure!(source.is_file(), "import a file or use a folder: {id}");
        usable_name(&id)?;
        self.ensure_included(&id)?;
        if let Some(from) = self.moved_from(&source, &id)? {
            return Err(Rejection(json!({"code":"original_moved","message":format!(
                "{id} holds what the document {from} was imported from, whose original is gone: it was moved by hand. Take the document to it with documents move, which keeps its edits, its reviews and what cites it; imported, {id} would be another document without them. If the user wants that, remove {from} first (documents remove)"),
                "moved":[{"from":from,"to":id}],
                "next_actions":[Self::move_records(&from, &id)]}))
            .into());
        }
        let unprotection = self.unprotection_at_import(unprotection)?;
        let convert = self.binary_originals()? == BinaryOriginals::Convert;
        let (_, readable) = self
            .make_readable(vec![(source, id)], convert, unprotection)
            .remove(0);
        let Readable {
            path: source,
            id,
            converted,
            unprotected,
        } = readable?;
        let imported =
            contained(|| self.import_changed(&source, &id, force, unprotection, unprotected))
                .and_then(|change| self.settled(&id, change));
        let imported = match converted {
            Some(_) => imported.map_err(|error| {
                crate::data::told_first(error, "the original was converted, but its import failed")
            })?,
            // What refuses what the original holds does not name it.
            None => imported.map_err(|error| {
                let named = error.is::<Protected>() || reason(&error).contains(&id);
                match self.source_path(&id) {
                    Ok(path) if !named => crate::data::told_first(error, &path),
                    _ => error,
                }
            })?,
        };
        let mut result = match imported {
            Some(result) => result,
            None => {
                json!({"document_id":id,"state":"unchanged","pending_proposal":self.proposal_path(&id)?.exists()})
            }
        };
        // The original is imported: folders that cannot be read keep the
        // reply from naming other versions, not from telling of it.
        if let Ok(Some(candidate)) = self.versions_of(&id) {
            result["version_candidates"] = json!([candidate]);
            result["detail"] = json!(versions::CANDIDATES_DETAIL);
        }
        if let Some(history) = self.version_histories(&[id], 1)? {
            result["version_history"] = history;
        }
        if let Some(record) = converted {
            result["converted"] = record;
        }
        Ok(result)
    }

    /// Imports `source`, which `apply` wrote, as the proposal of `id`, as one
    /// of the `changes` of that apply. `carry` moves the document's
    /// interpretation onto it; without it, the interpretation moves along the
    /// rows and columns aligned between the adopted version and this one.
    pub(super) fn import_applied(
        &self,
        changes: &mut Transaction,
        source: &Path,
        id: &str,
        carry: Option<&Carry>,
    ) -> Result<Value> {
        Ok(self
            .import_original_as(
                changes,
                false,
                source,
                id,
                carry,
                None,
                None,
                Matching::Known,
            )?
            .result)
    }

    /// Imports `source`, whose bytes are `raw` when read already, as the
    /// proposal of `id`, its rows and columns found by `matching`. `earlier`
    /// says why the records of the document are not read, when an earlier
    /// version wrote them: the document is then made anew.
    fn import_original_with_bytes(
        &self,
        source: &Path,
        id: &str,
        raw: Option<Vec<u8>>,
        earlier: Option<String>,
        matching: Matching,
    ) -> Result<Imported> {
        Transaction::run(&self.arp, |changes| {
            self.import_original_as(changes, true, source, id, None, raw, earlier, matching)
        })
    }

    /// Imports the original `source`, a later version of the one the
    /// document `id` was adopted from, as its proposal: the rows and columns
    /// of an Excel original are those of the version before that aligning
    /// the values of the two finds, where an original edited outside ARP is
    /// taken only when its grid is the same. It is one of the `changes` that
    /// make it so.
    pub(super) fn import_version(
        &self,
        changes: &mut Transaction,
        source: &Path,
        id: &str,
    ) -> Result<Value> {
        Ok(self
            .import_original_as(
                changes,
                false,
                source,
                id,
                None,
                None,
                None,
                Matching::Version,
            )?
            .result)
    }

    /// Extracts the original `source` of the document `id`, whose bytes are
    /// `raw` when read already, and puts the extraction among those of the
    /// project, written in the folder `stage` first.
    fn extract(
        &self,
        source: &Path,
        id: &str,
        raw: Option<Vec<u8>>,
        stage: &Path,
    ) -> Result<Extracted> {
        let ext = extension(source);
        if let Some(replacement) = crate::document_source::binary_office_replacement(&ext) {
            bail!(
                ".{ext} is a binary Office format, which import does not read unless binary_originals of .arp/config.yml is convert; save it in Office as {replacement} and import that copy, or with the user's approval convert it with documents convert --approved-by, then import"
            );
        }
        let formats = crate::document_source::input_formats();
        ensure!(
            formats.contains(&ext.as_str()),
            "import supports {}",
            formats
                .iter()
                .map(|f| format!(".{f}"))
                .collect::<Vec<_>>()
                .join("/")
        );
        let source_path = self.source_path(id)?;
        ensure!(
            self.original(&source_path)?.as_deref() == Some(source),
            "original does not match document ID {id}"
        );
        if crate::document_source::is_text_original(&ext) {
            let size = match &raw {
                Some(raw) => raw.len() as u64,
                None => fs::metadata(source)?.len(),
            };
            self.text_original_limit()?.ensure_within(id, size)?;
        }
        let book = match raw {
            Some(raw) => Source::from_bytes(source, raw)?,
            None => Source::open(source)?,
        };
        let info = json!({"path":source_path,"sha256":hash(book.raw())});
        let images = book.image_assets(&self.asset_limits()?)?;
        let mut note = book.note();
        note.push_str(&images.note);
        let mut assets = BTreeMap::new();
        if let Source::Excel(workbook) = &book {
            for sheet in &workbook.sheets {
                for drawing in array(&sheet["drawings"])? {
                    if let Some(part) = drawing["image"]["part"].as_str() {
                        assets.insert(
                            string(&drawing["image"]["asset"])?.to_owned(),
                            workbook.parts[part].clone(),
                        );
                    }
                }
            }
        }
        assets.extend(images.files);
        let engine = crate::ocr::Engine::of(&read(
            &under(&self.root, ".arp/config.yml")?,
            Some("project-config"),
        )?)?;
        let kept = under(&self.arp, "cache/ocr")?;
        crate::ocr::ahead(&assets, engine, &kept);
        // What the document writes, for the words of its pictures to be
        // read by: a picture labels what the text about it names.
        let known = if assets.is_empty() {
            crate::ocr::Known::default()
        } else {
            crate::ocr::Known::of(
                crate::ocr::known_text(&book.sheets()),
                &crate::project::ocr_words(&self.root)?,
            )
        };
        // The pictures beside one another: a scanned document is a picture a
        // page, and reading them is most of its import.
        let pictures: Vec<_> = assets.iter().collect();
        let asset_info = crate::data::in_turn(
            &pictures,
            |_| false,
            |(name, bytes)| {
                let (ocr, picture) = crate::ocr::read_in(name, bytes, &known, engine, Some(&kept));
                let mut info = json!({"path":name,"sha256":hash(bytes),"ocr":ocr});
                if let Some(picture) = picture {
                    info["picture"] = picture;
                }
                if let Some(pages) = images.pages.get(*name) {
                    info["pages"] = json!(pages);
                }
                info
            },
        );
        let mut extraction = json!({"schema_version":crate::extraction::SCHEMA_VERSION,"document_id":id,"source":&info,"parser":format!("arp4-rust/{};{};ocr=auto-images",env!("CARGO_PKG_VERSION"),book.parser()),"findings":[{"level":"warning","code":"R001","message":&note}],"assets":asset_info});
        if matches!(&book, Source::Excel(workbook) if workbook.date1904) {
            extraction["date1904"] = json!(true);
        }
        let field_codes = book.word_field_codes()?;
        if !field_codes.is_empty() {
            extraction["field_codes"] = json!(field_codes);
        }
        let print_settings = book.print_settings()?;
        if !print_settings.is_empty() {
            extraction["print_settings"] = json!(print_settings);
        }
        let chart_parts = book.chart_parts()?;
        if !chart_parts.is_empty() {
            extraction["chart_parts"] = json!(chart_parts);
        }
        let layouts = book.slide_layouts();
        if !layouts.is_empty() {
            extraction["slide_layouts"] = json!(layouts);
        }
        let opaque_parts = book.opaque_parts();
        if !opaque_parts.is_empty() {
            extraction["opaque_parts"] = json!(opaque_parts);
        }
        // The parsed original is not needed past its sheets; only its bytes
        // are compared again at the end.
        let (sheets, raw) = book.into_extraction()?;
        let extraction = Extraction {
            fields: extraction,
            sheets,
        };
        // Encoded once, in the stored form: the record is these bytes and its
        // key is their hash. Written as they are encoded, as they are as large
        // as the extraction, several times it for a text document, and
        // nothing reads them again. They are kept once for every document of
        // an original with this content: put under their hash among the
        // extractions of the project, where one already there is left as it
        // is. Should the import fail from here on, the file no document
        // names is removed with the others when the command ends.
        let staged = stage.join("extraction.json");
        let extraction_hash = crate::extraction::write_stored(&extraction, &staged)?;
        crate::extraction::share(
            &staged,
            &under(&self.arp, crate::extraction::STORE)?,
            &extraction_hash,
        )?;
        Ok(Extracted {
            extraction,
            hash: extraction_hash,
            info,
            note,
            assets,
            raw,
        })
    }

    /// [`Self::import_original_with_bytes`] as one of the `changes`, or the
    /// `last` of them, or with `carry` as [`Self::import_applied`] says.
    #[allow(clippy::too_many_arguments)]
    fn import_original_as(
        &self,
        changes: &mut Transaction,
        last: bool,
        source: &Path,
        id: &str,
        carry: Option<&Carry>,
        raw: Option<Vec<u8>>,
        earlier: Option<String>,
        matching: Matching,
    ) -> Result<Imported> {
        document_id(id)?;
        let current = self.document(id)?;
        let destination = self.entry("changes", id)?;
        let Extracted {
            extraction,
            hash: extraction_hash,
            info,
            note,
            assets,
            raw,
        } = self.extract(source, id, raw, &changes.folder()?)?;
        let sha = string(&info["sha256"])?;
        let source_path = string(&info["path"])?;
        let ready = changes.folder()?;
        // The rows and columns as aligning the values of the original with
        // those of the document in `dir` finds them; the IDs of the
        // operations are of this version alone.
        let by_values = |dir: &Path| -> Result<Layout> {
            let before = crate::extraction::read_record(dir)?;
            let mut operations = crate::document_structure::align_operations(&before, &extraction)?;
            for operation in &mut operations {
                operation.id = format!("v{}-{}", &sha[..8], operation.id);
            }
            let aligned = identity::Correspondence::Aligned(&operations);
            identity::reimport(dir, &extraction, aligned)
        };
        let mut alignment = Value::Null;
        let mut layout = if identity::is_excel(&extraction) && earlier.is_none() {
            let identity_base = if carry.is_none()
                && destination.join("document.yml").is_file()
                && read(&destination.join("document.yml"), Some("document"))?["source"]["sha256"]
                    == sha
                && current.join("document.yml").is_file()
                && read(&current.join("document.yml"), Some("document"))?["source"]["sha256"] != sha
            {
                &destination
            } else {
                &current
            };
            let known = match (carry, matching) {
                (Some(_), _) => Some(identity::Correspondence::Applied),
                (None, Matching::Version) => None,
                (None, _) => Some(identity::Correspondence::Same),
            };
            let known = known
                .map(|known| identity::reimport(identity_base, &extraction, known))
                .transpose();
            let known = match known {
                Ok(known) => known,
                Err(error) => {
                    let Some(ambiguous) = error.downcast_ref::<identity::Ambiguous>() else {
                        return Err(match self.original_is_export(id, sha)? {
                            true => identity::exported_already(error),
                            false => error,
                        });
                    };
                    if matching == Matching::Known {
                        let mut work = self.work_of_adopted(id)?;
                        // Files beside its pictures are on no row or column.
                        work.retain(|work| *work != versions::ASSETS);
                        if !work.is_empty() {
                            return Err(ambiguous.refusal(id, source_path, &work));
                        }
                    }
                    None
                }
            };
            let mut layout = match known {
                Some(layout) => layout,
                None => match by_values(identity_base) {
                    Ok(layout) => {
                        alignment = json!({"state":"aligned"});
                        layout
                    }
                    // The rows and columns are named by where they are, as
                    // those of an original first imported.
                    Err(error) => {
                        alignment = json!({"state":"not_aligned","reason":reason(&error)});
                        identity::initial(&extraction)?
                    }
                },
            };
            // The element metadata of the version before is let go: classify
            // gives the groups and the pages encoded below give the metadata
            // again, and it has an entry per cell.
            for sheet in layout.sheets.values_mut() {
                sheet.metadata = vec![];
            }
            layout
        } else {
            identity::initial(&extraction)?
        };
        let same_extraction = earlier.is_none()
            && current.join("document.yml").exists()
            && read(&current.join("document.yml"), Some("document"))?["extraction"]
                == extraction_hash;
        let previous = if earlier.is_none() && current.join("mappings.yml").exists() {
            let previous = read_mappings(&current.join("mappings.yml"))?;
            // A journal recording nothing is not stored.
            let journal = previous["interpretation"].clone();
            if journal.is_null() {
                None
            } else {
                crate::document_structure::validate_corrections(&journal)?;
                Some(journal)
            }
        } else {
            None
        };
        // The interpretation of the version before is carried onto this one
        // with the operations apply wrote or, for an original edited outside
        // ARP, those aligning the two versions. An original saved again with
        // the same content aligns with no operation: its interpretation is
        // carried to it as to one apply wrote with no cell changed, rather
        // than left naming the original it was made for. When carrying fails,
        // the corrections are kept as recorded and replay matches them by
        // address.
        let aligned = match (carry, &previous) {
            (None, Some(journal))
                if (!same_extraction && interpreted(journal))
                    || (same_extraction
                        && !records_nothing(journal)
                        && journal["source_sha256"] != info["sha256"]) =>
            {
                Some(self.aligned(&current, journal, &extraction))
            }
            _ => None,
        };
        // A journal holding nothing is made again for this version, so it does
        // not keep naming the original and extraction it was first made for.
        let interpretation = match previous {
            Some(journal) if !records_nothing(&journal) => journal,
            _ => crate::document_structure::empty_corrections(&extraction, &extraction_hash),
        };
        let attempt = match (carry, &aligned) {
            (Some(carry), _) => Some(Ok(carry)),
            (None, Some(aligned)) => Some(aligned.as_ref()),
            (None, None) => None,
        };
        // The journal names cells by the row and column identities of this
        // version.
        let axes = identity::axes(&layout)?;
        let of_a_reader = decided(&interpretation);
        let (interpretation, carried) = match attempt {
            Some(Ok(carry)) => match crate::document_structure::carry_corrections(
                &self.root,
                &carry.structure,
                &carry.extraction,
                &extraction,
                &carry.operations,
                carry.carrier,
                &axes,
            ) {
                Ok((mut journal, mut record)) => {
                    // An accepted review that was not of the interpretation as
                    // it is read now is lost here, not one never made.
                    if record["review"] == "not_reviewed"
                        && interpretation["review"]["status"] == "accepted"
                    {
                        for carried in [&mut journal["carried"], &mut record] {
                            carried["review"] = json!("pending");
                            carried["reasons"].as_array_mut().context("reasons")?.push(json!(
                                "the review recorded was not of the interpretation as it is read now; review it again"
                            ));
                        }
                    }
                    if !of_a_reader {
                        journal["carried"]["as_inferred"] = json!(true);
                    }
                    (journal, record)
                }
                Err(error) => (interpretation, not_carried(carry.carrier, &error)),
            },
            Some(Err(error)) => (interpretation, not_carried(Carrier::Alignment, error)),
            None => (interpretation, Value::Null),
        };
        let mut classified = {
            let (structure, _) = crate::document_structure::replay_verified_corrections(
                &self.root,
                &interpretation,
                &extraction,
                &extraction_hash,
                &axes,
            )?;
            let classified = elements::classify(&mut layout, &extraction, &structure.elements)?;
            elements::geometry(&mut layout, &extraction, &[])?;
            visual_elements::read(&mut layout, &extraction, &interpretation)?;
            classified
        };
        // The hash the fingerprint takes of each file of the proposal, by its
        // name in it, taken of the bytes written: a file read back just after
        // it is written is slow to open on Windows.
        let mut written = BTreeMap::new();
        // The encoding of the extraction escapes every control character: it
        // holds no CR, and its hash as a text is the hash of its bytes.
        written.insert("extraction.json".to_owned(), extraction_hash.clone());
        // A picture left in the original is named and hashed as the others.
        for (name, bytes) in &assets {
            let path = ready.join("assets").join(name);
            if crate::asset_files::kept(name) {
                fs::create_dir_all(ready.join("assets"))?;
                fs::write(&path, bytes)?;
            }
            written.insert(
                format!("assets/{name}"),
                crate::data::hash_normalized(bytes, hashed_as_text(&path))?,
            );
        }
        // Records of an earlier version may not tell which files are strays.
        let base = match self.base_of(&current) {
            Err(_) if earlier.is_some() => self.fingerprint(&current)?,
            base => base?,
        };
        let document = ready.join("document.yml");
        let bytes = serialized(
            &document,
            &json!({"schema_version":"1","document_id":id,"source":info,"extraction":extraction_hash}),
        )?;
        replace(&document, &bytes)?;
        written.insert(
            "document.yml".to_owned(),
            crate::data::hash_normalized(&bytes, true)?,
        );
        // The pages beside one another, each with its own sheet of the layout.
        let note = json!(note);
        let mut pages = vec![];
        for (i, sheet) in extraction.sheets.iter().enumerate() {
            let page = format!("sheet-{}", i + 1);
            let part = layout.part(&page)?;
            let groups = classified.remove(&page);
            pages.push((sheet, page, part, groups));
        }
        let content = ready.join("content");
        let write_page = |(sheet, page, mut layout, groups): (&Sheet, String, Layout, _)| {
            let grid = initial_grid(sheet, &page, &note, &layout)?;
            debug_assert_eq!(
                grid,
                identity::stored_grid(
                    elements::GridPage::from_value(initial_page(sheet, &page, &note)?)?,
                    &layout
                )?,
                "the grid import makes of {page} is the one of its initial page"
            );
            let body = elements::encode_grid(grid, &mut layout, groups)?;
            let name = excel::filename(string(&sheet["name"])?);
            let hash = elements::write_page(&content.join(&name), &body, &layout)?;
            Ok::<_, anyhow::Error>((name, hash, layout))
        };
        let size = |(sheet, ..): &(&Sheet, _, _, _)| sheet.cells.len();
        for page in crate::data::shared_out(pages, size, write_page) {
            let (name, hash, part) = page?;
            layout.rejoin(part);
            written.insert(format!("content/{name}"), hash);
        }
        let bytes = identity::stored(layout, &extraction)?;
        replace(&ready.join("layout.yml"), &bytes)?;
        written.insert(
            "layout.yml".to_owned(),
            crate::data::hash_normalized(&bytes, true)?,
        );
        // The per-cell entries follow from the extraction; inspection derives them.
        let mappings_path = ready.join("mappings.yml");
        let bytes = stored_mappings(
            &mappings_path,
            &json!({"schema_version":"1","interpretation":interpretation}),
        )?;
        replace(&mappings_path, &bytes)?;
        written.insert(
            "mappings.yml".to_owned(),
            crate::data::hash_normalized(&bytes, true)?,
        );
        // The content as extracted, which an adopt of the proposal nobody
        // changed takes as it is, with no record.
        let extracted = fingerprint_of(
            &written
                .into_iter()
                .map(|(name, hash)| (name, json!(hash)))
                .collect(),
        );
        debug_assert_eq!(
            Some(&extracted),
            self.fingerprint(&ready)?.as_ref(),
            "the files of the proposal are hashed as written as they are read back"
        );
        let as_adopted = base.as_ref() == Some(&extracted);
        write(
            &ready.join("proposal.json"),
            &json!({"schema_version":"1","document_id":id,"base":base,"extracted":extracted}),
        )?;
        let names: Vec<_> = files(&ready)?
            .into_keys()
            .chain(LATER_RECORDS.map(String::from))
            .collect();
        self.check_record_paths(id, names.iter().map(String::as_str), Some(source))?;
        ensure!(
            crate::data::read_original(source)? == raw,
            "source changed during import"
        );
        // Not inspected again here: record inspects the proposal before it can be adopted.
        let mut moves = vec![];
        if destination.exists() {
            moves.push((
                destination.clone(),
                changes.place(),
                "set the earlier proposal aside",
            ));
        }
        moves.push((ready, destination.clone(), "put the new proposal in place"));
        if last {
            changes.last_moves(&moves)?;
        } else {
            changes.moves(&moves)?;
        }
        let mut result = json!({"document_id":id,"proposal":destination});
        // What the note tells of this original: the text its format fixes
        // is the same for every original of the format.
        let base = crate::document_source::base_note(&extension(source));
        let findings: Vec<Value> = array(&extraction["findings"])?
            .iter()
            .filter_map(|finding| {
                let message = finding["message"].as_str()?;
                let message = message.strip_prefix(base).unwrap_or(message);
                (!message.is_empty()).then(|| {
                    let mut finding = finding.clone();
                    finding["message"] = json!(message);
                    finding
                })
            })
            .collect();
        if !findings.is_empty() {
            result["findings"] = json!(findings);
        }
        if !carried.is_null() {
            result["structure"] = carried;
        }
        if !alignment.is_null() {
            result["alignment"] = alignment;
        }
        if let Some(reason) = earlier {
            result["discarded_records"] = json!(reason);
        }
        Ok(Imported { result, as_adopted })
    }
}

/// What import reads of an original, kept among the extractions.
struct Extracted {
    extraction: Extraction,
    /// The hash its stored form is kept under.
    hash: String,
    /// The path and hash of the original.
    info: Value,
    note: String,
    /// The pictures of the original by name.
    assets: BTreeMap<String, Vec<u8>>,
    /// The bytes of the original.
    raw: Vec<u8>,
}

/// What import made of an original: the `result` telling of its proposal,
/// and whether the proposal holds what the adopted document holds
/// (`as_adopted`), so there is nothing to record or adopt.
struct Imported {
    result: Value,
    as_adopted: bool,
}

/// The grid page of `page` that import makes of the extraction `sheet`: its
/// values, formulas, shape texts and fonts, with the extraction's `note`.
pub(super) fn initial_page(sheet: &Sheet, page: &str, note: &Value) -> Result<Value> {
    let mut rows = json!({});
    let mut formulas = json!({});
    let mut fonts = json!({});
    let mut table = elements::Fonts::default();
    for c in &sheet.cells {
        let address = c.address();
        let (_, row) = excel::coordinate(address)?;
        let column = address.trim_end_matches(|c: char| c.is_ascii_digit());
        rows[&format!("r{row}")][column] = c.value().to_json();
        let font = crate::extraction::font(sheet, c)?;
        if c.kind() == CellKind::Formula {
            let f = c.id();
            let formula = c.formula().context("formula cell without formula")?;
            formulas[f]["formula"] = json!(format!("={formula}"));
            if !font.is_null() {
                fonts["formulas"][f]["formula"] = table.add(font);
            }
        } else if !font.is_null() {
            fonts["table-1"][&format!("r{row}")][column] = table.add(font);
        }
    }
    let mut shapes = json!({});
    for (key, drawing) in shape_texts(&sheet.fields)? {
        shapes[&key]["text"] = drawing["text"].clone();
        if let Some(font) = drawing.get("font") {
            fonts["shapes"][&key]["text"] = table.add(font);
        }
    }
    let mut blocks = json!({"extraction-notes":{"title":"未抽出・注意事項","text":note}});
    for (block, title, body) in [
        ("table-1", "本文", rows),
        ("formulas", "数式原文", formulas),
        ("shapes", "図形の文字", shapes),
    ] {
        if body.as_object().is_some_and(|o| !o.is_empty()) {
            // Moved in: `json!` would copy the values of every cell.
            blocks[block] = json!({"title":title});
            blocks[block]["rows"] = body;
        }
    }
    let mut page =
        json!({"schema_version":identity::GRID_VERSION,"page_id":page,"title":sheet["name"]});
    page["blocks"] = blocks;
    page["fonts"] = fonts;
    page[elements::FONT_TABLE] = Value::Array(table.list);
    Ok(page)
}

/// [`initial_page`] as [`identity::grid`] places it in `layout` for
/// [`elements::encode_grid`], made without the page as JSON, which held an
/// object for each row of values and of fonts.
pub(super) fn initial_grid(
    sheet: &Sheet,
    page: &str,
    note: &Value,
    layout: &Layout,
) -> Result<elements::GridPage> {
    let places = identity::grid_places(layout, page, &sheet["name"])?;
    let name = places.sheet["name"].as_str().unwrap_or("sheet");
    // Formula caches are extraction metadata, not editable body values.
    let formula_cells: HashSet<(&str, &str)> = places.sheet["formulas"]
        .as_object()
        .context("layout formulas missing")?
        .values()
        .map(|target| Ok((string(&target["row"])?, string(&target["column"])?)))
        .collect::<Result<_>>()?;
    let (body, formulas, shapes): (elements::Name, elements::Name, elements::Name) =
        ("table-1".into(), "formulas".into(), "shapes".into());
    let (formula_column, text_column): (elements::Name, elements::Name) =
        ("formula".into(), "text".into());
    let mut table = elements::Fonts::default();
    let mut font = |font: &Value| (!font.is_null()).then(|| table.add_index(font));
    let (mut values, mut formula_values) = (vec![], vec![]);
    for c in &sheet.cells {
        let address = c.address();
        let (_, row) = excel::coordinate(address)?;
        let column = address.trim_end_matches(|c: char| c.is_ascii_digit());
        let key = format!("r{row}");
        let target_row = places.rows.get(&key).with_context(|| {
            format!("unknown row identity: deleted by operations or unmapped ({name} {key})")
        })?;
        let target_column = places
            .columns
            .get(column)
            .context("unknown column identity")?;
        let cell_font = crate::extraction::font(sheet, c)?;
        let mut body_font = None;
        if c.kind() == CellKind::Formula {
            let formula = c.formula().context("formula cell without formula")?;
            let field = places.formulas.get(c.id()).with_context(|| {
                format!(
                    "{name}!{} is deleted or has unknown formula identity",
                    c.id().rsplit('-').next().unwrap_or(c.id())
                )
            })?;
            formula_values.push(elements::GridValue {
                block: formulas.clone(),
                row: field.clone(),
                column: formula_column.clone(),
                value: json!(format!("={formula}")),
                font: font(cell_font),
            });
        } else {
            body_font = font(cell_font);
        }
        if !formula_cells.contains(&(&**target_row, &**target_column)) {
            values.push(elements::GridValue {
                block: body.clone(),
                row: target_row.clone(),
                column: target_column.clone(),
                value: c.value().to_json(),
                font: body_font,
            });
        }
    }
    let shape_values: Vec<_> = shape_texts(&sheet.fields)?
        .into_iter()
        .map(|(key, drawing)| elements::GridValue {
            block: shapes.clone(),
            row: key.into(),
            column: text_column.clone(),
            value: drawing["text"].clone(),
            font: drawing.get("font").map(|font| table.add_index(font)),
        })
        .collect();
    let mut titles = serde_json::Map::new();
    for (block, title, present) in [
        ("table-1", "本文", !sheet.cells.is_empty()),
        ("formulas", "数式原文", !formula_values.is_empty()),
        ("shapes", "図形の文字", !shape_values.is_empty()),
    ] {
        if present {
            titles.insert(block.into(), json!(title));
        }
    }
    // In the order of their block, row and column, as a page lists them.
    let mut ordered = vec![];
    for mut block in [formula_values, shape_values, values] {
        block.sort_by(|a, b| (&a.row, &a.column).cmp(&(&b.row, &b.column)));
        ordered.extend(block);
    }
    Ok(elements::GridPage {
        fields: json!({"schema_version":identity::GRID_VERSION,"page_id":page,"title":sheet["name"]}),
        notes: json!({"title":"未抽出・注意事項","text":note}),
        titles,
        values: ordered,
        font_table: Value::Array(table.list),
    })
}

/// What the import of a new version of an original carries the interpretation
/// from: the interpretation and extraction of the version before and the
/// row/column operations between the two, which `apply` wrote or alignment found.
pub(super) struct Carry {
    pub(super) structure: crate::document_structure::Structure,
    pub(super) extraction: Extraction,
    pub(super) operations: Vec<excel::StructuralOperation>,
    pub(super) carrier: Carrier,
}

impl Store {
    /// The carry of `journal`, the interpretation of the document in `current`,
    /// onto `extraction`, the extraction of its original as edited outside ARP.
    fn aligned(&self, current: &Path, journal: &Value, extraction: &Extraction) -> Result<Carry> {
        let meta = read(&current.join("document.yml"), Some("document"))?;
        let key = string(&meta["extraction"])?;
        let before = crate::extraction::read_record(current)?;
        ensure!(
            crate::extraction::hash(&before)? == key,
            "extraction integrity failure"
        );
        let (structure, _) = crate::document_structure::replay_earlier_corrections(
            &self.root,
            journal,
            &before,
            key,
            &identity::stored_axes(current, &Planned::new())?.0,
        )?;
        let operations = crate::document_structure::align_operations(&before, extraction)?;
        Ok(Carry {
            structure,
            extraction: before,
            operations,
            carrier: Carrier::Alignment,
        })
    }
}

/// Whether a correction journal holds anything to carry: a correction, a
/// reading, a cell state, an image region or a review.
pub(super) fn interpreted(journal: &Value) -> bool {
    ["elements", "readings", "cell_states", "visuals", "regions"]
        .iter()
        .any(|key| {
            journal[*key]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        })
        || journal["review"]["status"] != "pending"
}

/// Whether a journal records nothing a reader decided, not even an order.
pub(super) fn records_nothing(journal: &Value) -> bool {
    !interpreted(journal)
        && journal["element_order"]
            .as_array()
            .is_some_and(Vec::is_empty)
}

/// Whether a journal records what a reader decided: not one that `carried`
/// alone made, of what was inferred of the version before.
pub(super) fn decided(journal: &Value) -> bool {
    !journal.is_null() && !records_nothing(journal) && journal["carried"]["as_inferred"] != true
}

fn not_carried(carrier: Carrier, error: &anyhow::Error) -> Value {
    json!({"by":carrier.name(),"review":"pending","reasons":[format!("not carried: {}", reason(error))]})
}

/// Whether the original at `path` is imported and adopted with no other large
/// one beside it.
pub(super) fn large_original(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|original| original.len() > LARGE_ORIGINAL)
}

pub(super) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_inferred_and_carried_alone_is_no_decision_of_a_reader() {
        let journal = |elements: Value, as_inferred: bool| {
            let mut carried = json!({"by":"apply"});
            if as_inferred {
                carried["as_inferred"] = json!(true);
            }
            json!({"elements":elements,"element_order":[],"review":{"status":"pending"},"carried":carried})
        };
        assert!(decided(&journal(json!([{}]), false)));
        assert!(!decided(&journal(json!([{}]), true)));
        assert!(!decided(&journal(json!([]), false)));
        assert!(!decided(&Value::Null));
    }

    #[test]
    fn a_panic_in_an_import_is_the_failure_of_its_original_alone() {
        let order = [2, 1];
        let error = contained(|| Ok([0, 1, 2][order[0]..order[1]].len())).unwrap_err();
        let record = failure("orders/a.xlsx", &error);
        assert_eq!(record["document_id"], "orders/a.xlsx");
        assert_eq!(record["code"], "internal_error");
        let reason = record["reason"].as_str().unwrap();
        assert!(
            reason.contains("slice index starts at 2 but ends at 1"),
            "{reason}"
        );
        assert_eq!(contained(|| Ok(1)).unwrap(), 1);
    }

    #[test]
    fn ids_differing_in_case_from_one_before_them_are_told() {
        let ids = [
            "a/B.md", "a/b.md", "A/c.md", "a/c.md", "a/B.md", "ab.md", "Ä.md", "ä.md",
        ];
        assert_eq!(
            differing_in_case(ids.into_iter()),
            [false, true, true, true, false, false, false, true]
        );
    }

    #[test]
    fn a_failure_keeps_the_stage_and_the_code_of_its_refusal() {
        let refused =
            Rejection(json!({"code":"office_conversion_failed","stage":"save","message":"m"}));
        assert_eq!(
            failure("a.xls", &refused.into()),
            json!({"document_id":"a.xls","reason":"m","code":"office_conversion_failed","stage":"save"})
        );
        assert_eq!(
            failure("a.xls", &anyhow::anyhow!("plain")),
            json!({"document_id":"a.xls","reason":"plain"})
        );
    }
}

#[cfg(test)]
mod efficiency_tests {
    use super::*;

    #[test]
    #[ignore = "manual performance measurement"]
    fn benchmark_missing_membership() {
        use std::time::Instant;

        let ids: Vec<_> = (0..5000).map(|i| format!("document-{i:05}")).collect();
        let missing: Vec<_> = ids.iter().step_by(2).cloned().collect();
        let start = Instant::now();
        let old = ids.iter().filter(|id| !missing.contains(id)).count();
        let old_ms = start.elapsed().as_millis();
        let start = Instant::now();
        let missing: BTreeSet<_> = missing.into_iter().collect();
        let new = ids.iter().filter(|id| !missing.contains(*id)).count();
        let new_ms = start.elapsed().as_millis();
        assert_eq!(old, new);
        eprintln!(
            "missing_membership old_ms={old_ms} new_ms={new_ms} ids={}",
            ids.len()
        );
    }
}
