//! The versions of one document among the originals: a folder often holds
//! `基本設計書v1.0.xlsx` beside `基本設計書v1.1.xlsx`, and both imported
//! would be read, searched and edited as two documents saying nearly the
//! same. Import lists the originals whose names differ only in what marks a
//! version, as candidates; it does not decide which is current. The
//! decision is recorded in `.arp/versions.yml` (the `versions` contract):
//! an original superseded by another is no document, as an excluded one is
//! not, and an original marked separate is no candidate again. Which versions
//! each was made from is recorded there too, as told by who knows it, with
//! the branches and merges that makes: `documents history` follows it.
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

/// What `.arp/versions.yml` holds.
#[derive(Default, PartialEq, Eq)]
struct Record {
    /// The originals superseded, each with the document that supersedes it.
    superseded: BTreeMap<String, String>,
    /// The documents marked separate.
    separate: BTreeSet<String>,
    /// The versions each version was made from: one, or those it merged. None
    /// comes from itself.
    made_from: BTreeMap<String, Vec<String>>,
}

/// A version of a document, with the places of those it was made from in the
/// list it is of.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Descent {
    pub id: String,
    pub from: Vec<usize>,
}

impl Record {
    /// The versions `id` came from, each after those it was made from and the
    /// versions of a branch together, and `id` last.
    fn descent(&self, id: &str) -> Result<Vec<Descent>> {
        let from = |id: &str| self.made_from.get(id).map_or(&[][..], Vec::as_slice);
        let mut listed: Vec<Descent> = vec![];
        // Where each is listed, none for one whose bases are being listed.
        let mut at: BTreeMap<&str, Option<usize>> = BTreeMap::from([(id, None)]);
        let mut open = vec![(id, 0)];
        while let Some((id, next)) = open.last_mut() {
            let id = *id;
            if let Some(base) = from(id).get(*next) {
                *next += 1;
                match at.get(base.as_str()) {
                    Some(Some(_)) => {}
                    Some(None) => bail!(
                        "{base} would come from itself: {VERSIONS} tells that {id} was made from it, and it from {id} or a version before it; take the wrong one back with documents versions --forget <version>"
                    ),
                    None => {
                        at.insert(base, None);
                        open.push((base, 0));
                    }
                }
                continue;
            }
            open.pop();
            at.insert(id, Some(listed.len()));
            listed.push(Descent {
                id: id.to_owned(),
                from: from(id)
                    .iter()
                    .filter_map(|base| at.get(base.as_str()).copied().flatten())
                    .collect(),
            });
        }
        Ok(listed)
    }

    /// The versions `from` a merge was made from, with the one that `base`
    /// comes from replaced by `base`. `base` alone when it comes from none.
    fn with_later_base(&self, from: Vec<String>, base: &str) -> Result<Vec<String>> {
        let ids = |id: &str| -> Result<BTreeSet<String>> {
            Ok(self
                .descent(id)?
                .into_iter()
                .map(|known| known.id)
                .collect())
        };
        let before = ids(base)?;
        let Some(place) = from.iter().position(|known| before.contains(known)) else {
            return Ok(vec![base.to_owned()]);
        };
        let mut later = vec![];
        let mut held = false;
        for (at, known) in from.into_iter().enumerate() {
            if at == place {
                later.push(base.to_owned());
            } else if !before.contains(&known) {
                // Another branch that `base` went into already holds it.
                held |= ids(&known)?.contains(base);
                later.push(known);
            }
        }
        if held {
            later.retain(|known| known != base);
        }
        Ok(later)
    }

    /// The versions next to each: those it was made from and those made from
    /// it.
    fn near(&self) -> BTreeMap<&str, Vec<&str>> {
        let mut near: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (version, from) in &self.made_from {
            for base in from {
                near.entry(version).or_default().push(base);
                near.entry(base).or_default().push(version);
            }
        }
        near
    }

    /// The versions recorded together with `id` by what they were made from,
    /// whichever way, without those `known`.
    fn others(&self, id: &str, known: &[Descent]) -> Vec<String> {
        let near = self.near();
        let mut found = together(&near, id);
        for version in known {
            found.remove(version.id.as_str());
        }
        found.into_iter().map(str::to_owned).collect()
    }
}

/// The versions of one document with `id`, itself among them, over those
/// `near` each.
fn together<'a>(near: &BTreeMap<&'a str, Vec<&'a str>>, id: &'a str) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::from([id]);
    let mut open = vec![id];
    while let Some(id) = open.pop() {
        for other in near.get(id).into_iter().flatten() {
            if found.insert(other) {
                open.push(other);
            }
        }
    }
    found
}

/// The work of a document or proposal that holds files among its pictures
/// that are none of its original ([`Store::work_of_proposal`]).
pub(super) const ASSETS: &str = "assets";

/// Refuses versions that are not all of one application, which are compared.
fn ensure_one_application(ids: &[String]) -> Result<()> {
    let of = |id: &str| extension(Path::new(id));
    for id in &ids[1..] {
        ensure!(
            compare::family(&of(&ids[0])) == compare::family(&of(id)),
            "{} and {id} are in different formats, which are not compared",
            ids[0]
        );
    }
    Ok(())
}

/// The names of the `assets`, the first of many; none where there are none.
fn asset_names(assets: Planned) -> Option<String> {
    let names: Vec<String> = assets
        .into_keys()
        .map(|name| name.replacen("assets/", "", 1))
        .collect();
    (!names.is_empty()).then(|| super::operation_edit::listed(&names))
}

