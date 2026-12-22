//! The versions of one document among the originals: a folder often holds
//! `基本設計書v1.0.xlsx` beside `基本設計書v1.1.xlsx`, and both imported
//! would be read, searched and edited as two documents saying nearly the
//! same. Import lists the originals whose names differ only in what marks a
//! version, as candidates; it does not decide which is current. The
//! decision is recorded in `.arp/versions.yml` (the `versions` contract):
//! an original superseded by another is no document, as an excluded one is
//! not, and an original marked separate is no candidate again.
use super::*;
use std::io::Read as _;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization as _;

/// Where a project records the decisions on its versions, from its root.
pub const VERSIONS: &str = ".arp/versions.yml";

/// The least share of the lines two originals named alike but for a date
/// write in common, for them to be listed as versions of one document: the
/// minutes of two meetings and the reports of two months are named so too.
const DATED_SIMILARITY: f64 = 0.5;

/// The most bytes of a document's pages read to compare it with another.
const COMPARED_BYTES: u64 = 4 << 20;

/// What a part of a name says of the version the original is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// A version, a state or a copy: `v1.1`, `第2版`, `最新`, `(1)`.
    Version,
    /// A date, which names an issue of a series as often as a version.
    Date,
}

/// The markers of a name, each tried where a part of the name starts.
/// The first group is a date; the others are versions, states and copies.
/// `l` groups are written in ASCII letters and digits and stand apart from
/// other ASCII letters and digits; `a` groups end what they are written
/// after (`基本設計書最新版`) and `s` groups stand between separators.
static MARKER: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(concat!(
        r"^(?:",
        r"(?P<date>(?:19|20)\d{2}(?:[-_./]?(?:0[1-9]|1[0-2])[-_./]?(?:0[1-9]|[12]\d|3[01])|年\d{1,2}月\d{1,2}日))",
        r"|(?P<a>第?\d+(?:\.\d+)*[版稿]|初[版稿]",
        r"|(?:最新|最終|確定|修正|訂正|暫定|改訂|改定|旧|新|仮)版\d*",
        r"|(?:最新|最終|確定|修正|訂正|暫定|改訂|改定)\d*",
        r"|のコピー\d*|(?:ドラフト|コピー|バックアップ)\d*",
        r"|\(\d+\))",
        r"|(?P<l>(?:version|ver|v)[. ]?\d+(?:[._]\d+)*[a-z]?",
        r"|rev(?:ision)?[. ]?(?:\d+(?:\.\d+)*|[a-z])",
        r"|(?:final|fix|draft|old|new|latest|bak|backup|copy)\d*",
        r"|\d+(?:\.\d+)+)",
        r"|(?P<s>旧|新|仮|案)",
        r")",
    ))
    .unwrap()
});

/// The folders that hold earlier versions under a name no marker is.
const ARCHIVES: [&str; 9] = [
    "archive",
    "archives",
    "history",
    "過去",
    "過去分",
    "過去版",
    "履歴",
    "アーカイブ",
    "保管",
];

fn separator(c: char) -> bool {
    c.is_whitespace() || "_-.,()[]{}【】「」『』〔〕・~〜+#".contains(c)
}

fn ascii_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric())
}

/// A name without what marks its version, with the markers it had: the
/// name is compared as NFKC text in lower case, so `Ｖ１．０` is `v1.0`.
fn unmarked(name: &str) -> (String, Vec<(String, Marker)>) {
    let text: String = name.nfkc().flat_map(char::to_lowercase).collect();
    let mut rest = String::new();
    let mut markers = vec![];
    let mut at = 0;
    let mut before = None;
    while let Some(c) = text[at..].chars().next() {
        let found = MARKER.captures(&text[at..]).and_then(|captures| {
            let end = at + captures.get(0)?.end();
            let after = text[end..].chars().next();
            let apart = before.is_none_or(separator);
            let ends = after.is_none_or(separator);
            let fits = if captures.name("s").is_some() {
                apart && ends
            } else if captures.name("a").is_some() {
                ends
            } else {
                !ascii_word(before) && !ascii_word(after)
            };
            // A number with a point stands between separators, as a
            // version does and a figure in a title does not.
            let number = text[at..end]
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.');
            let kind = if captures.name("date").is_some() {
                Marker::Date
            } else {
                Marker::Version
            };
            (fits && (!number || kind == Marker::Date || (apart && ends))).then_some((end, kind))
        });
        match found {
            Some((end, kind)) => {
                markers.push((text[at..end].to_owned(), kind));
                before = text[at..end].chars().next_back();
                at = end;
            }
            None => {
                if !separator(c) {
                    rest.push(c);
                }
                before = Some(c);
                at += c.len_utf8();
            }
        }
    }
    (rest, markers)
}

