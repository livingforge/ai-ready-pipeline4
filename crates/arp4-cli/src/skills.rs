//! The skills and custom agents arp4 bundles, installed into a project for
//! the hosts that read them, and brought in step with this build.
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

/// The hosts `skills install --agent` adds.
#[derive(Clone, Copy, ValueEnum)]
pub enum Agent {
    All,
    Claude,
    Github,
    Codex,
    None,
}

impl Agent {
    fn hosts(self) -> &'static [Host] {
        match self {
            Agent::All => &Host::ALL,
            Agent::Claude => &[Host::Claude],
            Agent::Github => &[Host::Github],
            Agent::Codex => &[Host::Codex],
            Agent::None => &[],
        }
    }
}

/// A host that reads skills and custom agents from folders of the project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Host {
    Claude,
    Github,
    Codex,
}

impl Host {
    pub const ALL: [Host; 3] = [Host::Claude, Host::Github, Host::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Host::Claude => "claude",
            Host::Github => "github",
            Host::Codex => "codex",
        }
    }

    /// The folders the host reads skills and agents from. Below them, what
    /// begins with `arp4` is arp4's.
    fn folders(self) -> [&'static str; 2] {
        match self {
            Host::Claude => [".claude/skills/", ".claude/agents/"],
            Host::Github => [".github/skills/", ".github/agents/"],
            Host::Codex => [".agents/skills/", ".codex/agents/"],
        }
    }

    fn holds(self, path: &str) -> bool {
        self.folders().iter().any(|folder| path.starts_with(folder))
    }
}

pub struct Asset<'a> {
    pub path: &'a str,
    pub body: &'a [u8],
}

pub fn bundled() -> Vec<Asset<'static>> {
    include!(concat!(env!("OUT_DIR"), "/bundled_assets.rs"))
}

/// SHA-256 of `bytes` with CRLF read as LF: a checkout that converts line
/// endings does not make a file an edit.
pub fn skill_hash(bytes: &[u8]) -> String {
    if !bytes.contains(&b'\r') {
        return format!("{:x}", Sha256::digest(bytes));
    }
    let normalized: Vec<u8> = bytes
        .iter()
        .enumerate()
        .filter(|(i, b)| !(**b == b'\r' && bytes.get(i + 1) == Some(&b'\n')))
        .map(|(_, b)| *b)
        .collect();
    format!("{:x}", Sha256::digest(normalized))
}

/// One hash for all the files this build bundles: the record of a project
/// whose skills are in step with this build holds it.
pub fn bundle_hash() -> String {
    hash_of(&bundled())
}

/// Whether some build bundled a file of this content before the files were
/// installed by arp4 itself: users copied the folders of a checkout over
/// their project, and nothing recorded what was copied. The list is fixed;
/// files installed since are told by the project's record. Kept until 1.0.0.
fn shipped(hash: &str) -> bool {
    crate::migrate::shipped_skill(hash)
}

const RECORD: &str = ".arp/skills.json";
/// The record of installations before `.arp/skills.json`, removed.
const OLD_RECORD: &str = ".arp/installed-skills.json";
const LOCK: &str = ".arp/skills.lock";

