use super::*;
use crate::data::transaction::{Transaction, settle};

pub(super) fn refresh(r: &mut Registry) -> Result<()> {
    let mut needed: BTreeSet<_> = r
        .entries
        .values()
        .flat_map(|entry| entry.evidence.iter().map(|e| e.snapshot.clone()))
        .collect();
    for judgment in r.archives.values() {
        if let Some(input) = judgment["input_hash"].as_str() {
            needed.insert(input.to_owned());
        }
    }
    r.inputs.retain(|key, _| needed.contains(key));
    r.manifest.evidence = needed;
    r.manifest.records = r
        .entries
        .iter()
        .map(|(id, e)| Ok((id.clone(), hash(&bytes(e)?))))
        .collect::<Result<_>>()?;
    Ok(())
}
/// The manifest of the registry at `root`, which names its files.
fn manifest(root: &Path) -> Result<Manifest> {
    ensure!(
        root.join("registry.json").is_file(),
        "the project has no registry yet: spec registry init makes it, once spec registry preflight answers ready"
    );
    let manifest: Manifest = crate::data::read_as(&root.join("registry.json"))?;
    ensure!(
        manifest.records.keys().all(|s| valid_id(s))
            && manifest.evidence.iter().all(|s| digest(s))
            && manifest.archives.keys().all(|s| slug(s)),
        "unsafe manifest paths"
    );
    Ok(manifest)
}
pub fn load(root: &Path) -> Result<Registry> {
    Ok(load_checked(root)?.0)
}
/// [`load`] with the snapshots it read.
fn load_checked(root: &Path) -> Result<(Registry, Snapshots)> {
    if let Some(parent) = root.parent()
        && let Ok(parent) = crate::data::canonicalize(parent)
    {
        settle(&parent)?;
    }
    let manifest = manifest(root)?;
    // The files are read on several threads: a registry holds a record per
    // entry and a snapshot per capture its records cite.
    let ids: Vec<&String> = manifest.records.keys().collect();
    let entries = crate::data::in_order(&ids, |id| -> Result<Entry> {
        crate::data::read_as(&root.join("records").join(format!("{id}.json")))
    })
    .into_iter()
    .zip(&ids)
    .map(|(entry, id)| Ok(((*id).clone(), entry?)))
    .collect::<Result<_>>()?;
    let ids: Vec<&String> = manifest.evidence.iter().collect();
    let inputs = crate::data::in_order(&ids, |id| {
        read(&root.join("evidence").join(format!("{id}.json")), None)
    })
    .into_iter()
    .zip(&ids)
    .map(|(input, id)| Ok(((*id).clone(), input?)))
    .collect::<Result<_>>()?;
    let mut archives = BTreeMap::new();
    for (name, expected) in &manifest.archives {
        let v = read(&root.join("archive").join(format!("{name}.json")), None)?;
        ensure!(hash(&encoded(&v)) == *expected, "archive mismatch");
        archives.insert(name.clone(), v);
    }
    let r = Registry {
        manifest,
        entries,
        inputs,
        archives,
    };
    let mut snapshots = Snapshots::default();
    validate_with(&r, &mut snapshots)?;
    Ok((r, snapshots))
}
/// Writes a file of the staged registry. One the current registry already holds
/// with the same bytes is linked instead: Windows virus scanning reads every newly
/// written file again when it is next opened, so rewriting all records for one
/// change made the next command wait about a minute for 6,000 records.
fn stage_file(current: Option<&Path>, out: &Path, relative: &str, bytes: &[u8]) -> Result<()> {
    let path = out.join(relative);
    if let Some(current) = current {
        let existing = current.join(relative);
        // A file system without hard links gets a written copy.
        if fs::read(&existing).is_ok_and(|old| old == bytes)
            && fs::hard_link(&existing, &path).is_ok()
        {
            return Ok(());
        }
    }
    fs::write(path, bytes)?;
    Ok(())
}
pub fn save(r: &Registry, out: &Path) -> Result<()> {
    validate(r)?;
    write(r, out)
}
/// [`save`] as one of the `changes` to the project.
pub fn save_with(changes: &mut Transaction, r: &Registry, out: &Path) -> Result<()> {
    validate(r)?;
    let _lock = held(out)?;
    write_with(changes, r, out)
}
/// Applies `change` to the registry at `root` and saves it. [`apply`]
/// validates what it gives, so it is written without validating it again:
/// each validation reads every evidence snapshot a record cites, and those
/// grow with the changes. The snapshots read when loading are not read
/// again when validating the change.
pub fn update(root: &Path, change: Change, additional: Vec<spec::Input>) -> Result<Registry> {
    let (r, snapshots) = load_checked(root)?;
    let r = apply_with(r, change, additional, snapshots)?;
    write(&r, root)?;
    Ok(r)
}
/// Refuses `root` where it holds a registry already, which another is not
/// written over.
pub fn absent(root: &Path) -> Result<()> {
    ensure!(
        crate::data::files(root)?.is_empty(),
        "a registry exists already at {}: it is changed with spec registry apply, and not registered again",
        root.display()
    );
    Ok(())
}
/// Writes the validated registry `r` over the one at `out`, which must be the
/// one it was changed from.
fn write(r: &Registry, out: &Path) -> Result<()> {
    let _lock = held(out)?;
    let parent = crate::data::canonicalize(out.parent().context("registry has no parent")?)?;
    settle(&parent)?;
    let out = &parent.join(out.file_name().context("registry has no name")?);
    Transaction::run(&parent, |changes| write_with(changes, r, out))
}
/// The lock of the updates of the registry at `out`.
fn held(out: &Path) -> Result<fs::File> {
    let parent = out.parent().context("registry has no parent")?;
    fs::create_dir_all(parent)?;
    crate::project::lock(
        &parent.join("registry.lock"),
        "registry update already running; retry after it finishes; do not delete the lock file",
    )
}
fn write_with(changes: &mut Transaction, r: &Registry, out: &Path) -> Result<()> {
    if r.manifest.parent.is_none() {
        absent(out)?;
    } else if out.exists() {
        // The manifest names the registry and its files; the registry was
        // validated when it was read to be changed.
        let current = manifest(out)?;
        ensure!(
            r.manifest.parent.as_deref() == Some(&hash(&bytes(&current)?)),
            "the registry was changed since it was read to be changed; run the command again on what it holds now"
        );
        let mut owned = BTreeSet::from(["registry.json".to_owned()]);
        owned.extend(
            current
                .records
                .keys()
                .map(|id| format!("records/{id}.json")),
        );
        owned.extend(
            current
                .evidence
                .iter()
                .map(|id| format!("evidence/{id}.json")),
        );
        owned.extend(
            current
                .archives
                .keys()
                .map(|id| format!("archive/{id}.json")),
        );
        ensure!(
            crate::data::files(out)?
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>()
                == owned,
            "unmanaged files in registry"
        );
    }
    let destination = out;
    // The registry is .arp/registry: it is made in the untracked .arp/work, so
    // a failed save leaves nothing beside the tracked registry.
    let ready = changes.folder()?;
    let out = ready.as_path();
    for folder in ["records", "evidence", "archive"] {
        fs::create_dir(out.join(folder))?;
    }
    let current = destination.exists().then_some(destination);
    for (id, e) in &r.entries {
        stage_file(current, out, &format!("records/{id}.json"), &bytes(e)?)?;
    }
    for (id, v) in &r.inputs {
        stage_file(current, out, &format!("evidence/{id}.json"), &encoded(v))?;
    }
    for (id, v) in &r.archives {
        stage_file(current, out, &format!("archive/{id}.json"), &encoded(v))?;
    }
    fs::write(out.join("registry.json"), bytes(&r.manifest)?)?;
    let mut moves = vec![];
    if destination.exists() {
        moves.push((
            destination.to_owned(),
            changes.place(),
            "set the registry aside",
        ));
    }
    moves.push((ready, destination.to_owned(), "put the registry in place"));
    changes.last_moves(&moves)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::{authored, capture, change, fixture, message, with_authored};

    /// Every file under `root` by its path relative to it, with its bytes.
    fn contents(root: &Path) -> BTreeMap<String, Vec<u8>> {
        crate::data::files(root)
            .unwrap()
            .into_iter()
            .map(|(name, path)| (name, fs::read(path).unwrap()))
            .collect()
    }

    /// The names of the entries directly in `dir`.
    fn names(dir: &Path) -> BTreeSet<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    /// What a save leaves beside the registry: its lock file, no longer
    /// held, and no staging folder.
    fn beside() -> BTreeSet<String> {
        BTreeSet::from(["registry".to_owned(), "registry.lock".to_owned()])
    }

    #[test]
    fn a_saved_registry_loads_as_the_same_records_from_one_file_each() {
        let r = with_authored();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        save(&r, &root).unwrap();
        let snapshot = r.inputs.keys().next().unwrap();
        assert_eq!(
            crate::data::files(&root)
                .unwrap()
                .into_keys()
                .collect::<Vec<_>>(),
            [
                "archive/judgments.json".to_owned(),
                format!("evidence/{snapshot}.json"),
                "records/REQ-000001.json".into(),
                "records/SPEC-000001.json".into(),
                "records/SPEC-000002.json".into(),
                "registry.json".into(),
            ]
        );
        let loaded = load(&root).unwrap();
        assert_eq!(fingerprint(&loaded).unwrap(), fingerprint(&r).unwrap());
        assert_eq!(loaded.entries.len(), r.entries.len());
        for (id, e) in &r.entries {
            assert_eq!(
                bytes(&loaded.entries[id]).unwrap(),
                bytes(e).unwrap(),
                "{id}"
            );
        }
        assert_eq!(loaded.inputs, r.inputs);
        assert_eq!(loaded.archives, r.archives);
        // Each file holds the canonical encoding the manifest fingerprints.
        let record = fs::read(root.join("records/REQ-000001.json")).unwrap();
        assert_eq!(hash(&record), r.manifest.records["REQ-000001"]);
        assert_eq!(names(dir.path()), beside());
    }

    #[test]
    fn saving_an_invalid_registry_writes_nothing() {
        let mut r = fixture();
        r.entries.get_mut("SPEC-000001").unwrap().name = "別名".into();
        let dir = tempfile::tempdir().unwrap();
        assert!(message(save(&r, &dir.path().join("registry"))).contains("fingerprint"));
        assert!(names(dir.path()).is_empty());
    }

    /// A save replaces only the registry its own was changed from, so two
    /// changes made from one revision cannot both be saved.
    #[test]
    fn saving_over_a_registry_it_was_not_changed_from_leaves_that_registry_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        save(&with_authored(), &root).unwrap();
        let before = contents(&root);
        let error = message(save(&fixture(), &root));
        assert!(
            error.contains("a registry exists already") && error.contains("spec registry apply"),
            "{error}"
        );
        let sibling = crate::registry::tests::applied(
            fixture(),
            json!({"entries":[authored("new:other","observation")]}),
        );
        let error = message(save(&sibling, &root));
        assert!(error.contains("the registry was changed since"), "{error}");
        assert_eq!(contents(&root), before);
        assert_eq!(names(dir.path()), beside());
    }

    #[test]
    fn a_save_while_another_holds_the_lock_is_refused_and_leaves_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let lock = fs::File::create(dir.path().join("registry.lock")).unwrap();
        lock.lock().unwrap();
        let error = message(save(&fixture(), &dir.path().join("registry")));
        assert!(error.contains("registry update already running"), "{error}");
        assert!(!dir.path().join("registry").exists());
        // The lock is still the other's.
        let probe = fs::File::open(dir.path().join("registry.lock")).unwrap();
        assert!(matches!(
            probe.try_lock(),
            Err(fs::TryLockError::WouldBlock)
        ));
    }

    /// A lock file left by an update that was killed, or checked out from
    /// Git, holds nothing.
    #[test]
    fn a_lock_file_no_process_holds_does_not_stop_a_save() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("registry.lock"), b"left behind").unwrap();
        save(&fixture(), &dir.path().join("registry")).unwrap();
        assert_eq!(names(dir.path()), beside());
    }

    #[test]
    fn an_update_saves_the_changed_registry_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        let r = fixture();
        save(&r, &root).unwrap();
        let c = change(&r, json!({"entries":[authored("new:req","requirement")]}));
        let updated = update(&root, c, vec![]).unwrap();
        assert_eq!(updated.manifest.revision, 2);
        assert_eq!(updated.manifest.parent, Some(fingerprint(&r).unwrap()));
        let loaded = load(&root).unwrap();
        assert_eq!(
            fingerprint(&loaded).unwrap(),
            fingerprint(&updated).unwrap()
        );
        assert!(loaded.entries.contains_key("REQ-000001"));
        // The unchanged record keeps its bytes.
        assert_eq!(
            fs::read(root.join("records/SPEC-000001.json")).unwrap(),
            bytes(&r.entries["SPEC-000001"]).unwrap()
        );
        assert_eq!(names(dir.path()), beside());
    }

    #[test]
    fn a_refused_update_changes_nothing_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        let r = fixture();
        save(&r, &root).unwrap();
        let before = contents(&root);
        let mut stale = change(&r, json!({"entries":[authored("new:req","requirement")]}));
        stale.base_hash = "0".repeat(64);
        assert!(message(update(&root, stale, vec![])).contains("stale base revision"));
        let mut dangling = authored("new:req", "requirement");
        dangling["related"] = json!(["REQ-999999"]);
        let c = change(&r, json!({"entries":[dangling]}));
        assert!(message(update(&root, c, vec![])).contains("dangling relationship"));
        assert_eq!(contents(&root), before);
        assert_eq!(names(dir.path()), beside());
    }

    /// The manifest names the files to read: a name that is no record ID,
    /// digest or slug could reach outside the registry.
    #[test]
    fn loading_refuses_a_manifest_naming_files_outside_the_registry() {
        for (member, name) in [
            ("records", "../REQ-000001"),
            ("evidence", "../escape"),
            ("archives", "../judgments"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("registry");
            save(&fixture(), &root).unwrap();
            let path = root.join("registry.json");
            let mut manifest = read(&path, None).unwrap();
            match &mut manifest[member] {
                Value::Object(map) => {
                    map.insert(name.into(), json!("0".repeat(64)));
                }
                Value::Array(items) => items.push(json!(name)),
                _ => unreachable!(),
            }
            fs::write(&path, encoded(&manifest)).unwrap();
            assert!(
                message(load(&root)).contains("unsafe manifest paths"),
                "{member}"
            );
        }
    }

    #[test]
    fn loading_refuses_an_archive_changed_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        save(&fixture(), &root).unwrap();
        let path = root.join("archive/judgments.json");
        let mut judgments = read(&path, None).unwrap();
        judgments["audits"] = json!([]);
        fs::write(&path, encoded(&judgments)).unwrap();
        assert!(message(load(&root)).contains("archive mismatch"));
    }

    #[test]
    fn loading_validates_the_records_it_reads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("registry");
        save(&with_authored(), &root).unwrap();
        let path = root.join("records/REQ-000001.json");
        let mut record = read(&path, None).unwrap();
        record["module"] = json!("other");
        fs::write(&path, encoded(&record)).unwrap();
        assert!(message(load(&root)).contains("record fingerprint mismatch: REQ-000001"));
    }

    /// A snapshot stays while a record cites it or an archive names it as
    /// the capture its judgments were made on.
    #[test]
    fn refreshing_keeps_the_snapshots_records_cite_or_archives_name() {
        let mut r = fixture();
        let initial = r.inputs.keys().next().unwrap().clone();
        let other = capture("other");
        let key = hash(&encoded(&other));
        r.inputs.insert(key.clone(), other);
        r.manifest.evidence.insert(key.clone());
        refresh(&mut r).unwrap();
        assert!(!r.inputs.contains_key(&key));
        assert_eq!(r.manifest.evidence, BTreeSet::from([initial.clone()]));

        r.entries.get_mut("SPEC-000001").unwrap().evidence.clear();
        refresh(&mut r).unwrap();
        assert_eq!(r.manifest.evidence, BTreeSet::from([initial.clone()]));
        assert!(r.inputs.contains_key(&initial));

        r.archives.clear();
        refresh(&mut r).unwrap();
        assert!(r.inputs.is_empty());
        assert!(r.manifest.evidence.is_empty());
    }

    #[test]
    fn refreshing_fingerprints_each_record_as_it_now_is() {
        let mut r = with_authored();
        r.entries.get_mut("REQ-000001").unwrap().statement = "改めた記述".into();
        r.entries.remove("SPEC-000002");
        refresh(&mut r).unwrap();
        assert_eq!(
            r.manifest.records.keys().collect::<Vec<_>>(),
            ["REQ-000001", "SPEC-000001"]
        );
        assert_eq!(
            r.manifest.records["REQ-000001"],
            hash(&bytes(&r.entries["REQ-000001"]).unwrap())
        );
        validate(&r).unwrap();
    }

    #[test]
    fn staging_a_file_writes_its_bytes_and_leaves_the_current_registry_alone() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("current");
        let out = dir.path().join("out");
        for folder in [&current, &out] {
            fs::create_dir_all(folder.join("records")).unwrap();
        }
        fs::write(current.join("records/same.json"), b"same").unwrap();
        fs::write(current.join("records/changed.json"), b"before").unwrap();
        stage_file(Some(&current), &out, "records/same.json", b"same").unwrap();
        stage_file(Some(&current), &out, "records/changed.json", b"after").unwrap();
        stage_file(Some(&current), &out, "records/new.json", b"new").unwrap();
        stage_file(None, &out, "records/alone.json", b"alone").unwrap();
        assert_eq!(fs::read(out.join("records/same.json")).unwrap(), b"same");
        assert_eq!(
            fs::read(out.join("records/changed.json")).unwrap(),
            b"after"
        );
        assert_eq!(fs::read(out.join("records/new.json")).unwrap(), b"new");
        assert_eq!(fs::read(out.join("records/alone.json")).unwrap(), b"alone");
        assert_eq!(
            fs::read(current.join("records/changed.json")).unwrap(),
            b"before"
        );
        assert_eq!(
            names(&current.join("records")),
            BTreeSet::from(["changed.json".to_owned(), "same.json".into()])
        );
    }
}