impl Store {
    /// The record of `.arp/versions.yml`, empty where there is none.
    fn version_record(&self) -> Result<Record> {
        let path = under(&self.root, VERSIONS)?;
        if !path.is_file() {
            return Ok(Record::default());
        }
        let record = read(&path, Some("versions"))?;
        Ok(Record {
            superseded: serde_json::from_value(record["superseded"].clone())?,
            separate: serde_json::from_value(record["separate"].clone())?,
            made_from: match record.get("made_from") {
                Some(made_from) => serde_json::from_value(made_from.clone())?,
                None => BTreeMap::new(),
            },
        })
    }

    /// The bytes [`Self::version_record`] is stored as, or `None` for a
    /// record of nothing, which is not kept.
    fn stored_versions(&self, record: &Record) -> Result<Option<Vec<u8>>> {
        if *record == Record::default() {
            return Ok(None);
        }
        let mut stored = json!({"schema_version":"1","superseded":record.superseded,
            "separate":record.separate});
        if !record.made_from.is_empty() {
            stored["made_from"] = json!(record.made_from);
        }
        validate("versions", &stored)?;
        serialized(&under(&self.root, VERSIONS)?, &stored).map(Some)
    }

    fn save_versions(&self, record: &Record) -> Result<()> {
        let path = under(&self.root, VERSIONS)?;
        match self.stored_versions(record)? {
            Some(bytes) => replace(&path, &bytes),
            None if path.is_file() => Ok(fs::remove_file(&path)?),
            None => Ok(()),
        }
    }

    /// [`Self::save_versions`] of a record telling of versions, as one of the
    /// `changes`.
    fn save_versions_with(&self, changes: &mut Transaction, record: &Record) -> Result<()> {
        let bytes = self
            .stored_versions(record)?
            .context("no versions to tell of")?;
        changes.write(&under(&self.root, VERSIONS)?, &bytes)
    }

    /// The originals another version supersedes, by their document IDs,
    /// each with the ID of the document that supersedes it. They are no
    /// documents: import leaves them out.
    pub fn superseded(&self) -> Result<BTreeMap<String, String>> {
        Ok(self.version_record()?.superseded)
    }

    /// Why the original `id` is read as no document, when it is superseded:
    /// the version that supersedes it is the one to read. Agents that read
    /// a superseded version were told to import it, which import refuses.
    pub(crate) fn superseded_reason(&self, id: &str) -> Option<String> {
        let by = self.version_record().ok()?.superseded.remove(id)?;
        Some(format!(
            "{id} is an earlier version, superseded by {by}: it is no document; read {by}"
        ))
    }

