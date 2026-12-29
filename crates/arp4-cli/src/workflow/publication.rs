use super::{Store, obj, read, s};
use crate::data::{hash, move_path, remove_folder, told_first, under};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    path::Path,
};

/// Publish only a completed run. Stage and verify the entire bundle before replacement.
/// Kept separate from binary-version checks so historical completed runs can be published.
pub fn publish(root: &Path, output: &Path) -> Result<bool> {
    let store = Store::open_run(root, false)?;
    let state = store.load()?;
    if state["status"] != "complete" {
        return Ok(false);
    }
    ensure!(
        state["version"] == 1 && state["engine"] == "arp4-rust",
        "unsupported workflow state"
    );
    let exports = obj(&state["exports"])?;
    ensure!(
        exports.contains_key("design.md"),
        "completed run has no design.md"
    );
    let parent = output.parent().context("output has no parent")?;
    fs::create_dir_all(parent)?;
    let parent = crate::data::canonicalize(parent)?;
    let name = output
        .file_name()
        .and_then(|v| v.to_str())
        .context("invalid output directory")?;
    let output = under(&parent, name)?;
    ensure!(
        !output.starts_with(&store.root) && !store.root.starts_with(&output),
        "output overlaps workflow directory"
    );
    let lock_path = under(&parent, &format!(".{name}.publish.lock"))?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    lock.try_lock()
        .context("output is being published by another process")?;
    let backup = under(&parent, &format!(".{name}.previous"))?;
    ensure!(
        !backup.exists(),
        "previous publication backup exists; inspect {} before retrying",
        backup.display()
    );
    if output.exists() {
        let manifest =
            read(&under(&output, "manifest.json")?).context("output is not a managed export")?;
        for entry in fs::read_dir(&output)? {
            let entry = entry?;
            let filename = entry.file_name();
            let filename = filename.to_str().context("invalid export filename")?;
            let path = under(&output, filename)?;
            if filename != "manifest.json" {
                let digest = manifest
                    .get(filename)
                    .context("unmanaged file in output directory")?;
                ensure!(
                    hash(&fs::read(path)?) == s(digest)?,
                    "modified output: {filename}"
                );
            }
        }
    }
    let stage = tempfile::Builder::new()
        .prefix(".arp4-publish-")
        .tempdir_in(&parent)?;
    for (name, digest) in exports {
        ensure!(
            Path::new(name).file_name().and_then(|v| v.to_str()) == Some(name)
                && name != "manifest.json",
            "invalid export name"
        );
        fs::write(under(stage.path(), name)?, store.get(s(digest)?)?)?;
    }
    fs::write(
        stage.path().join("manifest.json"),
        super::store::encode(&state["exports"]),
    )?;
    let had_output = output.exists();
    if had_output {
        move_path(&output, &backup, "set the earlier output aside")?;
    }
    if let Err(error) = move_path(stage.path(), &output, "put the output in place") {
        if had_output
            && let Err(restore) = move_path(&backup, &output, "put the earlier output back")
        {
            return Err(told_first(
                error,
                &format!("{restore:#}; the earlier output is in {}", backup.display()),
            ));
        }
        return Err(error);
    }
    if had_output {
        remove_folder(&backup, "remove the earlier output")?;
    }
    Ok(true)
}

/// Whether `output` holds what a complete run exports: `exports`, the hash of
/// each file by its name.
pub fn published(output: &Path, exports: &serde_json::Value) -> bool {
    under(output, "manifest.json")
        .and_then(|path| read(&path))
        .is_ok_and(|manifest| manifest == *exports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn publication_preserves_previous_output_until_complete_and_rejects_edits() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("run");
        let output = temp.path().join("output/project");
        let set = |status: &str, text: &str| {
            let store = Store::open(&root).unwrap();
            let digest = store.put(text.as_bytes()).unwrap();
            let state = json!({"version":1,"engine":"arp4-rust","status":status,"exports":{"design.md":digest}});
            store.save(&state).unwrap();
        };
        set("complete", "first");
        assert!(publish(&root, &output).unwrap());
        set("blocked", "second");
        assert!(!publish(&root, &output).unwrap());
        assert_eq!(
            fs::read_to_string(output.join("design.md")).unwrap(),
            "first"
        );
        set("complete", "second");
        assert!(publish(&root, &output).unwrap());
        assert_eq!(
            fs::read_to_string(output.join("design.md")).unwrap(),
            "second"
        );
        fs::write(output.join("design.md"), "user edits").unwrap();
        assert!(publish(&root, &output).is_err());
        assert_eq!(
            fs::read_to_string(output.join("design.md")).unwrap(),
            "user edits"
        );
        // An output another program holds a file of is told so, and stays.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            fs::write(output.join("design.md"), "second").unwrap();
            let held = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(output.join("design.md"))
                .unwrap();
            set("complete", "third");
            let error = publish(&root, &output).unwrap_err();
            let refusal = crate::data::rejection(&error).unwrap();
            assert_eq!(refusal["code"], "file_in_use", "{error:#}");
            assert!(output.join("manifest.json").is_file());
            drop(held);
            assert!(publish(&root, &output).unwrap());
        }
    }
}
