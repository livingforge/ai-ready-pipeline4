//! What reads what earlier builds left in a project, to bring it in step with
//! this build (`arp4 upgrade`). Nothing else reads an earlier format; see
//! the compatibility policy in AGENTS.md.

/// The record of installed skills before `.arp/skills.json`, from the
/// project root: removed when the skills are brought in step.
pub(crate) const OLD_SKILL_RECORD: &str = ".arp/installed-skills.json";

use anyhow::{Context, Result};
use std::{fs, path::Path};

/// What [`documents`] moves or removes of the documents of a project, each
/// from the project root.
#[derive(Debug, Default, PartialEq)]
pub struct StoredDocuments {
    /// The extractions kept in the folders of their documents.
    pub extractions: Vec<String>,
    /// The metafiles kept beside the documents, which are removed.
    pub pictures: Vec<String>,
}

/// Brings how the documents and proposals of the project at `root` are kept
/// in step with this build; with `write` false only tells what that would
/// move. An earlier build kept the extraction of each document in its
/// folder (`extraction.json`) and a copy of the metafiles (EMF, WMF) of its
/// original, as they were or compressed (`.gz`): the extraction goes among
/// those of the project under the hash its `document.yml` names, where the
/// documents of originals with the same content share one file, and the
/// copies are removed. What the files hold is not read. Only a picture named
/// as an import names it (`image-001.emf`) is removed.
pub fn documents(root: &Path, write: bool) -> Result<StoredDocuments> {
    let arp = root.join(".arp");
    let store = arp.join(crate::extraction::STORE);
    let mut moved = StoredDocuments::default();
    let told = |path: &Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    for area in ["documents", "changes"] {
        let mut pending = vec![arp.join(area)];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let record = dir.join("document.yml");
            if !record.is_file() {
                for entry in entries {
                    let entry = entry?;
                    if entry.file_type()?.is_dir() {
                        pending.push(entry.path());
                    }
                }
                continue;
            }
            let old = dir.join("extraction.json");
            if old.is_file() {
                moved.extractions.push(told(&old));
                if write {
                    // Read without its contract, for the one member moved by.
                    let meta = crate::data::read(&record, None)?;
                    let key = meta["extraction"]
                        .as_str()
                        .with_context(|| format!("{} names no extraction", record.display()))?;
                    let kept = crate::extraction::file_in(&store, key)?;
                    if kept.is_file() {
                        fs::remove_file(&old)?;
                    } else {
                        fs::create_dir_all(&store)?;
                        crate::data::move_path(&old, &kept, "store the extraction")?;
                    }
                }
            }
            let assets = dir.join("assets");
            let Ok(pictures) = fs::read_dir(&assets) else {
                continue;
            };
            for picture in pictures {
                let picture = picture?;
                let name = picture.file_name().to_string_lossy().into_owned();
                if !picture.file_type()?.is_file() || !taken_metafile(&name) {
                    continue;
                }
                moved.pictures.push(told(&picture.path()));
                if write {
                    fs::remove_file(picture.path())?;
                }
            }
            if write {
                crate::data::remove_empty_directories(&assets, &dir);
            }
        }
    }
    moved.extractions.sort();
    moved.pictures.sort();
    Ok(moved)
}

/// Whether the file `name` of an `assets/` folder is a metafile an import
/// took from the original, compressed or not.
pub(crate) fn taken_metafile(name: &str) -> bool {
    let picture = name.strip_suffix(".gz").unwrap_or(name);
    !crate::asset_files::kept(picture)
        && picture
            .rsplit_once('.')
            .and_then(|(stem, _)| stem.strip_prefix("image-"))
            .is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn document(root: &Path, area: &str, id: &str, extraction: &[u8]) -> std::path::PathBuf {
        let dir = root.join(".arp").join(area).join(id);
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("extraction.json"), extraction).unwrap();
        crate::data::write(
            &dir.join("document.yml"),
            &json!({"schema_version":"1","document_id":id,
                "source":{"path":format!("docs/{id}"),"sha256":"0".repeat(64)},
                "extraction":crate::data::hash(extraction)}),
        )
        .unwrap();
        dir
    }

    #[test]
    fn extractions_kept_in_document_folders_are_shared_and_metafiles_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let same = b"{\"sheets\": []}\n";
        let first = document(root, "documents", "a/book.xlsx", same);
        let copy = document(root, "documents", "b/book.xlsx", same);
        let proposal = document(root, "changes", "c.xlsx", b"{\"sheets\": [1]}\n");
        fs::write(first.join("assets/image-001.emf"), b"emf").unwrap();
        fs::write(first.join("assets/image-002.png"), b"png").unwrap();
        fs::write(first.join("assets/drawn.emf"), b"another's").unwrap();
        fs::write(copy.join("assets/image-001.wmf.gz"), b"gz").unwrap();

        let planned = documents(root, false).unwrap();
        assert_eq!(
            planned.extractions,
            [
                ".arp/changes/c.xlsx/extraction.json",
                ".arp/documents/a/book.xlsx/extraction.json",
                ".arp/documents/b/book.xlsx/extraction.json"
            ]
        );
        assert_eq!(
            planned.pictures,
            [
                ".arp/documents/a/book.xlsx/assets/image-001.emf",
                ".arp/documents/b/book.xlsx/assets/image-001.wmf.gz"
            ]
        );
        assert!(
            first.join("extraction.json").is_file(),
            "nothing is moved yet"
        );
        assert!(!root.join(".arp/extractions").exists());

        assert_eq!(documents(root, true).unwrap(), planned);
        for dir in [&first, &copy, &proposal] {
            assert!(!dir.join("extraction.json").exists());
        }
        let store = root.join(".arp/extractions");
        assert_eq!(
            fs::read_dir(&store).unwrap().count(),
            2,
            "the copies share one"
        );
        assert_eq!(
            fs::read(crate::extraction::file_of(&copy).unwrap()).unwrap(),
            same
        );
        assert!(!first.join("assets/image-001.emf").exists());
        assert!(first.join("assets/drawn.emf").is_file());
        assert!(!copy.join("assets").exists(), "nothing is left in it");
        assert_eq!(
            fs::read(first.join("assets/image-002.png")).unwrap(),
            b"png"
        );
        // In step: nothing more to move.
        assert_eq!(documents(root, true).unwrap(), StoredDocuments::default());
    }
}