// Reject junctions as well as symbolic links, including links which point inside root.
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn checked(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for component in Path::new(relative).components() {
        let Component::Normal(name) = component else {
            bail!("invalid relative path: {relative}")
        };
        path.push(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if is_link(&meta) => bail!("skill path contains a link: {}", path.display()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(path)
}

fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let (mut staged, path) = crate::data::beside(path)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged.persist(path).map_err(|e| e.error)?;
    Ok(())
}

struct Lock {
    path: PathBuf,
    file: Option<fs::File>,
}
impl Drop for Lock {
    fn drop(&mut self) {
        drop(self.file.take());
        let _ = fs::remove_file(&self.path);
    }
}

/// What bringing the skills of a project in step with this build changes,
/// or changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sync {
    /// The hosts whose files are kept in step: those the project has files
    /// of and those added.
    pub hosts: Vec<Host>,
    /// The files this build bundles for those hosts.
    pub files: usize,
    /// Files written: missing or of an earlier build.
    pub written: Vec<String>,
    /// Files no longer bundled, removed.
    pub removed: Vec<String>,
    /// Files edited in the project, copied to `backup` before they were
    /// replaced or removed.
    pub backed_up: Vec<String>,
    /// The folder the edited files were copied to, from the project root.
    pub backup: Option<String>,
}

impl Sync {
    /// The members of a response that tell what changed.
    pub fn report(&self) -> Value {
        let mut report = json!({
            "hosts": self.hosts.iter().map(|host| host.name()).collect::<Vec<_>>(),
            "files": self.files,
        });
        for (key, list) in [
            ("written", &self.written),
            ("removed", &self.removed),
            ("backed_up", &self.backed_up),
        ] {
            if !list.is_empty() {
                report[key] = json!(list);
            }
        }
        if let Some(backup) = &self.backup {
            report["backup"] = json!(backup);
        }
        report
    }
}

/// A file to change: its path, what it held (None: no file) and what it is
/// to hold (None: removed).
type Change = (PathBuf, Option<Vec<u8>>, Option<Vec<u8>>);

struct Plan {
    sync: Sync,
    changes: Vec<Change>,
}

/// The arp4 files below the folders of `host`, by path from `root`, with
/// their bytes.
fn installed(root: &Path, host: Host, found: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    fn walk(path: &Path, relative: String, found: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if is_link(&meta) {
            bail!("skill path contains a link: {}", path.display());
        }
        if meta.is_dir() {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|name| anyhow::anyhow!("file name is not Unicode: {name:?}"))?;
                walk(&entry.path(), format!("{relative}/{name}"), found)?;
            }
        } else {
            let bytes =
                fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
            found.insert(relative, bytes);
        }
        Ok(())
    }
    for folder in host.folders() {
        let directory = checked(root, folder)?;
        if !directory.is_dir() {
            continue;
        }
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with("arp4") {
                walk(&entry.path(), format!("{folder}{name}"), found)?;
            }
        }
    }
    Ok(())
}

/// The record of the files installed: the file as it is, and by path the
/// hashes of the files as written.
struct Record {
    bytes: Vec<u8>,
    files: BTreeMap<String, String>,
}

fn recorded(root: &Path) -> Result<Option<Record>> {
    let path = checked(root, RECORD)?;
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(&path)?;
    let record: Value = serde_json::from_slice(&bytes).context("invalid skill record")?;
    crate::data::validate("skills-record", &record).context("invalid skill record")?;
    let files = serde_json::from_value(record["files"].clone())?;
    Ok(Some(Record { bytes, files }))
}

/// A folder for the edited files of this run, below `.arp/backup/`, named by
/// the time in UTC.
fn backup_folder(root: &Path) -> Result<String> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    let (year, month, day) = crate::excel::number_format::civil(seconds.div_euclid(86_400));
    let time = seconds.rem_euclid(86_400);
    let stamp = format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    );
    let mut name = format!(".arp/backup/skills-{stamp}");
    let mut n = 1;
    while checked(root, &name)?.exists() {
        n += 1;
        name = format!(".arp/backup/skills-{stamp}-{n}");
    }
    Ok(name)
}

