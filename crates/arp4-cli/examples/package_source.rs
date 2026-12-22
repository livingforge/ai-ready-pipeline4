//! Build the source distribution from an explicit, reviewed file list.
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, fs, io::Write, path::Path, process::Command};
use zip::{ZipWriter, write::SimpleFileOptions};

/// Build inputs, user documents, and what develops and verifies them: tests
/// with their samples, evaluations, CI and the design and development
/// documents. Every file below them must be listed or excluded.
const COVERED: &[&str] = &[
    ".cargo",
    ".config",
    ".gitattributes",
    ".githooks",
    ".github/workflows",
    ".gitignore",
    "AGENTS.md",
    "CHANGELOG.md",
    "CLAUDE.md",
    "build",
    "SECURITY.md",
    "crates/arp4-cli/examples",
    "crates/arp4-cli/tests",
    "docs/design",
    "docs/development",
    "docs/index.md",
    "docs/records",
    "evals",
    "examples",
    "tests",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "README.md",
    "LICENSE",
    "crates/arp4-cli/Cargo.toml",
    "crates/arp4-cli/build.rs",
    "crates/arp4-cli/src",
    "contracts",
    "surface",
    "docs/guides",
    "docs/reference",
    "third-party/ppocr",
    "third-party/ruri-v3-30m",
    "third-party/sudachidict",
    "third-party/unihan",
];

/// Covered files that stay in the repository. A name ending with `/` is a
/// folder, left out with everything below it whether or not it exists.
/// The originals of the evaluation cases stay too: see [`case_original`].
const EXCLUDED: &[&str] = &[
    // The distribution is for building and using ARP. What develops and
    // verifies it stays in the repository: the development, measuring and
    // publishing scripts (with this very list), the tests with their samples,
    // CI, the Git hooks and the rules for the agents that implement ARP.
    "build/",
    "crates/arp4-cli/tests/",
    ".github/workflows/",
    ".githooks/",
    ".config/",
    "AGENTS.md",
    "CLAUDE.md",
    // Samples and the corpora the measuring tools read.
    "examples/",
    // The judged questions that score the search. Every document they are
    // judged in is one of those samples, so they score nothing without them.
    "evals/search-quality/",
    // How ARP itself is developed and verified: the reasons for the design,
    // the test and release plans, and the records of measurements and
    // evaluations. The distribution carries what a user or a reader of the
    // source needs, docs/design.
    "docs/development/",
    "docs/records/",
    // The definitions of samples that a removed generator wrote. Nothing
    // reads them any more.
    "tests/dataset/",
];

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn collect(root: &Path, manifest: &str) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    for name in manifest.lines().map(str::trim) {
        if name.is_empty() || name.starts_with('#') {
            continue;
        }
        ensure!(
            !name.contains(['\\', ':'])
                && name.split('/').all(|part| !matches!(part, "" | "." | "..")),
            "Invalid distribution path: {name}"
        );
        let mut path = root.to_path_buf();
        for part in name.split('/') {
            path.push(part);
            let metadata = fs::symlink_metadata(&path)
                .with_context(|| format!("Missing distribution input: {name}"))?;
            ensure!(!metadata.is_symlink(), "Linked distribution input: {name}");
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    metadata.file_attributes() & 0x400 == 0,
                    "Linked distribution input: {name}"
                );
            }
        }
        ensure!(
            files.insert(name.to_owned(), fs::read(&path)?).is_none(),
            "Duplicate distribution path: {name}"
        );
    }
    ensure!(!files.is_empty(), "Empty distribution manifest");
    Ok(files)
}

fn walk(root: &Path, name: &str, found: &mut Vec<String>) -> Result<()> {
    let path = root.join(name);
    if !path.is_dir() {
        if path.exists() {
            found.push(name.to_owned());
        }
        return Ok(());
    }
    for entry in fs::read_dir(&path)? {
        let entry = entry?.file_name();
        let entry = entry
            .to_str()
            .with_context(|| format!("Non-UTF-8 path below {name}"))?;
        // What Git ignores everywhere: Python's cache beside the scripts
        // it runs, and logs.
        if entry == "__pycache__" || entry.ends_with(".log") {
            continue;
        }
        walk(root, &format!("{name}/{entry}"), found)?;
    }
    Ok(())
}

/// The targets of the links a Markdown text makes to files beside it:
/// `[text](target)` outside code, without those to a URL, to an anchor of
/// the same page, or written with a placeholder.
fn relative_links(text: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        // Inline code is every second piece between backticks.
        for prose in line.split('`').step_by(2) {
            let mut rest = prose;
            while let Some(at) = rest.find("](") {
                rest = &rest[at + 2..];
                let Some(end) = rest.find(')') else { break };
                let target = rest[..end].split('#').next().unwrap_or("").trim();
                if !target.is_empty()
                    && !target.contains("://")
                    && !target.starts_with("mailto:")
                    && !target.contains(['<', '{', ' ', '"', '\\'])
                {
                    links.push(target.to_owned());
                }
                rest = &rest[end..];
            }
        }
    }
    links
}