/// The marker a folder's name is, when it names a version and nothing else.
fn version_folder(name: &str) -> Option<Marker> {
    let (rest, markers) = unmarked(name);
    if ARCHIVES.contains(&rest.as_str()) && markers.is_empty() {
        return Some(Marker::Version);
    }
    if !rest.is_empty() || markers.is_empty() {
        return None;
    }
    Some(if markers.iter().all(|(_, kind)| *kind == Marker::Date) {
        Marker::Date
    } else {
        Marker::Version
    })
}

/// What the versions of one document share: the folders that name no
/// version, the name without its markers and the extension.
type Key = (Vec<String>, String, String);

/// What the versions of one document share, and what marks this one.
struct Named {
    key: Key,
    markers: Vec<(String, Marker)>,
}

fn named(id: &str) -> Named {
    let (folders, file) = id.rsplit_once('/').map_or(("", id), |(a, b)| (a, b));
    let (stem, extension) = file.rsplit_once('.').unwrap_or((file, ""));
    let mut kept = vec![];
    let mut markers = vec![];
    for folder in folders.split('/').filter(|folder| !folder.is_empty()) {
        match version_folder(folder) {
            Some(kind) => markers.push((format!("{folder}/"), kind)),
            None => kept.push(folder.to_owned()),
        }
    }
    let (rest, found) = unmarked(stem);
    markers.extend(found);
    Named {
        key: (kept, rest, extension.to_lowercase()),
        markers,
    }
}

/// The text the line `line` of a page gives, when it gives one of two
/// letters or more: not the keys of the page and its elements, which every
/// page has, nor an empty cell.
fn written(line: &str) -> Option<&str> {
    // The page's own keys start their lines.
    if !line.starts_with([' ', '-']) {
        return None;
    }
    let mut text = line.trim();
    while let Some(rest) = text.strip_prefix("- ") {
        text = rest.trim_start();
    }
    if let Some((key, value)) = text.split_once(": ")
        && !key.contains(' ')
    {
        text = value;
    }
    if text.ends_with(':') {
        return None;
    }
    let text = text.trim_matches('"');
    (text.chars().count() > 1 && !matches!(text, "null" | "|-" | ">-")).then_some(text)
}

/// The texts of the pages recorded in `dir`, hashed, up to
/// [`COMPARED_BYTES`] of them.
fn page_lines(dir: &Path) -> Result<foldhash::HashSet<u64>> {
    use std::hash::BuildHasher as _;
    let hasher = foldhash::fast::FixedState::default();
    let mut lines = foldhash::HashSet::default();
    let mut left = COMPARED_BYTES;
    for path in files(&dir.join("content"))?.into_values() {
        if left == 0 {
            break;
        }
        let mut text = vec![];
        std::io::Read::take(fs::File::open(&path)?, left).read_to_end(&mut text)?;
        left -= text.len() as u64;
        for line in String::from_utf8_lossy(&text).lines() {
            if let Some(text) = written(line) {
                lines.insert(hasher.hash_one(text));
            }
        }
    }
    Ok(lines)
}

/// How `documents supersede` treats the work the earlier version's document
/// holds.
#[derive(Default)]
pub struct Supersession<'a> {
    /// Leave the work behind: the document is removed.
    pub discard: bool,
    /// Who carries the registry records citing the document, and why: the
    /// registry revision records both. Empty where none is given.
    pub actor: &'a str,
    pub reason: &'a str,
}

