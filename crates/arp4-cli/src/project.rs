//! Repository-local configuration shared by document and specification commands.
use crate::agent_format::AgentFormat;
use crate::data::{read, under, write};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// The folder holding the originals, relative to the project root, of a
/// project made without naming one.
pub const DEFAULT_SOURCES: &str = "docs";

pub fn discover(start: &Path) -> Result<PathBuf> {
    let start = crate::data::canonicalize(start)?;
    for root in start.ancestors() {
        if under(root, ".arp/config.yml")?.is_file() {
            return Ok(root.to_owned());
        }
        if root.join(".git").exists() {
            break;
        }
    }
    anyhow::bail!("no .arp/config.yml found in this repository; run documents init")
}

pub fn open(root: &Path) -> Result<PathBuf> {
    let root = crate::data::project_folder(root)?;
    let config = read(&under(&root, ".arp/config.yml")?, Some("project-config"))?;
    configured_sources(&root, &config)?;
    project_picture_folders(&root, &config)?;
    Exclusion::of(&config)?;
    AssetLimits::of(&config)?;
    Ok(root)
}

/// The sources folder of the project at `root`, as its configuration
/// `config` names it.
fn configured_sources(root: &Path, config: &Value) -> Result<PathBuf> {
    let sources = config["sources"].as_str().context("sources required")?;
    ensure_outside_metadata(sources, "sources of .arp/config.yml")?;
    under(root, sources)
}

/// Refuses `folder`, a path from the project root that `what` names, in the
/// folder of ARP's records or that of Git, which hold no originals.
fn ensure_outside_metadata(folder: &str, what: &str) -> Result<()> {
    let first = folder.split('/').next().unwrap_or(folder);
    ensure!(
        ![".arp", ".git"]
            .iter()
            .any(|metadata| first.eq_ignore_ascii_case(metadata)),
        "{what} must be outside ARP/Git metadata (.arp, .git): {folder}"
    );
    Ok(())
}

/// The originals below the sources folder that are not documents, by the
/// regular expressions of `exclude` in the project configuration. A pattern
/// is searched for anywhere in a path relative to the sources folder, with
/// `/` between names; a folder's path ends with `/`, and a folder that
/// matches excludes everything below it.
pub struct Exclusion(Vec<regex::Regex>);

impl Exclusion {
    /// The patterns of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        let patterns = config["exclude"].as_array().map_or(&[][..], Vec::as_slice);
        patterns
            .iter()
            .map(|pattern| {
                let pattern = pattern
                    .as_str()
                    .context("exclude pattern must be a string")?;
                regex::Regex::new(pattern).with_context(|| {
                    format!(
                        "exclude pattern {pattern} of .arp/config.yml is not a regular expression"
                    )
                })
            })
            .collect::<Result<_>>()
            .map(Self)
    }

    /// The pattern excluding `path`, relative to the sources folder: the
    /// first that matches it or one of the folders holding it. A folder's
    /// path ends with `/`.
    pub fn pattern(&self, path: &str) -> Option<&str> {
        if self.0.is_empty() {
            return None;
        }
        let folders = path
            .match_indices('/')
            .map(|(end, _)| &path[..=end])
            .filter(|folder| folder.len() < path.len());
        folders.chain([path]).find_map(|path| {
            self.0
                .iter()
                .find(|pattern| pattern.is_match(path))
                .map(regex::Regex::as_str)
        })
    }
}

/// What import does with an original that opens only with its protection
/// removed (a password, IRM or a sensitivity label), by `protected_originals`
/// of the project configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectedOriginals {
    /// Leaves it as it is and does not import it; `documents unprotect`
    /// removes the protection once the user approves.
    #[default]
    Skip,
    /// Removes the protection of an Office original, saves it over
    /// unprotected and imports it.
    Unprotect,
}

impl ProtectedOriginals {
    /// The setting of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        config
            .get("protected_originals")
            .map_or(Ok(Self::default()), |value| {
                serde_json::from_value(value.clone())
                    .context("protected_originals of .arp/config.yml must be skip or unprotect")
            })
    }
}

/// Whose word lets `documents apply` write a document's edits to its
/// original, by `apply_approval` of the project configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyApproval {
    /// The reviewer the command names, who declares the layout reviewed.
    #[default]
    Reviewer,
    /// A person, who approves the document at a terminal with
    /// `documents approve` before apply writes it.
    Person,
}

