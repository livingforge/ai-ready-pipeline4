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

/// The custom agents `skills install --custom-agents` adds, by the work they
/// are delegated: a project that does not do the work has none of them in
/// the folder its host lists agents from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum CustomAgents {
    /// The worker and the independent reviewer of structure interpretation.
    Structure,
    /// The worker and the independent reviewer of a spec workflow.
    Spec,
}

impl CustomAgents {
    /// The set the agent in a file of this name is of.
    fn of(file: &str) -> Self {
        if file.starts_with("arp4-structure") {
            CustomAgents::Structure
        } else {
            CustomAgents::Spec
        }
    }
}

impl CustomAgents {
    /// The hosts of the project at `root` that have the custom agents of
    /// this set, each of them as a file.
    pub fn hosts(self, root: &Path) -> Vec<Host> {
        let assets = bundled();
        Host::ALL
            .into_iter()
            .filter(|host| {
                let mut files = assets
                    .iter()
                    .filter(|asset| host.custom_agents(asset.path) == Some(self))
                    .peekable();
                files.peek().is_some() && files.all(|asset| root.join(asset.path).is_file())
            })
            .collect()
    }
}

/// The shells the skill and custom agents give their commands for, chosen
/// with `skills install --shell` and kept in the record: a host that runs
/// one shell only reads its commands alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Powershell,
    Bash,
    #[default]
    Both,
}

impl Shell {
    pub fn name(self) -> &'static str {
        match self {
            Shell::Powershell => "powershell",
            Shell::Bash => "bash",
            Shell::Both => "both",
        }
    }

    /// The shell a record names; None: it names none, as a broken record or
    /// one written before a shell was chosen, and the default is taken.
    fn recorded(record: &[u8]) -> Option<Self> {
        let record: Value = serde_json::from_slice(record).ok()?;
        Shell::value_variants()
            .iter()
            .copied()
            .find(|shell| record["shell"] == shell.name())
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

    /// The set of custom agents the file at `path` is of; None: a file of
    /// the skill, or of another host.
    fn custom_agents(self, path: &str) -> Option<CustomAgents> {
        path.strip_prefix(self.folders()[1]).map(CustomAgents::of)
    }
}

/// A file arp4 bundles: its commands in the notation of
/// [`crate::shell_examples`], given for a shell by [`Asset::rendered`].
pub struct Asset<'a> {
    pub path: &'a str,
    pub body: &'a [u8],
}

impl Asset<'_> {
    /// The file as a project that chose `shell` holds it.
    pub fn rendered(&self, shell: Shell) -> Vec<u8> {
        let shells = match shell {
            Shell::Powershell => crate::shell_examples::Shells::PowerShell,
            Shell::Bash => crate::shell_examples::Shells::Bash,
            Shell::Both => crate::shell_examples::Shells::Both,
        };
        match std::str::from_utf8(self.body) {
            // The build rendered every manuscript once and refused a mistake.
            Ok(text) => crate::shell_examples::render(text, shells)
                .expect("bundled manuscripts render")
                .into_bytes(),
            Err(_) => self.body.to_vec(),
        }
    }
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
/// whose skills are in step with this build holds it, with the shell they are
/// given for.
pub fn bundle_hash() -> String {
    hash_of(&bundled())
}

const RECORD: &str = ".arp/skills.json";
use crate::migrate::OLD_SKILL_RECORD as OLD_RECORD;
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

/// What bringing the skills of a project in step with this build changes,
/// or changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sync {
    /// The hosts whose files are kept in step: those the project has files
    /// of and those added.
    pub hosts: Vec<Host>,
    /// The shell the commands are given for.
    pub shell: Shell,
    /// The files this build bundles for those hosts.
    pub files: usize,
    /// Files written: missing, or of another content than this build's,
    /// whether an earlier build's or an edit made in the project.
    pub written: Vec<String>,
    /// Files no longer bundled, removed. No copy of a file replaced or
    /// removed is kept: the project's Git holds what it was.
    pub removed: Vec<String>,
    /// Whether the record of the installed build is written, or an earlier
    /// build's removed.
    pub record: bool,
}