impl Store {
    /// The record of `.arp/versions.yml`: the originals superseded, each
    /// with the document that supersedes it, and the documents marked
    /// separate. Both are empty where there is no record.
    fn version_record(&self) -> Result<(BTreeMap<String, String>, BTreeSet<String>)> {
        let path = under(&self.root, VERSIONS)?;
        if !path.is_file() {
            return Ok(Default::default());
        }
        let record = read(&path, Some("versions"))?;
        Ok((
            serde_json::from_value(record["superseded"].clone())?,
            serde_json::from_value(record["separate"].clone())?,
        ))
    }

    /// The bytes [`Self::version_record`] is stored as, or `None` for a
    /// record of nothing, which is not kept.
    fn stored_versions(
        &self,
        superseded: &BTreeMap<String, String>,
        separate: &BTreeSet<String>,
    ) -> Result<Option<Vec<u8>>> {
        if superseded.is_empty() && separate.is_empty() {
            return Ok(None);
        }
        let record = json!({"schema_version":"1","superseded":superseded,"separate":separate});
        validate("versions", &record)?;
        serialized(&under(&self.root, VERSIONS)?, &record).map(Some)
    }

    fn save_versions(
        &self,
        superseded: &BTreeMap<String, String>,
        separate: &BTreeSet<String>,
    ) -> Result<()> {
        let path = under(&self.root, VERSIONS)?;
        match self.stored_versions(superseded, separate)? {
            Some(bytes) => replace(&path, &bytes),
            None if path.is_file() => Ok(fs::remove_file(&path)?),
            None => Ok(()),
        }
    }

    /// The originals another version supersedes, by their document IDs,
    /// each with the ID of the document that supersedes it. They are no
    /// documents: import leaves them out.
    pub fn superseded(&self) -> Result<BTreeMap<String, String>> {
        Ok(self.version_record()?.0)
    }

    /// Why the original `id` is read as no document, when it is superseded:
    /// the version that supersedes it is the one to read. Agents that read
    /// a superseded version were told to import it, which import refuses.
    pub(crate) fn superseded_reason(&self, id: &str) -> Option<String> {
        let by = self.version_record().ok()?.0.remove(id)?;
        Some(format!(
            "{id} is an earlier version, superseded by {by}: it is no document; read {by}"
        ))
    }