impl ApplyApproval {
    /// The setting of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        config
            .get("apply_approval")
            .map_or(Ok(Self::default()), |value| {
                serde_json::from_value(value.clone())
                    .context("apply_approval of .arp/config.yml must be reviewer or person")
            })
    }
}

/// Whether edits may write what reaches outside the document (a formula of
/// another workbook, a DDE link, a fetching function, a link to a URL), by
/// `external_references` of the project configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalReferences {
    /// Edits writing them are refused.
    #[default]
    Refuse,
    /// Edits may write them.
    Allow,
}

impl ExternalReferences {
    /// The setting of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        config
            .get("external_references")
            .map_or(Ok(Self::default()), |value| {
                serde_json::from_value(value.clone())
                    .context("external_references of .arp/config.yml must be refuse or allow")
            })
    }
}

/// What import does with a binary Office original (.xls, .doc, .ppt and
/// their kin), which ARP does not parse, by `binary_originals` of the project
/// configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryOriginals {
    /// Leaves it as it is and does not import it; `documents convert`
    /// converts it once the user approves.
    #[default]
    Skip,
    /// Has desktop Office save it as Open XML in its place, deletes the
    /// binary file and imports the Open XML one.
    Convert,
}

impl BinaryOriginals {
    /// The setting of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        config
            .get("binary_originals")
            .map_or(Ok(Self::default()), |value| {
                serde_json::from_value(value.clone())
                    .context("binary_originals of .arp/config.yml must be skip or convert")
            })
    }
}

/// Which of the pictures an original shows import leaves out of its assets,
/// by `assets` of the project configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AssetLimits {
    /// The most times longer than it is short a picture may be; none when
    /// no picture is left out for its shape.
    pub max_aspect_ratio: Option<f64>,
    /// The largest picture file of an HTML page or a Word document kept, in MiB.
    pub max_picture_mib: u64,
}

impl Default for AssetLimits {
    /// Pictures more than 20 times longer than they are short are rules,
    /// bands and other decoration rather than figures.
    fn default() -> Self {
        Self {
            max_aspect_ratio: Some(20.0),
            max_picture_mib: 256,
        }
    }
}

impl AssetLimits {
    /// The limits of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        let mut limits = Self::default();
        if let Some(ratio) = config.get("assets").and_then(|a| a.get("max_aspect_ratio")) {
            limits.max_aspect_ratio = match ratio {
                Value::Null => None,
                ratio => Some(ratio.as_f64().filter(|r| *r >= 1.0).context(
                    "assets.max_aspect_ratio of .arp/config.yml must be a number of 1 or more, or null",
                )?),
            };
        }
        if let Some(mib) = config.get("assets").and_then(|a| a.get("max_picture_mib")) {
            limits.max_picture_mib = mib
                .as_u64()
                .filter(|mib| (1..=MOST_MIB).contains(mib))
                .with_context(|| {
                    format!(
                        "assets.max_picture_mib of .arp/config.yml must be a whole number from 1 to {MOST_MIB}"
                    )
                })?;
        }
        Ok(limits)
    }

    /// Whether a picture of `bytes` bytes is kept for its size.
    pub fn keeps(&self, bytes: u64) -> bool {
        bytes <= self.max_picture_mib * 1024 * 1024
    }

    /// Whether a picture `width` by `height` is left out for its shape.
    pub fn slender(&self, width: f64, height: f64) -> bool {
        let (long, short) = (width.max(height), width.min(height));
        self.max_aspect_ratio
            .is_some_and(|most| long > most * short)
    }
}

/// The most MiB a size setting may allow: the size of any original ARP reads.
pub const MOST_MIB: u64 = (crate::document_source::MAX_BYTES / (1024 * 1024)) as u64;

/// The largest text original (TXT, Markdown, CSV, TSV and HTML) import reads,
/// in MiB, by `max_text_original_mib` of the project configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextOriginalLimit(pub u64);

impl TextOriginalLimit {
    /// What a setting left out allows.
    pub const DEFAULT: u64 = 128;