impl Sync {
    /// The members of a response that tell what changed.
    pub fn report(&self) -> Value {
        let mut report = json!({
            "hosts": self.hosts.iter().map(|host| host.name()).collect::<Vec<_>>(),
            "shell": self.shell.name(),
            "files": self.files,
        });
        for (key, list) in [("written", &self.written), ("removed", &self.removed)] {
            if !list.is_empty() {
                report[key] = json!(list);
            }
        }
        // Told where it is all that changes: it is written with the files.
        if self.record && self.written.is_empty() && self.removed.is_empty() {
            report["record"] = json!(true);
        }
        report
    }

    /// Whether anything changes.
    pub fn changes(&self) -> bool {
        self.record || self.changes_files()
    }

    fn changes_files(&self) -> bool {
        !self.written.is_empty() || !self.removed.is_empty()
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

/// The record of the build whose skills are installed, as the file is. Only
/// the shell is taken from it: a record of another content, an earlier
/// build's or a broken one, is written again.
fn recorded(root: &Path) -> Result<Option<Vec<u8>>> {
    let path = checked(root, RECORD)?;
    if !path.exists() {
        return Ok(None);
    }
    Ok(Some(fs::read(&path)?))
}

/// What brings the skills of the project at `root` in step with `assets`:
/// the hosts it has files of, and `added`, get every file of the skill
/// bundled for them; arp4's files no longer bundled are removed. Custom
/// agents are written for a host only where it has agents of their set
/// already, or where the host is added with the set among `agents`. The
/// commands are given for `shell`, or without it for the shell the record
/// names. A file edited in the project is replaced or removed like any other.
fn plan(
    root: &Path,
    assets: &[Asset<'_>],
    added: &[Host],
    agents: &[CustomAgents],
    shell: Option<Shell>,
) -> Result<Plan> {
    let record = recorded(root)?;
    let shell = shell
        .or_else(|| record.as_deref().and_then(Shell::recorded))
        .unwrap_or_default();
    let mut found = BTreeMap::new();
    let mut hosts = BTreeSet::new();
    for host in Host::ALL {
        let before = found.len();
        installed(root, host, &mut found)?;
        if found.len() > before || added.contains(&host) {
            hosts.insert(host);
        }
    }
    let mut sets = BTreeSet::new();
    for &host in &hosts {
        sets.extend(
            found
                .keys()
                .filter_map(|path| host.custom_agents(path))
                .map(|set| (host, set)),
        );
        if added.contains(&host) {
            sets.extend(agents.iter().map(|&set| (host, set)));
        }
    }
    let mut sync = Sync {
        hosts: hosts.iter().copied().collect(),
        shell,
        ..Sync::default()
    };
    let mut changes = Vec::new();
    let selected: Vec<_> = assets
        .iter()
        .filter(|asset| {
            hosts.iter().any(|&host| {
                host.holds(asset.path)
                    && host
                        .custom_agents(asset.path)
                        .is_none_or(|set| sets.contains(&(host, set)))
            })
        })
        .collect();
    for asset in &selected {
        let body = asset.rendered(shell);
        let hash = skill_hash(&body);
        let target = checked(root, asset.path)?;
        let existing = found.remove(asset.path);
        if target.exists() && existing.is_none() {
            bail!("not a file: {}", target.display());
        }
        match existing {
            Some(bytes) if skill_hash(&bytes) == hash => continue,
            Some(bytes) => changes.push((target, Some(bytes), Some(body))),
            None => changes.push((target, None, Some(body))),
        }
        sync.written.push(asset.path.to_owned());
    }
    // arp4's files the hosts hold that no asset is: of an earlier build, or
    // the user's under arp4's names.
    for (path, bytes) in found {
        if !hosts.iter().any(|host| host.holds(&path)) {
            continue;
        }
        changes.push((checked(root, &path)?, Some(bytes), None));
        sync.removed.push(path);
    }
    let files_changed = changes.len();
    let old = record;
    let new = (!hosts.is_empty()).then(|| {
        let mut bytes = serde_json::to_vec_pretty(&json!({
            "schema_version": "1",
            "bundle": hash_of(assets),
            "shell": shell.name(),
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
    sync.record = changes.len() > files_changed;
    sync.files = selected.len();
    sync.written.sort();
    sync.removed.sort();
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
/// the hosts `added` with the custom agents `agents`, their commands given for
/// `shell` (None: the recorded one); with `write` false only tells what it
/// would change.
fn run(
    root: &Path,
    assets: &[Asset<'_>],
    added: &[Host],
    agents: &[CustomAgents],
    shell: Option<Shell>,
    write: bool,
) -> Result<Sync> {
    let root = crate::data::project_folder(root)?;
    let planned = plan(&root, assets, added, agents, shell)?;
    if !write || planned.changes.is_empty() {
        return Ok(planned.sync);
    }
    let lock_path = checked(&root, LOCK)?;
    let lock = crate::project::lock(
        &lock_path,
        "another skill installation is running in this project; retry after it finishes; do not delete the lock file",
    )?;
    // Planned again under the lock: another run may have changed the files.
    let outcome = plan(&root, assets, added, agents, shell)
        .and_then(|planned| apply(&root, &planned.changes).map(|()| planned.sync));
    // A project left with no skills and no record keeps nothing in .arp/
    // for them, nor the lock.
    if !root.join(RECORD).exists() {
        crate::project::remove_lock(lock, &lock_path);
        crate::data::remove_empty_directories(&root.join(".arp"), &root);
    }
    outcome
}

/// Installs the skill of the hosts `agent` names into the project at `root`,
/// with the custom agents `agents`, and brings the skill and custom agents of
/// the hosts it has already in step. Their commands are given for `shell`;
/// None keeps the shell the project chose before, or gives both.
pub fn install(
    root: &Path,
    agent: Agent,
    agents: &[CustomAgents],
    shell: Option<Shell>,
) -> Result<Sync> {
    if agent.hosts().is_empty() && !root.exists() {
        return Ok(Sync::default());
    }
    fs::create_dir_all(root)
        .with_context(|| format!("cannot create project directory: {}", root.display()))?;
    run(root, &bundled(), agent.hosts(), agents, shell, true)
}

/// Brings the skills and agents of the project at `root` in step with this
/// build, for the shell it chose; with `write` false only tells what that
/// would change.
pub fn upgrade(root: &Path, write: bool) -> Result<Sync> {
    run(root, &bundled(), &[], &[], None, write)
}

/// Whether the skills of the project at `root` are not those of this build.
/// A record of this build's files answers at once. Without one the files of
/// the hosts and sets the project has decide, one to write or remove: a
/// record missing, or of a build whose other files differ, is not told.
pub fn outdated(root: &Path) -> bool {
    let Ok(root) = crate::data::canonicalize(root) else {
        return false;
    };
    let Ok(record) = checked(&root, RECORD) else {
        return true;
    };
    // Read without its contract, which every command would load: upgrade
    // checks it.
    let of_this_build = match fs::read(&record) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .is_ok_and(|record| record["bundle"] == bundle_hash()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => return true,
    };
    !of_this_build
        && plan(&root, &bundled(), &[], &[], None).is_ok_and(|planned| planned.sync.changes_files())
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

    fn put(root: &Path, path: &str, body: &[u8]) {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, body).unwrap();
    }

    /// Adds the hosts with the custom agents of a spec workflow.
    fn sync(root: &Path, added: &[Host]) -> Sync {
        run(root, &assets(), added, &[CustomAgents::Spec], None, true).unwrap()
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
        // The project had no custom agent: none is added.
        assert_eq!(synced.written, [SKILL]);
        assert!(!root.join(AGENT).exists());
        assert_eq!(
            synced.removed,
            [".github/skills/arp4/references/retired.md"]
        );
        assert_eq!(fs::read(root.join(SKILL)).unwrap(), b"skill 2\n");
        assert!(!root.join(".github/skills/arp4/references").exists());
        assert_eq!(
            fs::read(root.join(".github/skills/other/SKILL.md")).unwrap(),
            b"not arp4's\n"
        );
        // Only the host the project had: Claude's file is not added.
        assert!(!root.join(".claude").exists());
        let record: Value = serde_json::from_slice(&fs::read(root.join(RECORD)).unwrap()).unwrap();
        assert_eq!(
            record,
            json!({"schema_version": "1", "bundle": hash_of(&assets()), "shell": "both"})
        );
        crate::data::validate("skills-record", &record).unwrap();
        // In step: nothing more to change, and the record is not rewritten.
        let again = run(root, &assets(), &[], &[], None, false).unwrap();
        assert!(!again.changes());
        // A record alone behind is told as the one change.
        put(
            root,
            RECORD,
            br#"{"schema_version":"1","bundle":"0","shell":"both"}"#,
        );
        let behind = run(root, &assets(), &[], &[], None, true).unwrap();
        assert!(behind.changes() && !behind.changes_files());
        assert_eq!(behind.report()["record"], true);
        assert!(
            plan(root, &assets(), &[], &[], None)
                .unwrap()
                .changes
                .is_empty()
        );
    }

    #[test]
    fn edited_files_are_replaced_or_removed_without_a_copy() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(root, SKILL, b"my skill\n");
        put(root, ".github/agents/arp4-mine.agent.md", b"my agent\n");
        let synced = sync(root, &[]);
        assert_eq!(synced.removed, [".github/agents/arp4-mine.agent.md"]);
        assert_eq!(synced.written, [AGENT, SKILL]);
        assert!(!root.join(".arp/backup").exists());
        assert_eq!(fs::read(root.join(SKILL)).unwrap(), b"skill 2\n");
        assert!(!root.join(".github/agents/arp4-mine.agent.md").exists());
    }

    #[test]
    fn a_later_build_replaces_its_files_and_removes_those_it_retires() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        sync(root, &[Host::Github]);
        // A later build bundles other contents, and retires the agent.
        let later = [Asset {
            path: SKILL,
            body: b"skill 3\n",
        }];
        let synced = run(root, &later, &[], &[], None, true).unwrap();
        assert_eq!(synced.written, [SKILL]);
        assert_eq!(synced.removed, [AGENT]);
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
        assert!(root.join(RECORD).is_file() && root.join(AGENT).is_file());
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
    fn a_record_of_an_earlier_build_or_a_broken_one_is_written_again() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for record in [
            b"not JSON".as_slice(),
            br#"{"schema_version":"1","bundle":"0","files":{}}"#,
        ] {
            put(
                root,
                SKILL,
                b"skill 1
",
            );
            put(root, RECORD, record);
            let synced = run(root, &assets(), &[], &[], None, true).unwrap();
            assert_eq!(synced.written, [SKILL]);
            let record: Value =
                serde_json::from_slice(&fs::read(root.join(RECORD)).unwrap()).unwrap();
            crate::data::validate("skills-record", &record).unwrap();
            assert_free(root);
        }
    }

    /// The lock file of the installation at `root` is there, held by no
    /// process, and kept out of Git.
    fn assert_free(root: &Path) {
        let lock = fs::File::open(root.join(LOCK)).unwrap();
        lock.try_lock().unwrap();
        assert_eq!(
            fs::read(root.join(".arp/.gitignore")).unwrap(),
            b"/*.lock\n"
        );
    }

    #[test]
    fn the_commands_are_given_for_the_shell_chosen_until_another_is() {
        let assets = [Asset {
            path: SKILL,
            body: b"call {{run: arp4 x}}\n",
        }];
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let synced = run(root, &assets, &[Host::Github], &[], Some(Shell::Bash), true).unwrap();
        assert_eq!(synced.shell, Shell::Bash);
        assert_eq!(
            fs::read(root.join(SKILL)).unwrap(),
            b"call `./arp4.exe x`\n"
        );
        let record: Value = serde_json::from_slice(&fs::read(root.join(RECORD)).unwrap()).unwrap();
        assert_eq!(record["shell"], "bash");
        crate::data::validate("skills-record", &record).unwrap();
        // Without a shell, as upgrade runs, the recorded one is kept.
        let kept = run(root, &assets, &[Host::Github], &[], None, true).unwrap();
        assert_eq!(kept.shell, Shell::Bash);
        assert!(kept.written.is_empty());
        // Another shell chosen writes the files again.
        let both = run(root, &assets, &[], &[], Some(Shell::Both), true).unwrap();
        assert_eq!(both.written, [SKILL]);
        assert_eq!(
            fs::read(root.join(SKILL)).unwrap(),
            b"call PowerShell `.\\arp4.exe x`\xe3\x80\x81bash `./arp4.exe x`\n"
        );
        // A record that names no shell gives both.
        put(root, RECORD, br#"{"schema_version":"1","bundle":"0"}"#);
        let defaulted = run(root, &assets, &[], &[], None, false).unwrap();
        assert_eq!(defaulted.shell, Shell::Both);
        assert!(defaulted.written.is_empty());
    }

    #[test]
    fn a_running_installation_holds_off_another() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        put(root, LOCK, b"");
        let other = fs::File::open(root.join(LOCK)).unwrap();
        other.lock().unwrap();
        let error = run(root, &assets(), &[Host::Github], &[], None, true).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("another skill installation is running"),
            "{error}"
        );
        assert!(!root.join(".github").exists());
        // Telling what would change takes no lock.
        let planned = run(root, &assets(), &[Host::Github], &[], None, false).unwrap();
        assert_eq!(planned.written, [SKILL]);
        // Once the other installation ends, however it ends, its lock file
        // holds nothing.
        drop(other);
        let synced = run(root, &assets(), &[Host::Github], &[], None, true).unwrap();
        assert_eq!(synced.written, [SKILL]);
        assert_free(root);
    }

    #[test]
    fn custom_agents_are_written_where_asked_for_and_kept_where_the_project_has_them() {
        const STRUCTURE: &str = ".github/agents/arp4-structure-worker.agent.md";
        let mut assets = assets();
        assets.push(Asset {
            path: STRUCTURE,
            body: b"structure 2\n",
        });
        let run = |root: &Path, added: &[Host], agents: &[CustomAgents]| {
            run(root, &assets, added, agents, None, true).unwrap()
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        // Without a set, a host gets the skill alone.
        assert_eq!(run(root, &[Host::Github], &[]).written, [SKILL]);
        assert!(!root.join(".github/agents").exists());
        // One set asked for: the other is not written.
        let synced = run(root, &[Host::Github], &[CustomAgents::Structure]);
        assert_eq!(synced.written, [STRUCTURE]);
        assert!(!root.join(AGENT).exists());
        // In step afterwards without naming the set: an earlier build's agent
        // is replaced, and the set the project does not have is not added.
        put(root, STRUCTURE, b"structure 1\n");
        let synced = run(root, &[], &[]);
        assert_eq!(synced.written, [STRUCTURE]);
        assert!(!root.join(AGENT).exists());
        // A set the user removed stays removed, and a set is not written for
        // a host that is not added with it.
        fs::remove_file(root.join(STRUCTURE)).unwrap();
        let synced = run(root, &[Host::Claude], &[CustomAgents::Spec]);
        assert_eq!(synced.written, [".claude/skills/arp4/SKILL.md"]);
        assert!(!root.join(STRUCTURE).exists() && !root.join(AGENT).exists());
    }
}
