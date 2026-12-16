use super::*;

impl Workflow {
    pub(super) fn references(&self) -> Result<Vec<Value>> {
        let mut references = Vec::new();
        for (path, digest) in obj(&self.state.references)? {
            let text = String::from_utf8(self.store.get(s(digest)?)?)?;
            references.push(json!({"path":path,"text":text}));
        }
        Ok(references)
    }
    pub(super) fn reference_paths(&self) -> Vec<String> {
        self.state
            .references
            .as_object()
            .map(|r| r.keys().cloned().collect())
            .unwrap_or_default()
    }
    /// Reference files are kept by repository-relative path so citations
    /// (`ref:<path>`) stay meaningful outside the run directory.
    pub(super) fn load_references(&self, paths: &[PathBuf]) -> Result<Value> {
        // store.root is <repository>/.arp/work/workflow/<run-id>.
        let root = self.store.root.ancestors().nth(4).map(Path::to_path_buf);
        let mut references = Map::new();
        for path in paths {
            let canonical = crate::data::canonicalize(path)
                .with_context(|| format!("reference not found: {}", path.display()))?;
            ensure!(
                !crate::data::is_link(&fs::symlink_metadata(&canonical)?),
                "linked reference path"
            );
            let bytes = fs::read(&canonical)?;
            ensure!(
                bytes.len() <= MAX_REFERENCE_BYTES,
                "reference exceeds {MAX_REFERENCE_BYTES} bytes: {}",
                path.display()
            );
            let text = String::from_utf8(bytes)
                .with_context(|| format!("reference is not UTF-8 text: {}", path.display()))?;
            let name = root
                .as_deref()
                .and_then(|root| canonical.strip_prefix(root).ok().map(Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from(canonical.file_name().unwrap_or_default()));
            let name = name.to_string_lossy().replace('\\', "/");
            ensure!(
                references
                    .insert(name, json!(self.store.put(text.as_bytes())?))
                    .is_none(),
                "duplicate reference: {}",
                path.display()
            );
        }
        Ok(Value::Object(references))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::transitions::tests::{Run, extraction, input};

    fn run() -> Run {
        Run::new(input(&["doc"], &["A", "B"]), |_| {})
    }

    fn write(path: &Path, bytes: &[u8]) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
        path.to_owned()
    }

    fn refusal(run: &Run, paths: &[PathBuf]) -> String {
        format!("{:#}", run.flow.load_references(paths).unwrap_err())
    }

    #[test]
    fn references_are_named_by_their_path_in_the_project() {
        let run = run();
        let inside = write(&run.temp.path().join("notes/terms.md"), b"# Terms\n");
        let outside_dir = tempfile::tempdir().unwrap();
        let outside = write(&outside_dir.path().join("glossary.txt"), "用語".as_bytes());
        let mut run = run;
        run.flow.state.references = run.flow.load_references(&[inside, outside]).unwrap();
        assert_eq!(
            run.flow.reference_paths(),
            ["glossary.txt", "notes/terms.md"]
        );
        assert_eq!(
            run.flow.references().unwrap(),
            [
                json!({"path":"glossary.txt","text":"用語"}),
                json!({"path":"notes/terms.md","text":"# Terms\n"}),
            ]
        );
    }

    #[test]
    fn a_reference_missing_repeated_too_large_or_not_text_is_refused() {
        let run = run();
        let notes = write(&run.temp.path().join("notes.md"), b"notes");
        assert!(
            refusal(&run, &[run.temp.path().join("absent.md")]).contains("reference not found")
        );
        assert!(refusal(&run, &[notes.clone(), notes.clone()]).contains("duplicate reference"));
        let binary = write(&run.temp.path().join("binary.md"), &[0xff, 0xfe, 0x00]);
        assert!(refusal(&run, &[binary]).contains("reference is not UTF-8 text"));
        let large = write(
            &run.temp.path().join("large.md"),
            &vec![b'x'; MAX_REFERENCE_BYTES + 1],
        );
        assert!(refusal(&run, &[large]).contains("reference exceeds"));
        let limit = write(
            &run.temp.path().join("limit.md"),
            &vec![b'x'; MAX_REFERENCE_BYTES],
        );
        run.flow.load_references(&[limit]).unwrap();
    }

    #[test]
    fn a_run_without_references_has_none() {
        let run = run();
        assert!(run.flow.reference_paths().is_empty());
        assert!(run.flow.references().unwrap().is_empty());
    }

    #[test]
    fn reviewers_are_given_the_references_with_their_guidance() {
        let mut run = run();
        let notes = write(
            &run.temp.path().join("notes.md"),
            b"A means the first state",
        );
        run.flow.state.references = run.flow.load_references(&[notes]).unwrap();
        run.flow.advance().unwrap();
        let task = run.tasks()[0].clone();
        run.submit(&task, &extraction("doc", false));
        let reviews = run.tasks();
        assert!(!reviews.is_empty());
        for task in reviews {
            assert!(task.stage.is_review());
            let context = run.object(&task.context);
            assert_eq!(context["references"]["guidance"], REFERENCE_GUIDANCE);
            assert_eq!(
                context["references"]["documents"],
                json!([{"path":"notes.md","text":"A means the first state"}])
            );
        }
    }
}