    /// The limit of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        let Some(mib) = config.get("max_text_original_mib") else {
            return Ok(Self::default());
        };
        Ok(Self(
            mib.as_u64()
                .filter(|mib| (1..=MOST_MIB).contains(mib))
                .with_context(|| {
                    format!(
                        "max_text_original_mib of .arp/config.yml must be a whole number from 1 to {}",
                        MOST_MIB
                    )
                })?,
        ))
    }

    /// Fails when the text original `id`, of `bytes` bytes, is over the limit.
    pub fn ensure_within(&self, id: &str, bytes: u64) -> Result<()> {
        ensure!(
            bytes <= self.0 * 1024 * 1024,
            "{id} takes {} MiB, over the {} MiB that max_text_original_mib of .arp/config.yml allows a text original; raise it (at most {}) or split the original into smaller files",
            bytes.div_ceil(1024 * 1024),
            self.0,
            MOST_MIB
        );
        Ok(())
    }
}

impl Default for TextOriginalLimit {
    fn default() -> Self {
        Self(Self::DEFAULT)
    }
}

/// The words the project at `root` lists for the text of its pictures to be
/// mended by (`.arp/ocr-words.yml`, the `ocr-words` contract); none where it
/// has no list.
pub fn ocr_words(root: &Path) -> Result<Vec<String>> {
    let path = under(root, OCR_WORDS)?;
    if !path.is_file() {
        return Ok(vec![]);
    }
    let list = read(&path, Some("ocr-words"))?;
    Ok(serde_json::from_value(list["words"].clone())?)
}

/// Where a project lists the words of [`ocr_words`], from its root.
pub const OCR_WORDS: &str = ".arp/ocr-words.yml";

/// The `picture_folders` of the project configuration `config`, which stay
/// inside the project at `root`.
fn project_picture_folders(root: &Path, config: &Value) -> Result<Vec<PathBuf>> {
    let folders = config["picture_folders"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    folders
        .iter()
        .map(|folder| {
            let folder = folder.as_str().context("picture folder must be a string")?;
            ensure_outside_metadata(folder, "picture_folders")?;
            under(root, folder).with_context(|| {
                format!("picture folder {folder} of .arp/config.yml must lie inside the project; give a folder outside it in .arp/local.yml")
            })
        })
        .collect()
}

/// The folders whose picture files the HTML page at `page` may read as
/// assets: the sources folder of the project holding it, the
/// `picture_folders` of its configuration and of this machine's
/// `.arp/local.yml`, else the page's own folder. Folders that do not exist
/// are left out. With them the asset limits of that configuration.
pub fn page_pictures(page: &Path) -> Result<(Vec<PathBuf>, AssetLimits)> {
    let page = crate::data::canonicalize(page)?;
    let folder = page.parent().context("page has no folder")?;
    for root in folder.ancestors() {
        let path = under(root, ".arp/config.yml")?;
        if path.is_file() {
            let config = read(&path, Some("project-config"))?;
            let mut folders = vec![configured_sources(root, &config)?];
            folders.extend(project_picture_folders(root, &config)?);
            let local = under(root, ".arp/local.yml")?;
            if local.is_file() {
                // A project made before this file is kept from committing it.
                ensure_lines(&under(root, ".arp/.gitignore")?, &["/local.yml"])?;
                let local = read(&local, Some("project-local-config"))?;
                for folder in local["picture_folders"].as_array().into_iter().flatten() {
                    folders.push(
                        root.join(folder.as_str().context("picture folder must be a string")?),
                    );
                }
            }
            return Ok((
                folders
                    .into_iter()
                    .filter_map(|folder| crate::data::canonicalize(folder).ok())
                    .collect(),
                AssetLimits::of(&config)?,
            ));
        }
        if root.join(".git").exists() {
            break;
        }
    }
    Ok((vec![folder.to_owned()], AssetLimits::default()))
}

/// Reading views may also be produced outside a configured project. Stop at the
/// repository boundary, and never hide an invalid existing configuration.
pub fn agent_read_format(start: &Path) -> Result<AgentFormat> {
    let start = crate::data::canonicalize(start)?;
    for root in start.ancestors() {
        let path = under(root, ".arp/config.yml")?;
        if path.is_file() {
            let config = read(&path, Some("project-config"))?;
            return config
                .get("agent_read_format")
                .map(|value| serde_json::from_value(value.clone()).map_err(Into::into))
                .unwrap_or(Ok(AgentFormat::default()));
        }
        if root.join(".git").exists() {
            break;
        }
    }
    Ok(AgentFormat::default())
}

/// The folder `given` names for the originals, as the configuration records
/// it: its path from the project root `root`, names joined by `/`. A shell
/// completes it to `docs/` or `.\docs\`. Refused when no originals can lie
/// there. Writes nothing, and `root` need not exist.
pub fn sources_folder(root: &Path, given: &str) -> Result<String> {
    let path = given.replace('\\', "/");
    let names: Vec<&str> = path
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".")
        .collect();
    let absolute = Path::new(given).is_absolute() || path.starts_with('/');
    let itself = names.is_empty() && !path.starts_with('/')
        || absolute && crate::data::canonicalize(given).is_ok_and(|given| given == root);
    ensure!(
        !itself,
        "the originals cannot lie in the project root itself: --sources names a folder below it. Put them in one, such as {DEFAULT_SOURCES}/, whose originals documents import takes without init"
    );
    ensure!(
        !absolute,
        "--sources takes the path of the folder from the project root, which it lies below: {given}"
    );
    let sources = names.join("/");
    under(root, &sources)?;
    ensure_outside_metadata(&sources, "sources")?;
    Ok(sources)
}