    /// What the adopted document `id` holds that import does not give again:
    /// a structure interpretation someone recorded (`structure`), a review
    /// of it as it is (`review`), a formation by an actor (`formation`) and
    /// registry records citing it (`registry`). Nothing for an original
    /// adopted as extracted, or not adopted.
    fn work_of(&self, id: &str) -> Result<Vec<&'static str>> {
        let dir = self.document(id)?;
        if !dir.join("document.yml").is_file() {
            return Ok(vec![]);
        }
        let mut work = vec![];
        let journal = &read_mappings(&dir.join("mappings.yml"))?["interpretation"];
        if !journal.is_null() && import::interpreted(journal) {
            work.push("structure");
        }
        if self.current_review(&dir)?.is_some() {
            work.push("review");
        }
        if !adoption::formed_by_arp(&self.formation(&dir)?.0) {
            work.push("formation");
        }
        let registry = under(&self.arp, "registry")?;
        if registry.join("registry.json").is_file()
            && !crate::registry::citing(
                &crate::registry::load(&registry)?,
                &BTreeSet::from([id.to_owned()]),
            )?
            .is_empty()
        {
            work.push("registry");
        }
        Ok(work)
    }

    /// Records that the original `old` is an earlier version of the
    /// original `by`. Import leaves `old` out from then on; its original
    /// stays where it is.
    ///
    /// A document of `old` that holds work ([`Self::work_of`]) becomes the
    /// document of `by`: its records, with the interpretation, the review
    /// and the registry records citing it, take the ID of `by`, and the
    /// original of `by` is imported as its proposal, the rows and columns
    /// of an Excel original aligned with those of `old` by their values.
    /// `how.discard` leaves the work behind. A document of `old` that holds
    /// none is removed, as is one whose work is left behind.
    pub fn supersede(&self, old: &Path, by: &Path, how: &Supersession<'_>) -> Result<Value> {
        let (old_path, old) = self.resolve(old)?;
        let (by_path, by) = self.resolve(by)?;
        ensure!(
            old_path.is_file() && by_path.is_file(),
            "name two originals: the earlier version and the one that supersedes it"
        );
        ensure!(old != by, "{old} cannot supersede itself");
        let (mut superseded, mut separate) = self.version_record()?;
        if let Some(current) = superseded.get(&old) {
            bail!(
                "{old} is superseded by {current} already; documents supersede {old} --restore takes that back"
            );
        }
        if let Some(pattern) = self.exclusion()?.pattern(&old) {
            bail!(
                "{old} is no document already: the pattern {pattern} of exclude in .arp/config.yml leaves it out"
            );
        }
        // The current version is a document: neither excluded nor superseded.
        self.ensure_included(&by)?;
        let held = |id: &str| -> Result<bool> {
            Ok(self.document(id)?.join("document.yml").is_file()
                || self.entry("changes", id)?.exists())
        };
        let work = if how.discard {
            vec![]
        } else {
            self.work_of(&old)?
        };
        let mut result = json!({"state":"superseded","document_id":old,"by":by});
        let before = self.stored_versions(&superseded, &separate)?;
        superseded.insert(old.clone(), by.clone());
        separate.remove(&old);
        if !work.is_empty() {
            let carried = self.carry_version(&old, &by, &by_path, how)?;
            self.save_versions(&superseded, &separate)?;
            for (key, value) in carried.as_object().into_iter().flatten() {
                result[key] = value.clone();
            }
            result["carried"] = json!(work);
            result["detail"] = json!(format!(
                "The document of {old} is now that of {by}, with its {}. It holds what {old} held until its proposal, the original of {by}, is adopted: documents diff {by} --proposal shows what the version changed; check it, then adopt it.",
                work.join(", ")
            ));
            if self.entry("changes", &by)?.join("proposal.json").is_file() {
                // Nobody formed the later version's extraction: it is recorded
                // as formed by supersede, as apply records its own, so adopt
                // takes it with no record. Agents met record's --prompt file
                // for a proposal they had not formed.
                self.record_formed_by_arp(&by, "supersede")
                    .with_context(|| {
                        format!("{old} is superseded by {by}, but the proposal of {by} is not recorded: documents record {by}, then adopt it")
                    })?;
                result["proposal"] = json!(format!(".arp/changes/{by}"));
                result["next_actions"] = json!([
                    format!("arp4 documents diff {by} --proposal"),
                    format!("arp4 documents adopt {by}"),
                ]);
            } else {
                // The later version extracts as the earlier one held it.
                result["detail"] = json!(format!(
                    "The document of {old} is now that of {by}, with its {}; the original of {by} holds what it held.",
                    work.join(", ")
                ));
            }
            return Ok(result);
        }
        self.save_versions(&superseded, &separate)?;
        if held(&old)? {
            match self.remove(&old, false) {
                Ok(removed) => {
                    for key in ["removed", "registry_entries", "detail"] {
                        if let Some(value) = removed.get(key) {
                            result[key] = value.clone();
                        }
                    }
                }
                Err(error) => {
                    let path = under(&self.root, VERSIONS)?;
                    match before {
                        Some(bytes) => replace(&path, &bytes)?,
                        None => fs::remove_file(&path)?,
                    }
                    return Err(error.context(format!(
                        "{old} was not superseded: its document could not be removed"
                    )));
                }
            }
        }
        if !held(&by)? {
            result["next_actions"] = json!([format!(
                "arp4 documents import {} --adopt",
                self.source_path(&by)?
            )]);
        }
        Ok(result)
    }

    /// Makes the document of `old`, which holds work, the document of `by`,
    /// and imports the original of `by` at `by_path` as its proposal.
    /// Returns what the import says of the structure it carried and of the
    /// rows and columns it aligned. Nothing changes when it fails.
    fn carry_version(
        &self,
        old: &str,
        by: &str,
        by_path: &Path,
        how: &Supersession<'_>,
    ) -> Result<Value> {
        let format = |id: &str| import::extension(Path::new(id));
        ensure!(
            format(old) == format(by),
            "{old} holds work, which a version in another format ({by}) does not take; --discard leaves it behind"
        );
        ensure!(
            !self.entry("changes", old)?.exists(),
            "{old} has a proposal, a change of its original not adopted: whether to adopt it, discard it (documents discard) or leave the work of {old} behind (--discard) before {by} takes its place is the user's to choose; ask, and change nothing until they answer"
        );
        let theirs = self.work_of(by)?;
        ensure!(
            theirs.is_empty(),
            "both versions hold work ({old}: its document; {by}: {}), and one document cannot hold both; --discard leaves that of {old} behind",
            theirs.join(", ")
        );
        let ids = BTreeSet::from([old.to_owned(), by.to_owned()]);
        crate::workflow::ensure_no_open_run(&self.root, &ids, "supersede")?;
        // What the current version was imported as holds no work and makes
        // way; it is set aside until its place is taken.
        let stage = Stage::new_in(&under(&self.arp, "work")?, &self.arp)?;
        let mut aside = vec![];
        for area in ["documents", "changes"] {
            let dir = under(&self.arp, &format!("{area}/{by}"))?;
            if dir.exists() {
                let kept = stage.path().join(area);
                move_path(&dir, &kept, "set the document of the current version aside")?;
                aside.push((kept, dir));
            }
        }
        let put_back = |error: anyhow::Error| -> anyhow::Error {
            for (kept, dir) in &aside {
                if let Err(failed) = move_path(kept, dir, "put the document back") {
                    return error.context(format!("{failed:#}"));
                }
            }
            error
        };
        if let Err(error) = self.relocate_records(old, by, how.actor, how.reason, true) {
            return Err(put_back(error));
        }
        match self.import_version(by_path, by) {
            Ok(imported) => {
                if !aside.is_empty() {
                    self.forget_derived(by)?;
                }
                let mut carried = json!({});
                for key in ["structure", "alignment", "findings"] {
                    if let Some(value) = imported.get(key) {
                        carried[key] = value.clone();
                    }
                }
                Ok(carried)
            }
            Err(error) => {
                let error = error.context(format!(
                    "{old} was not superseded: {by} could not be imported as its later version"
                ));
                match self.relocate_records(by, old, how.actor, how.reason, true) {
                    Ok(_) => Err(put_back(error)),
                    Err(back) => Err(error.context(format!(
                        "the document stays at {by}; putting it back at {old} failed: {back:#}"
                    ))),
                }
            }
        }
    }

    /// Takes back that `old` is superseded: it is an original to import
    /// again. `old` is its document ID or its path, which need not exist.
    pub fn restore_version(&self, old: &str) -> Result<Value> {
        let (mut superseded, separate) = self.version_record()?;
        let id = if superseded.contains_key(old) {
            old.to_owned()
        } else {
            self.resolve(Path::new(old))
                .map(|(_, id)| id)
                .unwrap_or_else(|_| old.to_owned())
        };
        let Some(by) = superseded.remove(&id) else {
            bail!("{id} is not superseded; documents versions lists the originals that are");
        };
        self.save_versions(&superseded, &separate)?;
        let mut result = json!({"state":"restored","document_id":id,"was_superseded_by":by});
        if self.original(&self.source_path(&id)?)?.is_some() {
            result["next_actions"] = json!([format!(
                "arp4 documents import {} --adopt",
                self.source_path(&id)?
            )]);
        }
        Ok(result)
    }

    /// Records that the documents `ids` are documents of their own, though
    /// their names are those of versions of another: they are no
    /// candidates from then on.
    pub fn separate_versions(&self, ids: &[String]) -> Result<Value> {
        let (superseded, mut separate) = self.version_record()?;
        let mut marked = vec![];
        for id in ids {
            let (path, id) = self.resolve(Path::new(id))?;
            ensure!(path.is_file(), "name originals, not folders: {id}");
            self.ensure_included(&id)?;
            if separate.insert(id.clone()) {
                marked.push(id);
            }
        }
        self.save_versions(&superseded, &separate)?;
        Ok(
            json!({"state":if marked.is_empty() { "unchanged" } else { "separated" },"separate":marked}),
        )
    }

    /// The record of the versions as a move of `from` to `to` leaves it,
    /// with where it is kept, when the move changes it: the originals
    /// below a folder move with it, superseded or not.
    pub(super) fn versions_moved(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Option<(PathBuf, Vec<u8>)>> {
        let (superseded, separate) = self.version_record()?;
        let moved = |id: &String| match id.strip_prefix(from) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{to}{rest}"),
            _ => id.clone(),
        };
        let after: BTreeMap<String, String> = superseded
            .iter()
            .map(|(old, by)| (moved(old), moved(by)))
            .collect();
        let apart: BTreeSet<String> = separate.iter().map(moved).collect();
        if after == superseded && apart == separate {
            return Ok(None);
        }
        let bytes = self
            .stored_versions(&after, &apart)?
            .context("a record of versions holds one")?;
        Ok(Some((under(&self.root, VERSIONS)?, bytes)))
    }

    /// The originals at or below `source` (the sources folder without one)
    /// that look like versions of one document (`candidates`), and the
    /// originals superseded (`superseded`), each with the document that
    /// supersedes it.
    pub fn versions(&self, source: Option<&Path>) -> Result<Value> {
        let sources = self.sources()?;
        let (dir, scope) = self.resolve(source.unwrap_or(&sources))?;
        ensure!(dir.is_dir(), "name a folder of the sources: {scope}");
        let ids = self
            .originals_below(&dir)?
            .iter()
            .map(|path| Ok(self.resolve(path)?.1))
            .collect::<Result<Vec<_>>>()?;
        let within = |id: &str| {
            scope.is_empty()
                || id
                    .strip_prefix(scope.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        let mut superseded = vec![];
        for (old, by) in self.superseded()? {
            if !within(&old) && !within(&by) {
                continue;
            }
            let mut entry = json!({"document_id":old,"by":by});
            if self.original(&self.source_path(&old)?)?.is_none() {
                entry["missing"] = json!(true);
            }
            if self.original(&self.source_path(&by)?)?.is_none() {
                entry["by_missing"] = json!(true);
            }
            superseded.push(entry);
        }
        Ok(json!({"candidates":self.version_candidates(&ids)?,"superseded":superseded}))
    }

    /// The groups among the originals `ids` that look like versions of one
    /// document: originals of one format whose paths differ only in what
    /// marks a version, with those markers. A group whose names differ in
    /// dates alone (`basis: date`) is listed when the imported ones write
    /// mostly the same; `similarity` is the least share of lines two of a
    /// group's imported originals next to each other have in common.
    /// Originals marked separate are left out.
    pub(super) fn version_candidates(&self, ids: &[String]) -> Result<Vec<Value>> {
        let separate = self.version_record()?.1;
        let formats = crate::document_source::input_formats();
        let mut groups: BTreeMap<Key, Vec<(&String, Named)>> = BTreeMap::new();
        for id in ids {
            let named = named(id);
            let format = named.key.2.as_str();
            if separate.contains(id)
                || !(formats.contains(&format)
                    || crate::document_source::binary_office_replacement(format).is_some())
            {
                continue;
            }
            groups
                .entry(named.key.clone())
                .or_default()
                .push((id, named));
        }
        let mut candidates = vec![];
        for mut members in groups.into_values() {
            if members.len() < 2 {
                continue;
            }
            members.sort_by(|a, b| a.0.cmp(b.0));
            let dated = members
                .iter()
                .flat_map(|(_, named)| &named.markers)
                .all(|(_, kind)| *kind == Marker::Date);
            let mut documents = vec![];
            let mut pages = vec![];
            for (id, named) in &members {
                let record = [self.document(id)?, self.entry("changes", id)?]
                    .into_iter()
                    .find(|dir| dir.join("document.yml").is_file());
                documents.push(json!({"document_id":id,
                    "markers":named.markers.iter().map(|(text, _)| text).collect::<Vec<_>>(),
                    "imported":record.is_some()}));
                if let Some(dir) = record {
                    pages.push(page_lines(&dir)?);
                }
            }
            let similarity = pages
                .windows(2)
                .map(|pair| {
                    let shared = pair[0].intersection(&pair[1]).count() as f64;
                    let all = (pair[0].len() + pair[1].len()) as f64 - shared;
                    if all == 0.0 { 1.0 } else { shared / all }
                })
                .reduce(f64::min);
            if dated && similarity.is_some_and(|similarity| similarity < DATED_SIMILARITY) {
                continue;
            }
            let mut candidate =
                json!({"basis":if dated { "date" } else { "version" },"documents":documents});
            if let Some(similarity) = similarity {
                candidate["similarity"] = json!((similarity * 100.0).round() / 100.0);
            }
            candidates.push(candidate);
        }
        candidates.sort_by(|a, b| {
            let first = |group: &Value| {
                group["documents"][0]["document_id"]
                    .as_str()
                    .map(str::to_owned)
            };
            first(a).cmp(&first(b))
        });
        Ok(candidates)
    }

    /// The group of [`Self::version_candidates`] the original `id` is in,
    /// among all the originals of the project: only the folders that could
    /// hold a version of it are read.
    pub(super) fn versions_of(&self, id: &str) -> Result<Option<Value>> {
        let key = named(id).key;
        let sources = crate::data::canonicalize(self.sources()?)?;
        let left_out = self.left_out()?;
        let mut ids = vec![];
        // Each folder with how many of the key's folders lead to it.
        let mut pending = vec![(sources, 0)];
        while let Some((dir, depth)) = pending.pop() {
            let (folders, originals) = left_out.entries(&dir)?;
            for folder in folders {
                let name = folder.file_name().unwrap().to_string_lossy().into_owned();
                if version_folder(&name).is_some() {
                    pending.push((folder, depth));
                } else if key.0.get(depth) == Some(&name) {
                    pending.push((folder, depth + 1));
                }
            }
            if depth == key.0.len() {
                for original in originals {
                    ids.push(self.resolve(&original)?.1);
                }
            }
        }
        Ok(self.version_candidates(&ids)?.into_iter().find(|group| {
            array(&group["documents"]).is_ok_and(|documents| {
                documents
                    .iter()
                    .any(|document| document["document_id"] == id)
            })
        }))
    }
}

/// What a response says of the candidates it lists.
pub const CANDIDATES_DETAIL: &str = "version_candidates: originals named as versions of one document, all imported as documents. Ask the user which is current unless they said; then documents supersede <earlier> --by <current>, or documents versions --separate <ID>... for documents of their own.";

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: &str) -> (String, String) {
        let named = named(id);
        (
            format!("{}|{}|{}", named.key.0.join("/"), named.key.1, named.key.2),
            named
                .markers
                .iter()
                .map(|(text, _)| text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    #[test]
    fn names_of_versions_share_a_key_and_keep_their_markers() {
        for (id, markers) in [
            ("設計/基本設計書v1.0.xlsx", "v1.0"),
            ("設計/基本設計書_v1.1.xlsx", "v1.1"),
            ("設計/基本設計書 Ver.2.xlsx", "ver.2"),
            ("設計/基本設計書_Ｖ１．２.xlsx", "v1.2"),
            ("設計/基本設計書_1.3.XLSX", "1.3"),
            ("設計/基本設計書第2版.xlsx", "第2版"),
            ("設計/基本設計書（最新）.xlsx", "最新"),
            ("設計/基本設計書最終版.xlsx", "最終版"),
            ("設計/基本設計書_修正2.xlsx", "修正2"),
            ("設計/【旧】基本設計書.xlsx", "旧"),
            ("設計/基本設計書 - コピー.xlsx", "コピー"),
            ("設計/基本設計書 (1).xlsx", "(1)"),
            ("設計/基本設計書_final.xlsx", "final"),
            ("設計/基本設計書_20240401.xlsx", "20240401"),
            ("設計/基本設計書_2024-04-01_rev.B.xlsx", "2024-04-01 rev.b"),
            ("設計/旧版/基本設計書.xlsx", "旧版/"),
            ("設計/old/基本設計書.xlsx", "old/"),
            ("v1.0/設計/基本設計書.xlsx", "v1.0/"),
            (
                "設計/アーカイブ/20240401/基本設計書.xlsx",
                "アーカイブ/ 20240401/",
            ),
            ("設計/基本設計書.xlsx", ""),
        ] {
            assert_eq!(
                key(id),
                ("設計|基本設計書|xlsx".to_owned(), markers.to_owned()),
                "{id}"
            );
        }
    }

    #[test]
    fn names_that_only_resemble_versions_keep_their_parts() {
        for (id, rest) in [
            // Figures and words of a title are no markers.
            ("資料1.docx", "資料1"),
            ("第3章 概要.docx", "第3章概要"),
            ("最終報告書.docx", "最終報告書"),
            ("旧システム移行計画.docx", "旧システム移行計画"),
            ("新規案件一覧.xlsx", "新規案件一覧"),
            ("提案書.docx", "提案書"),
            ("preview2.pptx", "preview2"),
            ("ipv6設計.docx", "ipv6設計"),
            ("review.docx", "review"),
            ("newsletter.docx", "newsletter"),
            ("売上3.5倍計画.pptx", "売上35倍計画"),
            ("202404月報.xlsx", "202404月報"),
        ] {
            let named = named(id);
            assert_eq!(named.key.1, rest, "{id}");
            assert!(named.markers.is_empty(), "{id}");
        }
        // A folder is a version's only when its whole name is a marker.
        assert_eq!(key("設計v2/仕様.docx").0, "設計v2|仕様|docx");
        assert_eq!(key("旧システム/仕様.docx").0, "旧システム|仕様|docx");
    }

    #[test]
    fn the_texts_of_a_page_are_compared_without_its_keys() {
        fn texts(page: &str) -> Vec<&str> {
            page.lines().filter_map(written).collect()
        }
        assert_eq!(
            texts(concat!(
                "elements:\n",
                "- text: 3. 外部連携\n",
                "- blank: null\n",
                "- table:\n",
                "    rows:\n",
                "    - marks:\n",
                "      - 外部連携\n",
                "    - A: IF-001\n",
                "      \"N\": \"\"\n",
                "      E: \"受信: 得意先EDI\"\n",
                "- text: |-\n",
                "    | a | b |\n",
                "page_id: sheet-1\n",
                "schema_version: \"11\"\n",
                "title: text\n",
            )),
            [
                "3. 外部連携",
                "外部連携",
                "IF-001",
                "受信: 得意先EDI",
                "| a | b |"
            ]
        );
    }

    #[test]
    fn dates_are_told_from_versions() {
        let kinds = |id: &str| {
            named(id)
                .markers
                .iter()
                .map(|(_, kind)| *kind == Marker::Date)
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds("議事録_20240401.docx"), [true]);
        assert_eq!(kinds("議事録_2024年4月1日.docx"), [true]);
        assert_eq!(kinds("2024-05-01/議事録.docx"), [true]);
        assert_eq!(kinds("議事録_20240401 v2.docx"), [true, false]);
        // No date: a month that is none, and digits inside a longer number.
        assert!(kinds("議事録_20241301.docx").is_empty());
        assert!(kinds("注文1202404019.docx").is_empty());
    }
}