    /// What the document `id` holds that import does not give again: the work
    /// of the adopted document ([`Self::work_of_adopted`]), and of its
    /// proposal what was changed since import extracted it.
    fn work_of(&self, id: &str) -> Result<Vec<&'static str>> {
        let mut work = self.work_of_adopted(id)?;
        let proposal = self.entry("changes", id)?;
        if proposal.join("proposal.json").is_file() {
            let plan = read(&proposal.join("proposal.json"), Some("proposal"))?;
            let own = self.changed_since(&proposal, &plan, "extracted")?;
            work.extend(own.filter(|own| !work.contains(own)));
        }
        Ok(work)
    }

    /// What the proposal of `id` holds that extracting its original again
    /// does not give: what was changed since import extracted it, or the
    /// record of who formed it (`formation`). None without a proposal.
    pub(super) fn work_of_proposal(&self, id: &str) -> Result<Option<&'static str>> {
        let dir = self.entry("changes", id)?;
        if !dir.join("proposal.json").is_file() {
            return Ok(None);
        }
        let plan = read(&dir.join("proposal.json"), Some("proposal"))?;
        let changed = self.changed_since(&dir, &plan, "extracted")?;
        if changed.is_some_and(|changed| changed != ASSETS) {
            return Ok(changed);
        }
        let formed = dir.join("formation.json").is_file()
            && !adoption::formed_by_arp(&self.formation(&dir)?.0);
        Ok(formed.then_some("formation").or(changed))
    }

    /// What was changed in the document or proposal in `dir`: `edits` of its
    /// values, fonts, rows and the like that an export would write, files put
    /// beside its pictures (`assets`), or else its interpretation
    /// (`structure`). `record`, its formation or proposal.json,
    /// names its content by `key`; whatever that does not account for and an
    /// export would write is an edit too: an operation taken back can leave
    /// rows and columns it named, or their order, which are none. A formation
    /// someone recorded names the edits with the rest.
    fn changed_since(&self, dir: &Path, record: &Value, key: &str) -> Result<Option<&'static str>> {
        let mappings = read_mappings(&dir.join("mappings.yml"))?;
        let holds = |list: &str| !mappings[list].as_array().is_none_or(Vec::is_empty);
        let valued = holds("value_edits");
        if holds("operations") || valued && !self.writes_nothing(dir)? {
            return Ok(Some("edits"));
        }
        let content = self.fingerprint(dir)?.context("document.yml missing")?;
        if self.names_content(dir, record, key, &content, &Planned::new())? {
            return Ok(None);
        }
        if self.stray_assets_alone(dir, &mappings, record, key)? {
            return Ok(Some(ASSETS));
        }
        if import::decided(&mappings["interpretation"]) {
            return Ok(Some("structure"));
        }
        Ok((!valued && !self.writes_nothing(dir)?).then_some("edits"))
    }

    /// The files in the assets folder of the document or proposal in `dir`
    /// that are none of its original, and that no operation of its `mappings`
    /// shows: those one since taken back showed, or was to show. None where
    /// its extraction, which names the others, is gone. Each is planned as
    /// removed.
    fn stray_assets(&self, dir: &Path, mappings: &Value) -> Result<Planned> {
        let mut stray = self.assets_unshown(dir, mappings)?;
        if stray.is_empty() {
            return Ok(stray);
        }
        let extraction = crate::extraction::named_by(dir)?.0;
        if !extraction.is_file() {
            return Ok(Planned::new());
        }
        let reader = std::io::BufReader::new(fs::File::open(&extraction)?);
        for picture in crate::extraction::pictures(reader)? {
            stray.remove(&format!("assets/{}", picture.path));
        }
        Ok(stray)
    }

    /// The files in the assets folder of the document or proposal in `dir`
    /// that no operation of its `mappings` shows, the pictures of its original
    /// with them, each planned as removed.
    fn assets_unshown(&self, dir: &Path, mappings: &Value) -> Result<Planned> {
        let mut stray = Planned::new();
        for (name, _) in self.planned_files(dir, &Planned::new())? {
            if name.starts_with("assets/") {
                stray.insert(name, None);
            }
        }
        for operation in array(&mappings["operations"])? {
            if let Some(shown) = operation["asset"].as_str() {
                stray.remove(shown);
            }
        }
        Ok(stray)
    }

    /// The names of the [`Self::stray_assets`] of the document or proposal in
    /// `dir`, the first of many; none where there are none.
    pub(super) fn strays_named(&self, dir: &Path) -> Result<Option<String>> {
        let mappings = read_mappings(&dir.join("mappings.yml"))?;
        Ok(asset_names(self.stray_assets(dir, &mappings)?))
    }

    /// What is told of the files in the assets folder of the adopted document
    /// `id` before another takes its place, where its extraction is gone or an
    /// earlier version wrote its records, so that its [`Self::stray_assets`]
    /// are not known; empty otherwise, or without any. They are to be copied,
    /// not moved: the proposal is of the document with them.
    pub(super) fn assets_untold(&self, id: &str) -> Result<String> {
        let dir = self.document(id)?;
        let extracted = crate::extraction::named_by(&dir).is_ok_and(|(path, _)| path.is_file());
        if extracted && self.strays_named(&dir).is_ok() {
            return Ok(String::new());
        }
        let mappings = read_mappings(&dir.join("mappings.yml"));
        let mappings = mappings.unwrap_or_else(|_| json!({"operations":[]}));
        let names = asset_names(self.assets_unshown(&dir, &mappings)?);
        Ok(names.map_or_else(String::new, |names| format!(
            " The files in .arp/documents/{id}/assets ({names}) go with it, and which of them were put there cannot be told from the pictures of the original: copy those still wanted elsewhere first."
        )))
    }

    /// What a refusal that has the proposal of `id` discarded tells of its
    /// [`Self::stray_assets`], which go with it; empty without any.
    pub(super) fn strays_discarded(&self, id: &str) -> Result<String> {
        let strays = self.strays_named(&self.entry("changes", id)?)?;
        Ok(strays.map_or_else(String::new, |names| format!(
            ". Discarding it also deletes the files put into .arp/changes/{id}/assets that no operation shows ({names}): move those still wanted elsewhere first"
        )))
    }

    /// What a proposal of the document in `dir` is made on: its fingerprint
    /// without its [`Self::stray_assets`], which are no part of what it holds
    /// and can be moved away before the proposal is adopted. None where there
    /// is no document.
    pub(super) fn base_of(&self, dir: &Path) -> Result<Option<String>> {
        if !dir.join("document.yml").is_file() {
            return Ok(None);
        }
        let stray = self.stray_assets(dir, &read_mappings(&dir.join("mappings.yml"))?)?;
        let files = self.file_hashes_with(dir, &stray)?;
        Ok(files.map(|files| fingerprint_of(&files)))
    }

    /// Whether the document in `dir`, whose fingerprint is `held`, is as it
    /// was when the proposal whose proposal.json is `plan` was made.
    pub(super) fn holds_base(&self, dir: &Path, held: Option<&str>, plan: &Value) -> Result<bool> {
        let base = plan["base"].as_str();
        Ok(held == base || self.base_of(dir)?.as_deref() == base)
    }

    /// Whether [`Self::stray_assets`] are all by which the document or
    /// proposal in `dir`, with its `mappings`, differs from what `record`
    /// names by `key`.
    fn stray_assets_alone(
        &self,
        dir: &Path,
        mappings: &Value,
        record: &Value,
        key: &str,
    ) -> Result<bool> {
        let stray = self.stray_assets(dir, mappings)?;
        if stray.is_empty() {
            return Ok(false);
        }
        let files = self.file_hashes_with(dir, &stray)?;
        let content = fingerprint_of(&files.context("document.yml missing")?);
        self.names_content(dir, record, key, &content, &stray)
    }

    /// The names of the [`Self::stray_assets`] of the adopted document `id`,
    /// if any, and whether they alone are what it holds beside what import or
    /// apply extracted. Records of an earlier version tell of none
    /// ([`Self::assets_untold`]).
    pub(super) fn strays_of_adopted(&self, id: &str) -> Result<(Option<String>, bool)> {
        let dir = self.document(id)?;
        let Ok(Some(strays)) = self.strays_named(&dir) else {
            return Ok((None, false));
        };
        let formation = self.formation(&dir)?.0;
        let alone = adoption::formed_by_arp(&formation)
            && self
                .changed_since(&dir, &formation, "content")
                .is_ok_and(|changed| changed == Some(ASSETS));
        Ok((Some(strays), alone))
    }

    /// Whether an export of the document or proposal in `dir`, which holds no
    /// operations, would write nothing: its edits gave each value back what
    /// the original holds. One whose original changed since tells nothing.
    fn writes_nothing(&self, dir: &Path) -> Result<bool> {
        let inspected = self.inspect(dir, false)?;
        if !inspected.source_current {
            return Ok(false);
        }
        let source = under(&self.root, string(&inspected.meta["source"]["path"])?)?;
        let plan = self.writeback(dir, &inspected, &Planned::new(), &Source::open(&source)?)?;
        Ok(plan.changes.is_empty() && plan.formulas.is_empty() && plan.fonts.is_empty())
    }

    /// What the adopted document `id` holds that import does not give again:
    /// edits not written to its original (`edits`), a structure interpretation
    /// someone recorded (`structure`), a review of it as it is (`review`), a
    /// formation by an actor (`formation`) and registry records citing it
    /// (`registry`). Nothing for an original adopted as extracted, or not
    /// adopted.
    pub(super) fn work_of_adopted(&self, id: &str) -> Result<Vec<&'static str>> {
        let dir = self.document(id)?;
        if !dir.join("document.yml").is_file() {
            return Ok(vec![]);
        }
        let formation = self.formation(&dir)?.0;
        let mut work = vec![];
        work.extend(self.changed_since(&dir, &formation, "content")?);
        let journal = &read_mappings(&dir.join("mappings.yml"))?["interpretation"];
        if import::decided(journal) && import::interpreted(journal) && !work.contains(&"structure")
        {
            work.push("structure");
        }
        if self.current_review(&dir)?.is_some() {
            work.push("review");
        }
        if !adoption::formed_by_arp(&formation) {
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
    ///
    /// Edits not written to an original are of its rows and cells, which no
    /// other version takes: `old` holding some is refused, and so is a
    /// document of `by` holding work that would make way for that of `old`.
    pub fn supersede(&self, old: &Path, by: &Path, how: &Supersession<'_>) -> Result<Value> {
        let (old_path, old) = self.resolve(old)?;
        let (by_path, by) = self.resolve(by)?;
        ensure!(
            old_path.is_file() && by_path.is_file(),
            "name two originals: the earlier version and the one that supersedes it"
        );
        ensure!(old != by, "{old} cannot supersede itself");
        let mut record = self.version_record()?;
        if let Some(current) = record.superseded.get(&old) {
            bail!(
                "{old} is superseded by {current} already; `{}` takes that back",
                suggest("documents supersede", &[&old], "--restore")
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
        ensure!(
            work.is_empty() || !self.entry("changes", &old)?.exists(),
            "{old} has a proposal, a change of its original not adopted, and holds work import does not give again ({}): whether to adopt it, discard it (documents discard) or leave the work of {old} behind (--discard) before {by} takes its place is the user's to choose; ask, and change nothing until they answer{}",
            work.join(", "),
            self.strays_discarded(&old)?
        );
        if work.contains(&"edits") {
            return Err(Self::edits_held(&old, &by, &work));
        }
        let strays = match work.is_empty() {
            true => None,
            false => self.strays_of_adopted(&old)?.0,
        };
        ensure!(
            strays.is_none(),
            "{old} has files put into .arp/documents/{old}/assets that no operation shows ({}), which {by} does not take: nothing was changed, as they would be lost. Move the files elsewhere and run the command again; to give them up with all other work of {old}, which the user is asked first, leave it behind with --discard",
            strays.unwrap_or_default()
        );
        let mut result = json!({"state":"superseded","document_id":old,"by":by});
        record.superseded.insert(old.clone(), by.clone());
        record.separate.remove(&old);
        if !work.is_empty() {
            let carried = self.carry_version(&old, &by, &by_path, &work, how, &record)?;
            for (key, value) in carried.as_object().into_iter().flatten() {
                result[key] = value.clone();
            }
            result["carried"] = json!(work);
            result["detail"] = json!(format!(
                "The document of {old} is now that of {by}, with its {}. It holds what {old} held until its proposal, the original of {by}, is adopted: `{}` shows what the version changed; check it, then adopt it.",
                work.join(", "),
                suggest("documents diff", &[&by], "--proposal")
            ));
            if self.entry("changes", &by)?.join("proposal.json").is_file() {
                result["proposal"] = json!(format!(".arp/changes/{by}"));
                result["next_actions"] = json!([
                    suggest("documents diff", &[&by], "--proposal"),
                    suggest("documents adopt", &[&by], ""),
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
        // Removed as an original of no document, which the record makes it.
        let removed = Transaction::run(&self.arp, |changes| {
            self.save_versions_with(changes, &record)?;
            held(&old)?
                .then(|| self.remove_records(changes, &old, false))
                .transpose()
        })
        .with_context(|| format!("{old} was not superseded: its document could not be removed"))?;
        if let Some((removed, ids)) = removed {
            self.forget_removed(&ids)?;
            for key in ["removed", "registry_entries", "workflows", "detail"] {
                if let Some(value) = removed.get(key) {
                    result[key] = value.clone();
                }
            }
        }
        if !held(&by)? {
            result["next_actions"] = json!([suggest(
                "documents import",
                &[&self.source_path(&by)?],
                "--adopt"
            )]);
        }
        Ok(result)
    }

    /// The refusal to supersede `old`, which holds `work` with edits not
    /// written to its original, by `by`.
    fn edits_held(old: &str, by: &str, work: &[&str]) -> anyhow::Error {
        let list = suggest("documents export", &[old], "");
        let others: Vec<&str> = work.iter().filter(|w| **w != "edits").copied().collect();
        let others = match others.is_empty() {
            true => String::new(),
            false => format!(", with its other work ({}),", others.join(", ")),
        };
        Rejection(json!({"code":"edits_not_written",
            "message":format!(
                "the document of {old} holds edits not written to its original, which {by} does not take: nothing was changed, as they would be lost. `{list}` lists them. What becomes of them is the user's to choose; ask, and change nothing until they answer: write them to the original of {old} (documents export with --reviewer and --out, then documents apply) and supersede it then, or leave them behind{others} with --discard; those still wanted in {by} are made there again"
            ),
            "work":work,"next_actions":[list]}))
        .into()
    }

    /// Makes the document of `old`, which holds work, the document of `by`,
    /// and imports the original of `by` at `by_path` as its proposal.
    /// Returns what the import says of the structure it carried and of the
    /// rows and columns it aligned, with `record` saved as the record of the
    /// versions. Nothing changes when it fails.
    fn carry_version(
        &self,
        old: &str,
        by: &str,
        by_path: &Path,
        work: &[&str],
        how: &Supersession<'_>,
        record: &Record,
    ) -> Result<Value> {
        let format = |id: &str| import::extension(Path::new(id));
        ensure!(
            format(old) == format(by),
            "{old} holds work, which a version in another format ({by}) does not take; --discard leaves it behind"
        );
        let theirs = self.work_of(by)?;
        ensure!(
            theirs.is_empty(),
            "both versions hold work ({old}: {}; {by}: {}), and one document cannot hold both; --discard leaves that of {old} behind",
            work.join(", "),
            theirs.join(", ")
        );
        let ids = BTreeSet::from([old.to_owned(), by.to_owned()]);
        crate::workflow::ensure_no_open_run(&self.root, &ids, "supersede")?;
        // What the current version was imported as holds no work and makes
        // way.
        let mut replaced = false;
        let (imported, relocated) = Transaction::run(&self.arp, |changes| {
            for area in ["documents", "changes"] {
                let dir = under(&self.arp, &format!("{area}/{by}"))?;
                if dir.exists() {
                    changes.remove(&dir, "set the document of the current version aside")?;
                    replaced = true;
                }
            }
            let (_, relocated) =
                self.relocate_records(changes, old, by, how.actor, how.reason, true)?;
            let imported = self.import_version(changes, by_path, by).with_context(|| {
                format!("{old} was not superseded: {by} could not be imported as its later version")
            })?;
            if self.entry("changes", by)?.join("proposal.json").is_file() {
                // Nobody formed the later version's extraction: it is recorded
                // as formed by supersede, as apply records its own, so adopt
                // takes it with no record. Agents met record's --prompt file
                // for a proposal they had not formed.
                self.record_formed_by_arp(by, "supersede")?;
            }
            self.save_versions_with(changes, record)?;
            Ok((imported, relocated))
        })?;
        self.forget_relocated(old, by, &relocated)?;
        if replaced {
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

    /// Takes back that `old` is superseded: it is an original to import
    /// again. `old` is its document ID or its path, which need not exist.
    pub fn restore_version(&self, old: &str) -> Result<Value> {
        let mut record = self.version_record()?;
        let id = if record.superseded.contains_key(old) {
            old.to_owned()
        } else {
            self.resolve(Path::new(old))
                .map(|(_, id)| id)
                .unwrap_or_else(|_| old.to_owned())
        };
        let Some(by) = record.superseded.remove(&id) else {
            bail!("{id} is not superseded; documents versions lists the originals that are");
        };
        self.save_versions(&record)?;
        let mut result = json!({"state":"restored","document_id":id,"was_superseded_by":by});
        if self.original(&self.source_path(&id)?)?.is_some() {
            result["next_actions"] = json!([suggest(
                "documents import",
                &[&self.source_path(&id)?],
                "--adopt"
            )]);
        }
        Ok(result)
    }

    /// Records that the documents `ids` are documents of their own, though
    /// their names are those of versions of another: they are no
    /// candidates from then on.
    pub fn separate_versions(&self, ids: &[String]) -> Result<Value> {
        let mut record = self.version_record()?;
        let mut marked = vec![];
        for id in ids {
            let (path, id) = self.resolve(Path::new(id))?;
            ensure!(path.is_file(), "name originals, not folders: {id}");
            self.ensure_included(&id)?;
            if record.separate.insert(id.clone()) {
                marked.push(id);
            }
        }
        self.save_versions(&record)?;
        Ok(
            json!({"state":if marked.is_empty() { "unchanged" } else { "separated" },"separate":marked}),
        )
    }

    /// Records that each of the originals `ids` was made from the one before
    /// it: the versions of a document kept in one line, or a part of them. A
    /// version put between a branch and the one that merged it takes the place
    /// of that branch there.
    pub fn order_versions(&self, ids: &[String]) -> Result<Value> {
        let order = self.versions_named(ids)?;
        ensure!(
            order.len() > 1,
            "name the versions of one document from the earliest to the latest: two or more originals"
        );
        let mut record = self.version_record()?;
        // As the pairs before leave it: what a merge was made from is looked
        // for among the versions the one before it comes from by now.
        let mut known = self.version_record()?;
        let mut made: Vec<(String, Vec<String>)> = vec![];
        for pair in order.windows(2) {
            let (base, version) = (&pair[0], &pair[1]);
            let earlier = known.made_from.get(version);
            // One that merged it with others stays as it is.
            if earlier.is_some_and(|from| from.contains(base)) {
                continue;
            }
            let from = match earlier {
                Some(earlier) if earlier.len() > 1 => {
                    known.with_later_base(earlier.clone(), base)?
                }
                _ => vec![base.clone()],
            };
            known.made_from.insert(version.clone(), from.clone());
            made.push((version.clone(), from));
        }
        self.record_made_from(&mut record, made, &order[order.len() - 1])
    }

    /// Records that the original `id` was made from the originals `from`: one,
    /// or the latest of each branch it merged.
    pub fn made_from(&self, id: &str, from: &[String]) -> Result<Value> {
        let named = [&[id.to_owned()], from].concat();
        let mut from = self.versions_named(&named)?;
        let id = from.remove(0);
        ensure!(
            !from.is_empty(),
            "name the versions {id} was made from with --from"
        );
        let mut record = self.version_record()?;
        for base in &from {
            let earlier = record.descent(base)?;
            let known = earlier
                .iter()
                .find(|version| version.id != *base && from.contains(&version.id));
            if let Some(known) = known {
                bail!(
                    "{base} came from {} already: name only the latest version of each branch {id} merged",
                    known.id
                );
            }
        }
        let made = match record.made_from.get(&id) == Some(&from) {
            true => vec![],
            false => vec![(id.clone(), from)],
        };
        self.record_made_from(&mut record, made, &id)
    }

    /// The version `id` of a descent with no original, and what to do: put
    /// back, it is read again; else nothing may be left out unseen.
    pub(super) fn version_missing(&self, id: &str) -> Result<String> {
        let record = self.version_record()?;
        let mut bases = record.made_from.values().flatten();
        if bases.any(|base| base == id) {
            return Ok(format!(
                "{id}, a version recorded as one others were made from, is missing: put it back, or record what those were made from without it with documents versions --made <version> --from <base>..."
            ));
        }
        let from = record.made_from.get(id).into_iter().flatten();
        let histories: Vec<String> = from
            .map(|base| format!("`{}`", suggest("documents history", &[base], "")))
            .collect();
        Ok(format!(
            "{id} is recorded as a version, but its original is missing: put it back, read the history up to what it was made from with {}, or take its record back with `{}`",
            histories.join(" or "),
            suggest("documents versions", &[], &option("--forget", id))
        ))
    }

    /// The document IDs of originals named as versions of one document.
    fn versions_named(&self, ids: &[String]) -> Result<Vec<String>> {
        let mut named: Vec<String> = vec![];
        for id in ids {
            let (path, id) = self.resolve(Path::new(id))?;
            ensure!(path.is_file(), "name originals, not folders: {id}");
            ensure!(!named.contains(&id), "{id} is given twice");
            self.ensure_comparable(&path, &id)?;
            named.push(id);
        }
        ensure_one_application(&named)?;
        Ok(named)
    }

    /// Records what each of the versions `made` was made from. One recorded
    /// before that a version would no longer come from is lost unseen: that is
    /// refused while its original is there.
    fn record_made_from(
        &self,
        record: &mut Record,
        made: Vec<(String, Vec<String>)>,
        latest: &str,
    ) -> Result<Value> {
        let mut replaced = vec![];
        for (id, from) in &made {
            if let Some(earlier) = record.made_from.insert(id.clone(), from.clone()) {
                replaced.push((id, earlier));
            }
        }
        for (id, _) in &made {
            record.descent(id)?;
        }
        for (id, earlier) in replaced {
            let now = record.descent(id)?;
            for lost in earlier {
                if now.iter().any(|version| version.id == lost) {
                    continue;
                }
                ensure!(
                    self.original(&self.source_path(&lost)?)?.is_none(),
                    "{id} is recorded as made from {lost}, which this leaves out: name it too, or, for a version made of several branches, name the latest of each with `{}`. When one of the versions named was itself made from {lost}, record that first with `{}`, then run this command again. A wrong record is taken back with `{}`",
                    suggest(
                        "documents versions",
                        &[],
                        &format!("{} --from <version>...", option("--made", id))
                    ),
                    suggest(
                        "documents versions",
                        &[],
                        &format!("{} <version>", option("--order", &lost))
                    ),
                    suggest("documents versions", &[], &option("--forget", id))
                );
                // It is gone, and nothing is told of it any more.
                if !record
                    .made_from
                    .values()
                    .flatten()
                    .any(|base| *base == lost)
                {
                    record.made_from.remove(&lost);
                }
            }
        }
        self.save_versions(record)?;
        let told: BTreeMap<&str, &Vec<String>> = record
            .descent(latest)?
            .iter()
            .filter_map(|version| record.made_from.get_key_value(&version.id))
            .map(|(id, from)| (id.as_str(), from))
            .collect();
        Ok(
            json!({"state":if made.is_empty() { "unchanged" } else { "recorded" },
            "made_from":told,
            "next_actions":[suggest("documents history", &[latest], "")]}),
        )
    }

    /// Takes back what is recorded of the versions the original `id` was made
    /// from. It need not exist.
    pub fn forget_made_from(&self, id: &str) -> Result<Value> {
        let mut record = self.version_record()?;
        let id = self.recorded_id(&record, id);
        let Some(from) = record.made_from.remove(&id) else {
            bail!(
                "nothing is recorded of what {id} was made from; documents versions lists the versions of which it is (made_from)"
            );
        };
        self.save_versions(&record)?;
        Ok(json!({"state":"forgotten","document_id":id,"was_made_from":from}))
    }

    /// The ID `id`, an ID or a path, names in what the record tells of the
    /// versions made from others.
    fn recorded_id(&self, record: &Record, id: &str) -> String {
        let mut bases = record.made_from.values().flatten();
        if record.made_from.contains_key(id) || bases.any(|known| known == id) {
            return id.to_owned();
        }
        let resolved = self.resolve(Path::new(id));
        resolved.map_or_else(|_| id.to_owned(), |(_, id)| id)
    }

    /// The versions the original `id` came from, and `id` last, with the
    /// others recorded of the document: later ones, and those of branches it
    /// does not hold.
    pub(super) fn version_descent(&self, id: &str) -> Result<(Vec<Descent>, Vec<String>)> {
        let record = self.version_record()?;
        let id = self.recorded_id(&record, id);
        let descent = record.descent(&id)?;
        let others = record.others(&id, &descent);
        if descent.len() == 1 && others.is_empty() {
            // A name mistyped is told as one, not as one unrecorded.
            self.resolve(Path::new(&id))?;
            bail!(
                "nothing is recorded of the versions {id} was made from: name the originals from the earliest to the latest, or record them with documents versions --order <earliest>... <latest>, and a version made of two branches with documents versions --made <version> --from <base>.... Their names and dates do not settle it: ask the user unless they said"
            );
        }
        Ok((descent, others))
    }

    /// What a reply that names the documents `ids` tells of the versions
    /// recorded of them, where it names `least` or more of one document: a
    /// reader takes their order from the names otherwise. None without one.
    pub fn version_histories(&self, ids: &[String], least: usize) -> Result<Option<Value>> {
        let record = self.version_record()?;
        let mut left: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
        if record.made_from.is_empty() {
            return Ok(None);
        }
        let near = record.near();
        let bases: BTreeSet<&str> = record
            .made_from
            .values()
            .flatten()
            .map(String::as_str)
            .collect();
        let mut histories = vec![];
        while let Some(id) = left.pop_first() {
            if !near.contains_key(id) {
                continue;
            }
            let versions = together(&near, id);
            let named = 1 + versions.iter().filter(|id| left.remove(**id)).count();
            if named < least {
                continue;
            }
            let latest = versions.iter().filter(|id| !bases.contains(**id));
            histories.extend(latest.map(|id| suggest("documents history", &[id], "")));
        }
        if histories.is_empty() {
            return Ok(None);
        }
        histories.truncate(HISTORIES);
        Ok(Some(json!({"detail":HISTORY_DETAIL,"commands":histories})))
    }

    /// The record of the versions as a move of `from` to `to` leaves it,
    /// with where it is kept, when the move changes it: the originals
    /// below a folder move with it, superseded or not.
    pub(super) fn versions_moved(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Option<(PathBuf, Vec<u8>)>> {
        let record = self.version_record()?;
        let moved = |id: &String| match id.strip_prefix(from) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{to}{rest}"),
            _ => id.clone(),
        };
        let superseded = record.superseded.iter();
        let made_from = record.made_from.iter();
        let after = Record {
            superseded: superseded
                .map(|(old, by)| (moved(old), moved(by)))
                .collect(),
            separate: record.separate.iter().map(moved).collect(),
            made_from: made_from
                .map(|(id, from)| (moved(id), from.iter().map(moved).collect()))
                .collect(),
        };
        if after == record {
            return Ok(None);
        }
        let bytes = self
            .stored_versions(&after)?
            .context("a record of versions holds one")?;
        Ok(Some((under(&self.root, VERSIONS)?, bytes)))
    }

    /// The originals at or below `source` (the sources folder without one)
    /// that look like versions of one document (`candidates`), and the
    /// originals superseded (`superseded`), each with the document that
    /// supersedes it, and the versions recorded as made from others
    /// (`made_from`).
    pub fn versions(&self, source: Option<&Path>) -> Result<Value> {
        let sources = self.sources()?;
        let (dir, scope) = self.resolve(source.unwrap_or(&sources))?;
        ensure!(dir.is_dir(), "name a folder of the sources: {scope}");
        if !scope.is_empty() {
            import::usable_name(&scope)?;
        }
        let originals = self.originals_below(&dir)?.files;
        let ids: Vec<String> = originals.into_iter().map(|(_, id)| id).collect();
        let within = |id: &str| {
            scope.is_empty()
                || id
                    .strip_prefix(scope.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        let mut superseded = vec![];
        let record = self.version_record()?;
        for (old, by) in record.superseded {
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
        let mut made_from = vec![];
        for (id, from) in record.made_from {
            if !within(&id) && !from.iter().any(|id| within(id)) {
                continue;
            }
            let mut missing = vec![];
            for id in [&id].into_iter().chain(&from) {
                if self.original(&self.source_path(id)?)?.is_none() {
                    missing.push(id.clone());
                }
            }
            let mut entry = json!({"document_id":id,"made_from":from});
            if !missing.is_empty() {
                entry["missing"] = json!(missing);
            }
            made_from.push(entry);
        }
        Ok(
            json!({"candidates":self.version_candidates(&ids)?,"superseded":superseded,"made_from":made_from}),
        )
    }

    /// The groups among the originals `ids` that look like versions of one
    /// document: originals of one format whose paths differ only in what
    /// marks a version, with those markers. A group whose names differ in
    /// dates alone (`basis: date`) is listed when the imported ones write
    /// mostly the same; `similarity` is the least share of lines two of a
    /// group's imported originals next to each other have in common.
    /// Originals marked separate are left out.
    pub(super) fn version_candidates(&self, ids: &[String]) -> Result<Vec<Value>> {
        let separate = self.version_record()?.separate;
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
            let entries = left_out.entries(&dir)?;
            for folder in entries.folders {
                let name = folder.file_name().unwrap().to_string_lossy().into_owned();
                if version_folder(&name).is_some() {
                    pending.push((folder, depth));
                } else if key.0.get(depth) == Some(&name) {
                    pending.push((folder, depth + 1));
                }
            }
            if depth == key.0.len() {
                ids.extend(entries.files.into_iter().map(|(_, id)| id));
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

/// The most histories a reply names: `documents versions` lists every record.
const HISTORIES: usize = 5;

/// What a reply says of the versions recorded of the documents it names.
const HISTORY_DETAIL: &str = "Recorded as versions of one document, each with the one it was made from; their names do not tell the order. documents history tells which version changed what, and with --by row in which versions a row was added, changed or removed.";

/// What a response says of the candidates it lists.
pub const CANDIDATES_DETAIL: &str = "version_candidates: originals named as versions of one document, all imported as documents. To compare them or keep their change history, leave them as they are: documents compare, or documents versions --order <earliest>... <latest>, then documents history. To leave earlier ones out of searches, ask the user which is current unless they said; then documents supersede <earlier> --by <current>, or documents versions --separate <ID>... for documents of their own.";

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

    fn record(made: &[(&str, &[&str])]) -> Record {
        let made = made.iter().map(|(id, from)| {
            let from = from.iter().map(|id| (*id).to_owned());
            ((*id).to_owned(), from.collect())
        });
        Record {
            made_from: made.collect(),
            ..Record::default()
        }
    }

    #[test]
    fn a_version_follows_those_it_was_made_from_a_branch_at_a_time() {
        let record = record(&[
            ("a1", &["o"]),
            ("a2", &["a1"]),
            ("b1", &["o"]),
            ("c", &["b1", "a2"]),
            ("d", &["c"]),
            ("x", &["y"]),
        ]);
        let listed = |id: &str| -> Vec<(String, Vec<usize>)> {
            let listed = record.descent(id).unwrap().into_iter();
            listed.map(|version| (version.id, version.from)).collect()
        };
        let of = |id: &str, from: &[usize]| (id.to_owned(), from.to_vec());
        assert_eq!(
            listed("c"),
            [
                of("o", &[]),
                of("b1", &[0]),
                of("a1", &[0]),
                of("a2", &[2]),
                of("c", &[1, 3]),
            ]
        );
        assert_eq!(listed("a1"), [of("o", &[]), of("a1", &[0])]);
        let others = |id: &str| record.others(id, &record.descent(id).unwrap());
        assert_eq!(others("a1"), ["a2", "b1", "c", "d"]);
        assert!(others("d").is_empty());
        assert_eq!(others("y"), ["x"]);
    }

    #[test]
    fn a_reply_names_the_latest_versions_of_each_document_it_names_enough_of() {
        let project = test_project::Project::empty();
        let named = |ids: &[&str], least| {
            let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
            let told = project.store.version_histories(&ids, least).unwrap();
            told.map(|told| told["commands"].clone())
        };
        assert_eq!(named(&["a.md"], 1), None);
        for id in ["o.md", "a.md", "b.md", "x.md", "y.md", "alone.md"] {
            fs::write(project.temp.path().join("docs").join(id), "text\n").unwrap();
        }
        for (id, from) in [("a.md", "o.md"), ("b.md", "o.md"), ("y.md", "x.md")] {
            project.store.made_from(id, &[from.to_owned()]).unwrap();
        }
        let of = |ids: &[&str]| {
            let commands = ids.iter().map(|id| format!("arp4 documents history {id}"));
            Some(commands.collect::<Value>())
        };
        assert_eq!(named(&["o.md", "alone.md"], 1), of(&["a.md", "b.md"]));
        assert_eq!(named(&["o.md", "x.md"], 2), None);
        assert_eq!(named(&["y.md", "a.md", "b.md"], 2), of(&["a.md", "b.md"]));
        assert_eq!(named(&["x.md", "a.md"], 1), of(&["a.md", "b.md", "y.md"]));
        assert_eq!(named(&["alone.md"], 1), None);
    }

    #[test]
    fn a_version_does_not_come_from_itself() {
        let record = record(&[("a", &["c"]), ("b", &["a"]), ("c", &["o", "b"])]);
        for id in ["a", "b", "c"] {
            let error = record.descent(id).unwrap_err().to_string();
            assert!(error.contains("from itself"), "{error}");
        }
        assert_eq!(record.descent("o").unwrap().len(), 1);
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