pub fn init(root: &Path, sources: &str) -> Result<PathBuf> {
    fs::create_dir_all(root)?;
    let root = crate::data::canonicalize(root)?;
    let sources = &sources_folder(&root, sources)?;
    let folder = under(&root, sources)?;
    // Document IDs are paths below this folder, so it exists before the first import.
    fs::create_dir_all(&folder)?;
    let config = under(&root, ".arp/config.yml")?;
    if config.exists() {
        open(&root)?;
        ensure!(
            read(&config, None)?["sources"] == sources.as_str(),
            "sources already configured"
        );
    } else {
        write(&config, &initial_config(sources)?)?;
    }
    ensure_lines(
        &under(&root, ".arp/.gitignore")?,
        &[
            "/work/",
            "/cache/",
            "/view/",
            "/approvals/",
            "/local.yml",
            LOG_FOLDER,
            LOCK_FILES,
        ],
    )?;
    // Agents asked about the documents searched these files themselves,
    // without the skill: the folder tells them what reads it. A README the
    // user has changed is kept.
    let readme = under(&root, ".arp/README.md")?;
    if !readme.exists() {
        crate::data::replace(&readme, ARP_README.as_bytes())?;
    }
    // Originals and records are verified byte for byte, so Git must not convert
    // their line endings. These deeper files override the repository's own settings.
    for folder in [".arp", sources.as_str()] {
        ensure_lines(
            &under(&root, &format!("{folder}/.gitattributes"))?,
            &["* -text"],
        )?;
    }
    Ok(root)
}

/// What `.arp/README.md` tells whoever finds the folder: how its documents
/// are read, searched and changed.
const ARP_README: &str = concat!(
    "# .arp\n\n",
    "ARP（arp4）が管理するデータのフォルダです。原本は `.arp/config.yml` の `sources` のフォルダ（既定は `docs/`）にあり、ここには取り込んだ内容と、採用・レビューの記録を置きます。\n\n",
    "- 資料の内容を探す・資料について質問に答えるときは、ここのファイルを直接検索せず `arp4 documents search \"<語>\"` を使います。原本の位置と、採用・レビューの状態も返します。AIエージェントは arp4 スキルの手順に従います。\n",
    "- 読むときは `arp4 documents view <文書ID> --format md`（読む順の本文）や `arp4 documents extraction-read <文書ID>`（セルと番地）、一覧と状態は `arp4 documents status` を使います。\n",
    "- ここのファイルを直接書き換えないでください。変更は arp4 のコマンドで行います。\n",
    "- `log/` は操作ログです。文書を変更したコマンドを、終了時刻・コマンドライン・対象文書・実行者・結果とともに1行ずつ追記します。`arp4 documents log` で新しい順に読めます。Git の対象外で、作業フォルダごとに残ります。\n",
);

/// The configuration `documents init` writes for the sources folder
/// `sources`: every setting of the `project-config` contract with the value
/// the contract gives it, so that the file shows what can be changed. A
/// setting added to the contract appears here without a change to this code.
pub fn initial_config(sources: &str) -> Result<Value> {
    let schema = crate::schema("project-config").context("project-config contract required")?;
    let mut config = defaults(&schema).context("project-config has no settings")?;
    config["sources"] = json!(sources);
    crate::data::validate("project-config", &config)?;
    Ok(config)
}

