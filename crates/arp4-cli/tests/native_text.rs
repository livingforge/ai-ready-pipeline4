use arp4_cli::{data, document_source::Source, documents::Store, specifications};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path, process::Command};

#[test]
fn native_text_preserves_original_bytes_and_physical_line_locations() {
    let temp = tempfile::tempdir().unwrap();
    for extension in ["txt", "TXT"] {
        let path = temp.path().join(format!("source.{extension}"));
        for (original, expected) in [
            (
                "\u{feff}# 要件\r\n\r\n  制限は5回😀\t \r\n```\n<raw>&text\n```",
                vec!["# 要件", "", "  制限は5回😀\t ", "```", "<raw>&text", "```"],
            ),
            ("first\n\n", vec!["first", ""]),
            ("\n", vec![""]),
            ("", vec![]),
            ("\u{feff}", vec![]),
        ] {
            fs::write(&path, original).unwrap();
            let source = Source::open(&path).unwrap();
            assert_eq!(source.raw(), original.as_bytes());
            assert_eq!(source.parser(), "native-text/1");
            let sheet = &source.sheets()[0];
            assert_eq!(sheet["part"], "text:lines");
            let cells = sheet["cells"].as_array().unwrap();
            assert_eq!(cells.len(), expected.len());
            for (i, text) in expected.iter().enumerate() {
                assert_eq!(cells[i]["address"], format!("A{}", i + 1));
                assert_eq!(cells[i]["value"], *text);
            }
            let out = temp.path().join("export.txt");
            assert!(
                source
                    .patch(
                        &out,
                        &arp4_cli::document_source::Edits {
                            operations: &[],
                            changes: &[],
                            formulas: &[],
                            fonts: &[],
                            assets: &BTreeMap::new()
                        }
                    )
                    .is_err()
            );
            assert!(!out.exists());
            assert_eq!(fs::read(&path).unwrap(), original.as_bytes());
        }
    }
}

#[test]
fn direct_edits_reimport_with_fresh_evidence_and_review() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    fs::create_dir_all(root.join("docs")).unwrap();
    let prompt = root.join("review.txt");
    fs::write(&prompt, "Automated fixture review; no model invocation.").unwrap();
    for extension in ["txt", "md"] {
        let relative = format!("docs/requirements.{extension}");
        let path = root.join(&relative);
        let original = "\u{feff}# ログイン\r\n\r\n失敗は5回まで\r\n";
        fs::write(&path, original).unwrap();
        let imported = store.import(Path::new(&relative)).unwrap();
        let proposal = Path::new(imported["proposal"].as_str().unwrap());
        let initial = specifications::capture(&[proposal.join("extraction.json")], None).unwrap();
        assert_eq!(initial.sources.len(), 2);
        let evidence = &initial.sources[1];
        assert_eq!(evidence.text, "失敗は5回まで");
        assert_eq!(
            evidence
                .context
                .as_ref()
                .unwrap()
                .position
                .as_ref()
                .unwrap()
                .line_start,
            3
        );

        // The captured input is also consumable by the real semantic workflow CLI.
        let input = root.join(format!("{extension}-input.json"));
        data::write(&input, &serde_json::to_value(&initial).unwrap()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
            .args(["spec", "workflow", "--root"])
            .arg(&root)
            .args(["--run-id", extension, "init", "--input"])
            .arg(&input)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        let id = imported["document_id"].as_str().unwrap();
        store.record(id, "test", "test", &prompt).unwrap();
        store.adopt(id).unwrap();
        store.review(id, "test").unwrap();
        assert_eq!(id, format!("requirements.{extension}"));
        let document = root.join(format!(".arp/documents/{id}"));
        assert!(store.inspect(&document, true).unwrap().reviewed);
        assert!(
            store
                .export(id, None, false)
                .unwrap_err()
                .to_string()
                .contains("direct editing")
        );
        assert!(store.apply(id, "fixture", "fixture", true, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), original.as_bytes());

        let edited = "# ログイン\n注記\n\n失敗は3回まで";
        fs::write(&path, edited).unwrap();
        assert!(!store.inspect(&document, false).unwrap().source_current);
        let imported = store.import(Path::new(&relative)).unwrap();
        let proposal = Path::new(imported["proposal"].as_str().unwrap());
        assert!(!store.inspect(proposal, false).unwrap().reviewed);
        let next = specifications::capture(&[proposal.join("extraction.json")], None).unwrap();
        assert_ne!(initial.revisions, next.revisions);
        assert_eq!(next.sources[2].text, "失敗は3回まで");
        assert_eq!(
            next.sources[2]
                .context
                .as_ref()
                .unwrap()
                .position
                .as_ref()
                .unwrap()
                .line_start,
            4
        );
        assert_ne!(next.sources[2].id, evidence.id);
        let id = imported["document_id"].as_str().unwrap();
        store.record(id, "test", "test", &prompt).unwrap();
        store.adopt(id).unwrap();
        store.review(id, "test").unwrap();
        assert!(store.inspect(&document, true).unwrap().source_current);
        assert_eq!(fs::read(&path).unwrap(), edited.as_bytes());
    }
}