/// Reject a distributed Markdown file that links to a file the distribution
/// does not carry: a reader of the distribution could not follow the link.
fn check_links(files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    let mut broken = Vec::new();
    for (name, bytes) in files {
        // Third-party notices are others' text, and the skills' manuscripts
        // link as they lie once installed (to a SKILL.md built from them).
        if !name.ends_with(".md")
            || name.starts_with("third-party/")
            || name.starts_with("surface/")
        {
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        let folder: Vec<&str> = name
            .split('/')
            .rev()
            .skip(1)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        for target in relative_links(text) {
            let mut parts = folder.clone();
            let mut inside = !target.starts_with('/');
            for part in target.trim_end_matches('/').split('/') {
                match part {
                    "" | "." => {}
                    ".." => inside &= parts.pop().is_some(),
                    part => parts.push(part),
                }
            }
            let resolved = parts.join("/");
            let found = inside
                && (resolved.is_empty()
                    || files.contains_key(&resolved)
                    || files.keys().any(|file| {
                        file.strip_prefix(&resolved)
                            .is_some_and(|rest| rest.starts_with('/'))
                    }));
            if !found {
                broken.push(format!("{name}: {target}"));
            }
        }
    }
    ensure!(
        broken.is_empty(),
        "Distributed documents link to files the distribution does not carry; correct the link or distribute the file:\n{}",
        broken.join("\n")
    );
    Ok(())
}

/// The folder of the evaluation cases. What a case puts before the model,
/// every file of it but its definition, its setup and its check, stays in
/// the repository: the scripts that write originals stay, and a case without
/// its originals is refused.
const EVALUATION_CASES: &str = "evals/weak-model/cases/";

fn case_original(name: &str) -> bool {
    name.strip_prefix(EVALUATION_CASES).is_some_and(|rest| {
        !["/case.toml", "/setup.py", "/check.py"]
            .iter()
            .any(|code| rest.ends_with(code))
    })
}

/// Reject covered files that are neither distributed nor explicitly excluded.
fn check_coverage(
    root: &Path,
    files: &BTreeMap<String, Vec<u8>>,
    covered: &[&str],
    excluded: &[&str],
) -> Result<()> {
    let mut found = Vec::new();
    for name in covered {
        walk(root, name, &mut found)?;
    }
    let (folders, single): (Vec<&str>, Vec<&str>) =
        excluded.iter().partition(|name| name.ends_with('/'));
    for name in &single {
        ensure!(
            found.iter().any(|f| f == name) && !files.contains_key(*name),
            "Stale distribution exclusion: {name}"
        );
    }
    for folder in &folders {
        ensure!(
            !files.keys().any(|name| name.starts_with(folder)),
            "Distributed file below the excluded folder {folder}"
        );
    }
    if let Some(name) = files.keys().find(|name| case_original(name)) {
        bail!("Distributed original of an evaluation case: {name}");
    }
    let mut unlisted: Vec<_> = found
        .into_iter()
        .filter(|name| {
            !files.contains_key(name)
                && !single.contains(&name.as_str())
                && !folders.iter().any(|folder| name.starts_with(folder))
                && !case_original(name)
        })
        .collect();
    unlisted.sort();
    ensure!(
        unlisted.is_empty(),
        "Unlisted distribution inputs; add them to build/source-files.txt or exclude them in package_source:\n{}",
        unlisted.join("\n")
    );
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Result<String> {
    let result = Command::new("git").current_dir(root).args(args).output()?;
    ensure!(
        result.status.success(),
        "Git failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    Ok(String::from_utf8(result.stdout)?.trim().to_owned())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    ensure!(
        args.len() <= 1,
        "Usage: package_source [output-directory|--list|--check]"
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = fs::read_to_string(root.join("build/source-files.txt"))?;
    let mut files = collect(&root, &manifest)?;
    check_coverage(&root, &files, COVERED, EXCLUDED)?;
    check_links(&files)?;
    if args.first().is_some_and(|arg| arg == "--check") {
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "--list") {
        for name in files.keys() {
            println!("{name}");
        }
        return Ok(());
    }
    let commit = git(&root, &["rev-parse", "HEAD"])?;
    let dirty = !git(&root, &["status", "--porcelain", "--untracked-files=all"])?.is_empty();
    let version = env!("CARGO_PKG_VERSION");
    files.insert("SOURCE.txt".into(), format!("ARP4 {version}\ncommit: {commit}\ndirty: {dirty}\nContents are the selected working-tree files. SHA256SUMS identifies their exact bytes.\nDependencies and toolchains are downloaded separately.\n").into_bytes());
    let sums: String = files
        .iter()
        .map(|(name, bytes)| format!("{}  {name}\n", digest(bytes)))
        .collect();
    files.insert("SHA256SUMS".into(), sums.into_bytes());
    let output = args
        .first()
        .map_or_else(|| root.join("target/source-distribution"), Into::into);
    fs::create_dir_all(&output)?;
    let name = format!("arp4-v{version}-source.zip");
    let archive = output.join(&name);
    let checksum = output.join(format!("{name}.sha256"));
    ensure!(
        !archive.exists() && !checksum.exists(),
        "Distribution output already exists"
    );
    let mut temp = tempfile::NamedTempFile::new_in(&output)?;
    {
        let mut zip = ZipWriter::new(temp.as_file_mut());
        for (name, bytes) in files {
            zip.start_file(
                name,
                SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .unix_permissions(0o644),
            )?;
            zip.write_all(&bytes)?;
        }
        zip.finish()?;
    }
    let sum = digest(&fs::read(temp.path())?);
    temp.persist_noclobber(&archive)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(checksum)?;
    writeln!(file, "{sum}  {name}")?;
    println!("{}", archive.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_reviewed_files_are_distributed() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("source.rs"), b"source").unwrap();
        fs::write(root.path().join("private.txt"), b"private").unwrap();
        let files = collect(root.path(), "# list\nsource.rs\n").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files["source.rs"], b"source");
        for invalid in [
            "../private.txt",
            "/private.txt",
            "C:/private.txt",
            "source.rs\nsource.rs",
            "missing.rs",
        ] {
            assert!(collect(root.path(), invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn covered_inputs_must_be_listed_or_excluded() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("src/nested")).unwrap();
        for name in ["src/lib.rs", "src/nested/new.rs", "src/record.md"] {
            fs::write(root.path().join(name), b"").unwrap();
        }
        let check = |manifest: &str, excluded: &[&str]| {
            let files = collect(root.path(), manifest).unwrap();
            check_coverage(root.path(), &files, &["src", "absent"], excluded)
        };
        let error = check("src/lib.rs", &["src/record.md"]).unwrap_err();
        assert!(
            error.to_string().ends_with("\nsrc/nested/new.rs"),
            "{error}"
        );
        check("src/lib.rs\nsrc/nested/new.rs", &["src/record.md"]).unwrap();
        for stale in ["src/missing.md", "src/lib.rs"] {
            assert!(check("src/lib.rs\nsrc/nested/new.rs", &[stale]).is_err());
        }
        // A folder is left out with all below it, and may be absent.
        check("src/lib.rs\nsrc/record.md", &["src/nested/", "src/gone/"]).unwrap();
        assert!(
            check(
                "src/lib.rs\nsrc/nested/new.rs\nsrc/record.md",
                &["src/nested/"]
            )
            .is_err()
        );
        fs::create_dir(root.path().join("src/__pycache__")).unwrap();
        fs::write(root.path().join("src/__pycache__/x.pyc"), b"").unwrap();
        check("src/lib.rs\nsrc/nested/new.rs", &["src/record.md"]).unwrap();
    }

    #[test]
    fn distributed_documents_link_only_to_distributed_files() {
        let files = |entries: &[(&str, &str)]| -> BTreeMap<String, Vec<u8>> {
            entries
                .iter()
                .map(|(name, text)| ((*name).to_owned(), text.as_bytes().to_vec()))
                .collect()
        };
        let page = "[a](guide.md#part) [b](../README.md) [c](https://example.com/x) [d](#here) [folder](../src/) `[code](gone.md)` [e](<placeholder>.md)\n```\n[fenced](gone.md)\n```\n";
        check_links(&files(&[
            ("docs/index.md", page),
            ("docs/guide.md", ""),
            ("README.md", ""),
            ("src/lib.rs", ""),
        ]))
        .unwrap();
        for (page, target) in [
            ("[gone](gone.md)", "gone.md"),
            ("[out](../../outside.md)", "../../outside.md"),
            (
                "[kept in the repository](records/development/x.md)",
                "records/development/x.md",
            ),
        ] {
            let error = check_links(&files(&[("docs/index.md", page), ("docs/guide.md", "")]))
                .unwrap_err()
                .to_string();
            assert!(
                error.ends_with(&format!("docs/index.md: {target}")),
                "{error}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn linked_inputs_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), b"private").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        assert!(collect(root.path(), "link/secret").is_err());
    }
}