/// What brings the skills of the project at `root` in step with `assets`:
/// the hosts it has files of, and `added`, get every file bundled for them;
/// arp4's files no longer bundled are removed. A file the record or
/// `shipped` does not know is an edit and is copied to a backup first.
fn plan(
    root: &Path,
    assets: &[Asset<'_>],
    shipped: &dyn Fn(&str) -> bool,
    added: &[Host],
) -> Result<Plan> {
    let record = recorded(root)?;
    let mut found = BTreeMap::new();
    let mut hosts = BTreeSet::new();
    for host in Host::ALL {
        let before = found.len();
        installed(root, host, &mut found)?;
        if found.len() > before || added.contains(&host) {
            hosts.insert(host);
        }
    }
    let known = |path: &str, hash: &str| {
        record
            .as_ref()
            .is_some_and(|record| record.files.get(path).is_some_and(|h| h == hash))
            || shipped(&hash[..16])
    };
    let mut sync = Sync {
        hosts: hosts.iter().copied().collect(),
        ..Sync::default()
    };
    let mut changes = Vec::new();
    let mut backups = Vec::new();
    let mut files = BTreeMap::new();
    let selected: Vec<_> = assets
        .iter()
        .filter(|asset| hosts.iter().any(|host| host.holds(asset.path)))
        .collect();
    for asset in &selected {
        let hash = skill_hash(asset.body);
        files.insert(asset.path.to_owned(), json!(hash));
        let target = checked(root, asset.path)?;
        let existing = found.remove(asset.path);
        if target.exists() && existing.is_none() {
            bail!("not a file: {}", target.display());
        }
        match existing {
            Some(bytes) if skill_hash(&bytes) == hash => continue,
            Some(bytes) => {
                if !known(asset.path, &skill_hash(&bytes)) {
                    backups.push((asset.path.to_owned(), bytes.clone()));
                }
                changes.push((target, Some(bytes), Some(asset.body.to_vec())));
            }
            None => changes.push((target, None, Some(asset.body.to_vec()))),
        }
        sync.written.push(asset.path.to_owned());
    }
    // arp4's files the hosts hold that no asset is: of an earlier build, or
    // the user's under arp4's names.
    for (path, bytes) in found {
        if !hosts.iter().any(|host| host.holds(&path)) {
            continue;
        }
        if !known(&path, &skill_hash(&bytes)) {
            backups.push((path.clone(), bytes.clone()));
        }
        changes.push((checked(root, &path)?, Some(bytes), None));
        sync.removed.push(path);
    }
    if !backups.is_empty() {
        let folder = backup_folder(root)?;
        for (path, bytes) in backups {
            let target = checked(root, &format!("{folder}/{path}"))?;
            // Copies come first: nothing is replaced or removed before its
            // copy is made.
            changes.insert(0, (target, None, Some(bytes)));
            sync.backed_up.push(path);
        }
        sync.backup = Some(folder);
    }
    let old = record.map(|record| record.bytes);
    let new = (!hosts.is_empty()).then(|| {
        let mut bytes = serde_json::to_vec_pretty(&json!({
            "schema_version": "1",
            "bundle": hash_of(assets),
            "files": files,
        }))
        .expect("JSON value");
        bytes.push(b'\n');
        bytes
    });
    if old != new {
        changes.push((checked(root, RECORD)?, old, new));
    }
    let old_record = checked(root, OLD_RECORD)?;
    if old_record.is_file() {
        changes.push((old_record.clone(), Some(fs::read(&old_record)?), None));
    }
    sync.files = selected.len();
    sync.written.sort();
    sync.removed.sort();
    sync.backed_up.sort();
    Ok(Plan { sync, changes })
}

/// [`bundle_hash`] of `assets`.
fn hash_of(assets: &[Asset<'_>]) -> String {
    let mut sorted: Vec<_> = assets.iter().collect();
    sorted.sort_by_key(|asset| asset.path);
    let mut digest = Sha256::new();
    for asset in sorted {
        digest.update(asset.path.as_bytes());
        digest.update(b"\0");
        digest.update(skill_hash(asset.body).as_bytes());
        digest.update(b"\n");
    }
    format!("{:x}", digest.finalize())
}

/// Writes the changes of `plan`, each file whole; on a failure, puts back
/// what was written before it.
fn apply(root: &Path, changes: &[Change]) -> Result<()> {
    for (index, (path, _, body)) in changes.iter().enumerate() {
        let applied = match body {
            Some(body) => replace(path, body),
            None => fs::remove_file(path).map_err(anyhow::Error::from),
        };
        if let Err(error) = applied {
            let mut rollback_errors = Vec::new();
            for (previous, original, _) in changes[..index].iter().rev() {
                let restored = match original {
                    Some(bytes) => replace(previous, bytes),
                    None => fs::remove_file(previous).map_err(anyhow::Error::from),
                };
                if let Err(restore_error) = restored {
                    rollback_errors.push(format!("{}: {restore_error}", previous.display()));
                }
            }
            for (path, _, _) in &changes[..=index] {
                crate::data::remove_empty_directories(path.parent().unwrap(), root);
            }
            bail!("installation failed: {error}; rollback errors: {rollback_errors:?}");
        }
    }
    for (path, _, body) in changes {
        if body.is_none() {
            crate::data::remove_empty_directories(path.parent().unwrap(), root);
        }
    }
    Ok(())
}

/// Brings the skills of the project at `root` in step with `assets`, adding
/// the hosts `added`; with `write` false only tells what it would change.
fn run(
    root: &Path,
    assets: &[Asset<'_>],
    shipped: &dyn Fn(&str) -> bool,
    added: &[Host],
    write: bool,
) -> Result<Sync> {
    let root = crate::data::canonicalize(root).context("cannot resolve project root")?;
    let planned = plan(&root, assets, shipped, added)?;
    if !write || planned.changes.is_empty() {
        return Ok(planned.sync);
    }
    let lock_path = checked(&root, LOCK)?;
    fs::create_dir_all(lock_path.parent().unwrap())?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .context("cannot acquire skill installation lock; another installation may be running")?;
    let lock = Lock {
        path: lock_path,
        file: Some(file),
    };
    // Planned again under the lock: another run may have changed the files.
    let outcome = plan(&root, assets, shipped, added)
        .and_then(|planned| apply(&root, &planned.changes).map(|()| planned.sync));
    drop(lock);
    crate::data::remove_empty_directories(&root.join(".arp"), &root);
    outcome
}

/// Installs the skills and agents of the hosts `agent` names into the
/// project at `root`, and brings those of the hosts it has already in step.
pub fn install(root: &Path, agent: Agent) -> Result<Sync> {
    if agent.hosts().is_empty() && !root.exists() {
        return Ok(Sync::default());
    }
    fs::create_dir_all(root)
        .with_context(|| format!("cannot create project directory: {}", root.display()))?;
    run(root, &bundled(), &shipped, agent.hosts(), true)
}

/// Brings the skills and agents of the project at `root` in step with this
/// build; with `write` false only tells what that would change.
pub fn upgrade(root: &Path, write: bool) -> Result<Sync> {
    run(root, &bundled(), &shipped, &[], write)
}

/// Whether the skills of the project at `root` are not those of this build.
/// A record of this build's files answers at once; without a record, the
/// files themselves are compared.
pub fn outdated(root: &Path) -> bool {
    let Ok(root) = crate::data::canonicalize(root) else {
        return false;
    };
    let Ok(record) = checked(&root, RECORD) else {
        return true;
    };
    // Read without its contract, which every command would load: upgrade
    // checks it.
    match fs::read(&record) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .map(|record| record["bundle"] != bundle_hash())
            .unwrap_or(true),
        // Without a record, the files decide: one to write or remove. A
        // record missing alone is not told.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            plan(&root, &bundled(), &shipped, &[])
                .map(|planned| !planned.sync.written.is_empty() || !planned.sync.removed.is_empty())
                .unwrap_or(false)
        }
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKILL: &str = ".github/skills/arp4/SKILL.md";
    const AGENT: &str = ".github/agents/arp4-worker.agent.md";

    fn assets() -> Vec<Asset<'static>> {
        vec![
            Asset {
                path: SKILL,
                body: b"skill 2\n",
            },
            Asset {
                path: AGENT,
                body: b"agent 2\n",
            },
            Asset {
                path: ".claude/skills/arp4/SKILL.md",
                body: b"skill 2\n",
            },
        ]
    }

    /// The contents of earlier builds: version 1 of each file.
    fn shipped(hash: &str) -> bool {
        [b"skill 1\n".as_slice(), b"agent 1\n", b"retired 1\n"]
            .iter()
            .any(|body| skill_hash(body)[..16] == *hash)
    }

    fn put(root: &Path, path: &str, body: &[u8]) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, body).unwrap();
    }

    fn sync(root: &Path, added: &[Host]) -> Sync {
        run(root, &assets(), &shipped, added, true).unwrap()
    }

    #[test]
    fn copied_folders_of_an_earlier_build_are_replaced_and_their_retired_files_removed() {
        // Folders copied over the project: no record of what was copied.
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(root, SKILL, b"skill 1\r\n");
        put(
            root,
            ".github/skills/arp4/references/retired.md",
            b"retired 1\n",
        );
        put(root, ".github/skills/other/SKILL.md", b"not arp4's\n");
        let synced = sync(root, &[]);
        assert_eq!(synced.hosts, [Host::Github]);
        assert_eq!(synced.written, [AGENT, SKILL]);
        assert_eq!(
            synced.removed,
            [".github/skills/arp4/references/retired.md"]
        );
        assert!(synced.backed_up.is_empty() && synced.backup.is_none());
        assert_eq!(fs::read(root.join(SKILL)).unwrap(), b"skill 2\n");
        assert!(!root.join(".github/skills/arp4/references").exists());
        assert_eq!(
            fs::read(root.join(".github/skills/other/SKILL.md")).unwrap(),
            b"not arp4's\n"
        );
        // Only the host the project had: Claude's file is not added.
        assert!(!root.join(".claude").exists());
        let record: Value = serde_json::from_slice(&fs::read(root.join(RECORD)).unwrap()).unwrap();
        assert_eq!(record["files"].as_object().unwrap().len(), 2);
        assert_eq!(record["bundle"], hash_of(&assets()));
        // In step: nothing more to change, and the record is not rewritten.
        let again = run(root, &assets(), &shipped, &[], false).unwrap();
        assert!(again.written.is_empty() && again.removed.is_empty());
        assert!(
            plan(root, &assets(), &shipped, &[])
                .unwrap()
                .changes
                .is_empty()
        );
    }

    #[test]
    fn edited_files_are_backed_up_before_they_are_replaced_or_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(root, SKILL, b"my skill\n");
        put(root, ".github/agents/arp4-mine.agent.md", b"my agent\n");
        let synced = sync(root, &[]);
        assert_eq!(synced.removed, [".github/agents/arp4-mine.agent.md"]);
        assert_eq!(
            synced.backed_up,
            [".github/agents/arp4-mine.agent.md", SKILL]
        );
        let backup = root.join(synced.backup.unwrap());
        assert!(backup.starts_with(root.join(".arp/backup")));
        assert_eq!(fs::read(backup.join(SKILL)).unwrap(), b"my skill\n");
        assert_eq!(
            fs::read(backup.join(".github/agents/arp4-mine.agent.md")).unwrap(),
            b"my agent\n"
        );
        assert_eq!(fs::read(root.join(SKILL)).unwrap(), b"skill 2\n");
        assert!(!root.join(".github/agents/arp4-mine.agent.md").exists());
    }

    #[test]
    fn the_record_tells_files_this_build_wrote_from_edits() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        sync(root, &[Host::Github]);
        // A later build bundles other contents, and retires the agent.
        let later = [Asset {
            path: SKILL,
            body: b"skill 3\n",
        }];
        let synced = run(root, &later, &|_| false, &[], true).unwrap();
        assert_eq!(synced.written, [SKILL]);
        assert_eq!(synced.removed, [AGENT]);
        assert!(synced.backed_up.is_empty());
        // An edit of a recorded file is backed up.
        put(root, SKILL, b"edited\n");
        let synced = run(root, &assets(), &|_| false, &[], true).unwrap();
        assert_eq!(synced.backed_up, [SKILL]);
    }

    #[test]
    fn added_hosts_are_installed_and_a_host_the_user_removed_stays_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let synced = sync(root, &[Host::Claude, Host::Github]);
        assert_eq!(synced.files, 3);
        fs::remove_dir_all(root.join(".claude")).unwrap();
        let synced = sync(root, &[]);
        assert_eq!(synced.hosts, [Host::Github]);
        assert!(!root.join(".claude").exists());
        let record: Value = serde_json::from_slice(&fs::read(root.join(RECORD)).unwrap()).unwrap();
        assert_eq!(record["files"].as_object().unwrap().len(), 2);
    }

    #[test]
    fn the_last_host_removed_takes_the_record_and_the_earlier_record_goes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        sync(root, &[Host::Github]);
        put(root, OLD_RECORD, b"{}");
        fs::remove_dir_all(root.join(".github")).unwrap();
        let synced = sync(root, &[]);
        assert!(synced.hosts.is_empty());
        assert!(!root.join(".arp").exists());
    }

    #[test]
    fn an_invalid_record_changes_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(root, SKILL, b"skill 1\n");
        put(root, RECORD, b"not JSON");
        assert!(run(root, &assets(), &shipped, &[], true).is_err());
        put(root, RECORD, br#"{"schema_version":"1","files":{}}"#);
        assert!(run(root, &assets(), &shipped, &[], true).is_err());
        assert_eq!(fs::read(root.join(SKILL)).unwrap(), b"skill 1\n");
        assert!(!root.join(LOCK).exists());
    }

    #[test]
    fn a_running_installation_holds_off_another() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(root, LOCK, b"another installer");
        assert!(run(root, &assets(), &shipped, &[Host::Github], true).is_err());
        assert_eq!(fs::read(root.join(LOCK)).unwrap(), b"another installer");
        assert!(!root.join(".github").exists());
        // Telling what would change takes no lock.
        let planned = run(root, &assets(), &shipped, &[Host::Github], false).unwrap();
        assert_eq!(planned.written.len(), 2);
    }

    #[test]
    fn the_list_of_earlier_builds_is_sorted_hashes() {
        let list = crate::migrate::SHIPPED_SKILLS;
        let lines: Vec<&str> = list.lines().collect();
        assert!(lines.len() > 600);
        assert!(lines.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(lines.iter().all(|line| {
            line.len() == 16
                && line
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }));
    }
}