#[test]
fn derived_body_and_structural_edits_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    fs::write(root.join("docs/requirements.md"), "# 要件\n本文").unwrap();
    let imported = store.import(Path::new("requirements.md")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let page_path = proposal.join("content/text.yml");
    let original = data::read(&page_path, None).unwrap();
    let mut edited = original.clone();
    edited["elements"][1]["text"] = json!("変更");
    data::write(&page_path, &edited).unwrap();
    assert!(
        store
            .inspect(proposal, false)
            .err()
            .unwrap()
            .to_string()
            .contains("read-only derived view")
    );
    data::write(&page_path, &original).unwrap();
    let mappings_path = proposal.join("mappings.yml");
    let mut mappings = data::read(&mappings_path, None).unwrap();
    mappings["operations"] = json!([{"id":"insert-1","kind":"insert_rows","sheet":"text","at":1,"count":1,"reason":"test"}]);
    data::write(&mappings_path, &mappings).unwrap();
    assert!(
        store
            .inspect(proposal, false)
            .err()
            .unwrap()
            .to_string()
            .contains("row operations apply to Excel, Word, PowerPoint and HTML documents")
    );
}

#[test]
fn rejects_unsupported_encoding_binary_and_generated_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let path = root.join("docs/input.txt");
    for bytes in [&b"\xff\xfea\0"[..], &b"\x82\xa0"[..], &b"a\0b"[..]] {
        fs::write(&path, bytes).unwrap();
        assert!(store.import(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!root.join(".arp/changes/input.txt").exists());
    }
    let output = root.join(".arp/cache/output/generated.md");
    fs::create_dir_all(output.parent().unwrap()).unwrap();
    fs::write(&output, "generated text").unwrap();
    assert!(
        store
            .import(&output)
            .unwrap_err()
            .to_string()
            .contains("place the original under the sources folder")
    );
}

#[test]
fn empty_documents_have_no_evidence_and_text_budgets_are_enforced() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let path = root.join("docs/empty.txt");
    fs::write(&path, "").unwrap();
    let imported = store.import(&path).unwrap();
    let extraction = Path::new(imported["proposal"].as_str().unwrap()).join("extraction.json");
    assert!(
        specifications::capture(&[extraction], None)
            .unwrap_err()
            .to_string()
            .contains("no extractable source text")
    );

    // Import reads a text original up to max_text_original_mib of the
    // configuration; 3 MiB of lines of 64 bytes.
    let oversized = root.join("docs/oversized.md");
    fs::write(&oversized, format!("{}\n", "a".repeat(63)).repeat(49_152)).unwrap();
    crate::support::configure(&root, "max_text_original_mib", json!(2));
    let error = store.import(&oversized).unwrap_err().to_string();
    assert!(
        error.contains("oversized.md takes 3 MiB, over the 2 MiB that max_text_original_mib"),
        "{error}"
    );
    assert!(!root.join(".arp/changes/oversized.md").exists());
    crate::support::configure(&root, "max_text_original_mib", json!(3));
    store.import(&oversized).unwrap();
    // No original is read past the size of any.
    fs::File::create(&oversized)
        .unwrap()
        .set_len(512 * 1024 * 1024 + 1)
        .unwrap();
    assert!(
        Source::open(&oversized)
            .err()
            .unwrap()
            .to_string()
            .contains("size budget")
    );
    fs::write(&oversized, "\n".repeat(1_048_577)).unwrap();
    assert!(
        Source::open(&oversized)
            .err()
            .unwrap()
            .to_string()
            .contains("line budget")
    );
}