/// The value `schema` gives a setting the user leaves out: its `const` or
/// `default`, else for an object the defaults of its properties. None for a
/// setting that has neither.
fn defaults(schema: &Value) -> Option<Value> {
    if let Some(value) = schema.get("const").or_else(|| schema.get("default")) {
        return Some(value.clone());
    }
    let properties = schema.get("properties")?.as_object()?;
    Some(Value::Object(
        properties
            .iter()
            .filter_map(|(name, schema)| Some((name.clone(), defaults(schema)?)))
            .collect(),
    ))
}

/// Appends the lines a file lacks, keeping what the user already wrote.
/// The line of `.arp/.gitignore` that keeps the lock files out of Git.
const LOCK_FILES: &str = "/*.lock";

/// The line of `.arp/.gitignore` that keeps the operation log out of Git. A
/// project that shares its log has `!/log/` after it.
pub const LOG_FOLDER: &str = "/log/";

/// Refuses `out`, a file a command is asked to write, below the `.arp` folder
/// of a project but in its `cache` and `work`: the other folders hold the
/// records ARP manages, and a file of another among them makes the document
/// it stands in invalid. `out` is read from the working directory and need
/// not exist.
pub fn ensure_outside_records(out: &Path) -> Result<()> {
    use std::path::Component;
    let absolute = std::env::current_dir()?.join(out);
    let mut existing = absolute.as_path();
    while !existing.exists() {
        match existing.parent() {
            Some(parent) => existing = parent,
            // No drive or share of that name: writing says so.
            None => return Ok(()),
        }
    }
    let mut resolved = crate::data::canonicalize(existing)?;
    for component in absolute.strip_prefix(existing)?.components() {
        match component {
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => resolved.push(name),
            _ => {}
        }
    }
    let mut below = resolved.components().map(Component::as_os_str);
    if below.any(|name| name.eq_ignore_ascii_case(".arp")) {
        let free = |name: &std::ffi::OsStr| {
            name.eq_ignore_ascii_case("cache") || name.eq_ignore_ascii_case("work")
        };
        ensure!(
            below.next().is_some_and(free) && below.next().is_some(),
            "--out {} is among the records ARP manages in .arp; write to .arp/cache/<name>, or outside .arp",
            out.display()
        );
    }
    Ok(())
}

/// Takes the lock at `path` for this process until the returned file is
/// closed, or fails with `busy` while another process holds it.
///
/// The lock is the operating system's lock on the open file, not the file
/// being there: when a process ends, however it ends, the system gives the
/// lock up, so a lock file left behind, or one checked out from Git, holds
/// nothing. The file is kept: a process that deleted it could let a second
/// process lock a new file while a third still held the old one. The lock
/// files of `.arp/` are kept out of Git, in projects made before too; see
/// [`remove_lock`] for a project that no longer uses `.arp/`.
pub fn lock(path: &Path, busy: &str) -> Result<fs::File> {
    let folder = path.parent().context("lock file has no folder")?;
    fs::create_dir_all(folder)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => anyhow::bail!("{busy}"),
        Err(fs::TryLockError::Error(error)) => return Err(error.into()),
    }
    if folder.file_name() == Some(".arp".as_ref()) {
        ensure_lines(&folder.join(".gitignore"), &[LOCK_FILES])?;
    }
    Ok(file)
}

/// Removes the lock file at `path` that `file` holds the lock of, and the
/// `.gitignore` beside it if [`lock`] wrote it and it holds nothing else,
/// then gives the lock up: for a run that leaves nothing else of ARP in its
/// folder, which the caller then removes. The file is removed while held, so
/// a run that opens it after finds no file and makes a new one; only a run
/// that opened it in the instant before could lock the removed file.
pub fn remove_lock(file: fs::File, path: &Path) {
    let _ = fs::remove_file(path);
    if let Some(folder) = path.parent() {
        let ignore = folder.join(".gitignore");
        if fs::read(&ignore).is_ok_and(|text| text == format!("{LOCK_FILES}\n").as_bytes()) {
            let _ = fs::remove_file(ignore);
        }
    }
    drop(file);
}

/// Appends to the file at `path` each of `lines` it does not have, writing
/// it only when one is missing.
pub fn ensure_lines(path: &Path, lines: &[&str]) -> Result<()> {
    let mut contents = if path.exists() {
        fs::read_to_string(path)?
    } else {
        String::new()
    };
    let before = contents.len();
    for line in lines {
        if !contents.lines().any(|existing| existing == *line) {
            if !contents.is_empty() && !contents.ends_with('\n') {
                contents.push('\n');
            }
            contents.push_str(line);
            contents.push('\n');
        }
    }
    if contents.len() == before {
        return Ok(());
    }
    crate::data::replace(path, contents.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The settings of `schema` that [`defaults`] would leave out, by path.
    fn without_default(schema: &Value, path: &str, missing: &mut Vec<String>) {
        if schema
            .get("const")
            .or_else(|| schema.get("default"))
            .is_some()
        {
            return;
        }
        match schema.get("properties").and_then(Value::as_object) {
            Some(properties) => {
                for (name, schema) in properties {
                    without_default(schema, &format!("{path}/{name}"), missing);
                }
            }
            None => missing.push(path.to_owned()),
        }
    }

    #[test]
    fn initial_configuration_holds_every_setting_of_the_contract_with_its_default() {
        // A setting added to the contract without a default would be left
        // out of the file documents init writes.
        let schema = crate::schema("project-config").unwrap();
        let mut missing = Vec::new();
        without_default(&schema, "", &mut missing);
        assert_eq!(missing, ["/sources"], "settings need a default");
        let config = initial_config("docs").unwrap();
        assert_eq!(
            config,
            json!({
                "schema_version": "1",
                "sources": "docs",
                "agent_read_format": "toon",
                "picture_folders": [],
                "exclude": [],
                "protected_originals": "skip",
                "binary_originals": "skip",
                "external_references": "refuse",
                "apply_approval": "reviewer",
                "ocr_engine": "auto",
                "assets": {"max_aspect_ratio": 20, "max_picture_mib": 256},
                "max_text_original_mib": 128,
            })
        );
        // The defaults of the contract are those the code takes for a
        // setting left out.
        let none = json!({});
        assert_eq!(
            AssetLimits::of(&config).unwrap(),
            AssetLimits::of(&none).unwrap()
        );
        assert_eq!(
            ProtectedOriginals::of(&config).unwrap(),
            ProtectedOriginals::of(&none).unwrap()
        );
        assert_eq!(
            BinaryOriginals::of(&config).unwrap(),
            BinaryOriginals::of(&none).unwrap()
        );
        assert_eq!(
            ExternalReferences::of(&config).unwrap(),
            ExternalReferences::of(&none).unwrap()
        );
        assert_eq!(
            ApplyApproval::of(&config).unwrap(),
            ApplyApproval::of(&none).unwrap()
        );
        assert_eq!(
            TextOriginalLimit::of(&config).unwrap(),
            TextOriginalLimit::of(&none).unwrap()
        );
        assert_eq!(
            crate::ocr::Engine::of(&config).unwrap(),
            crate::ocr::Engine::of(&none).unwrap()
        );
        assert!(crate::ocr::Engine::of(&json!({"ocr_engine": "other"})).is_err());
        assert_eq!(config["agent_read_format"], json!(AgentFormat::default()));
        assert!(Exclusion::of(&config).unwrap().0.is_empty());
    }

    /// Folders named alike are none of ARP's or Git's own, and the same
    /// folders are refused wherever they are given.
    #[test]
    fn folders_of_metadata_hold_no_originals_or_pictures() {
        let temp = tempfile::tempdir().unwrap();
        let root = crate::data::canonicalize(temp.path()).unwrap();
        for (folder, taken) in [
            (".arp", false),
            (".arp/documents", false),
            (".ARP", false),
            (".git", false),
            (".github", true),
            (".arpx", true),
            ("docs/.git", true),
        ] {
            let given = sources_folder(&root, folder);
            assert_eq!(given.is_ok(), taken, "{folder}");
            let mut config = initial_config("docs").unwrap();
            for key in ["sources", "picture_folders"] {
                let value = match key {
                    "sources" => json!(folder),
                    _ => json!([folder]),
                };
                let before = std::mem::replace(&mut config[key], value);
                write(&root.join(".arp/config.yml"), &config).unwrap();
                let opened = open(&root);
                assert_eq!(opened.is_ok(), taken, "{key}: {folder}");
                if let Err(error) = opened {
                    assert!(format!("{error:#}").contains("metadata"), "{error:#}");
                }
                config[key] = before;
            }
        }
    }

    #[test]
    fn the_words_of_a_project_are_those_of_its_list() {
        let root = tempfile::tempdir().unwrap();
        assert!(ocr_words(root.path()).unwrap().is_empty());
        let path = root.path().join(OCR_WORDS);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        write(
            &path,
            &json!({"schema_version":"1","words":["ロゴガード","受注締"]}),
        )
        .unwrap();
        assert_eq!(ocr_words(root.path()).unwrap(), ["ロゴガード", "受注締"]);
        // A word is of one script, two letters or more.
        for word in ["圧力センサー", "締", "取り込み", "ABC"] {
            write(&path, &json!({"schema_version":"1","words":[word]})).unwrap();
            assert!(ocr_words(root.path()).is_err(), "{word}");
        }
    }

    #[test]
    fn the_text_original_limit_is_that_of_the_configuration() {
        let limit = |config: Value| TextOriginalLimit::of(&config).map(|l| l.0);
        assert_eq!(limit(json!({})).unwrap(), TextOriginalLimit::DEFAULT);
        assert_eq!(limit(json!({"max_text_original_mib":512})).unwrap(), 512);
        for wrong in [
            json!(0),
            json!(513),
            json!(1.5),
            json!(-1),
            json!("64"),
            json!(null),
        ] {
            let error = limit(json!({"max_text_original_mib":wrong})).unwrap_err();
            assert!(
                format!("{error}").contains("max_text_original_mib"),
                "{wrong}"
            );
        }
        let limit = TextOriginalLimit(2);
        assert!(limit.ensure_within("a.html", 2 * 1024 * 1024).is_ok());
        let error = limit
            .ensure_within("a.html", 2 * 1024 * 1024 + 1)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "a.html takes 3 MiB, over the 2 MiB that max_text_original_mib of .arp/config.yml allows a text original; raise it (at most 512) or split the original into smaller files"
        );
    }

    #[test]
    fn asset_limits_are_those_of_the_configuration() {
        let limits = |config: Value| AssetLimits::of(&config).map(|l| l.max_aspect_ratio);
        assert_eq!(limits(json!({})).unwrap(), Some(20.0));
        assert_eq!(limits(json!({"assets":{}})).unwrap(), Some(20.0));
        assert_eq!(
            limits(json!({"assets":{"max_aspect_ratio":40}})).unwrap(),
            Some(40.0)
        );
        assert_eq!(
            limits(json!({"assets":{"max_aspect_ratio":null}})).unwrap(),
            None
        );
        assert!(limits(json!({"assets":{"max_aspect_ratio":0.5}})).is_err());
        assert!(limits(json!({"assets":{"max_aspect_ratio":"wide"}})).is_err());
        // Whichever side is the longer, and no longer than the limit is kept.
        let default = AssetLimits::default();
        assert!(default.slender(401.0, 20.0) && default.slender(20.0, 401.0));
        assert!(!default.slender(400.0, 20.0) && !default.slender(0.0, 0.0));
        assert!(default.slender(5.0, 0.0));
        let none = AssetLimits {
            max_aspect_ratio: None,
            ..AssetLimits::default()
        };
        assert!(!none.slender(1000.0, 1.0));
        // A picture as large as the limit is kept.
        let mib = |config: Value| AssetLimits::of(&config).map(|l| l.max_picture_mib);
        assert_eq!(mib(json!({"assets":{}})).unwrap(), 256);
        assert_eq!(mib(json!({"assets":{"max_picture_mib":512}})).unwrap(), 512);
        for wrong in [json!(0), json!(513), json!(2.5), json!(null)] {
            let error = mib(json!({"assets":{"max_picture_mib":wrong}})).unwrap_err();
            assert!(format!("{error}").contains("max_picture_mib"), "{wrong}");
        }
        let two = AssetLimits {
            max_picture_mib: 2,
            ..AssetLimits::default()
        };
        assert!(two.keeps(2 * 1024 * 1024) && !two.keeps(2 * 1024 * 1024 + 1));
    }
}
