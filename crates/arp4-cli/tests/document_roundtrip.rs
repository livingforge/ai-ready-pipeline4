use crate::support::document_fixture;
use crate::support::export_confirmation;
use arp4_cli::data;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/document-roundtrip/fixtures")
        .join(name)
}

fn run(root: &Path, args: &[&str], expected_success: bool) -> Value {
    let _candidate = (args.first() == Some(&"apply") && expected_success)
        .then(|| export_confirmation::prepare(root, args[1]));
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: stdout={:?}, stderr={:?}",
            output.stdout, output.stderr
        )
    });
    assert_eq!(
        output.status.success(),
        expected_success,
        "{args:?}: {result}"
    );
    assert_eq!(result["ok"], expected_success, "{result}");
    result
}

fn parts(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut zip = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut part = zip.by_index(i).unwrap();
            let name = part.name().unwrap().into_owned();
            let mut bytes = Vec::new();
            part.read_to_end(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect()
}

/// Converts the Word fixture into a macro-enabled package with an opaque VBA part.
fn write_docm(source: &Path, destination: &Path) {
    let mut output = ZipWriter::new(fs::File::create(destination).unwrap());
    for (name, bytes) in parts(source) {
        let bytes = match name.as_str() {
            "[Content_Types].xml" => String::from_utf8(bytes)
                .unwrap()
                .replace(
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
                    "application/vnd.ms-word.document.macroEnabled.main+xml",
                )
                .replace(
                    "<Default Extension=\"xml\"",
                    "<Default Extension=\"bin\" ContentType=\"application/vnd.ms-office.vbaProject\"/><Default Extension=\"xml\"",
                )
                .into_bytes(),
            "word/_rels/document.xml.rels" => String::from_utf8(bytes)
                .unwrap()
                .replace(
                    "</Relationships>",
                    "<Relationship Id=\"rIdVba\" Type=\"http://schemas.microsoft.com/office/2006/relationships/vbaProject\" Target=\"vbaProject.bin\"/></Relationships>",
                )
                .into_bytes(),
            _ => bytes,
        };
        output
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut output, &bytes).unwrap();
    }
    output
        .start_file("word/vbaProject.bin", SimpleFileOptions::default())
        .unwrap();
    std::io::Write::write_all(&mut output, b"opaque VBA project").unwrap();
    output.finish().unwrap();
}

#[test]
fn yaml_edits_reach_new_excel_through_cli_and_preserve_original() {
    let temp = tempfile::tempdir().unwrap();
    // Optional retained workspace for opening the actual original/YAML/result in an editor.
    let root = std::env::var_os("ARP4_ROUNDTRIP_OUTPUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| temp.path().join("project"));
    assert!(!root.exists(), "use a new ARP4_ROUNDTRIP_OUTPUT directory");
    fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(root).unwrap();
    run(&root, &["init"], true);
    let source = root.join("docs/order.xlsx");
    fs::copy(fixture("order.xlsx"), &source).unwrap();
    let original = fs::read(&source).unwrap();
    // A path from the sources folder names the original; its ID is that path.
    let imported = run(&root, &["import", "order.xlsx"], true);
    let id = imported["document_id"].as_str().unwrap();
    assert_eq!(id, "order.xlsx");
    // Agent-facing paths are project-relative; the root was given or discovered.
    assert_eq!(imported["proposal"], ".arp/changes/order.xlsx");
    let content = root
        .join(imported["proposal"].as_str().unwrap())
        .join("content/受注.yml");
    let mut page = document_fixture::read(&content, None).unwrap();
    assert_eq!(page["blocks"]["table-1"]["rows"]["r2"]["A"], "原本の商品");
    let row = &mut page["blocks"]["table-1"]["rows"]["r2"];
    row["A"] = json!("変更後の商品 & <確認>\n二行目");
    row["B"] = json!(7);
    row["C"] = json!(1500.25);
    row["D"] = json!(true);
    document_fixture::write(&content, &page).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(
        &prompt,
        "Synthetic automated YAML edits; no LLM formation performed.",
    )
    .unwrap();
    run(
        &root,
        &[
            "record",
            id,
            "--model",
            "test",
            "--actor",
            "test",
            "--prompt",
            prompt.to_str().unwrap(),
        ],
        true,
    );
    let adopted = run(&root, &["adopt", id], true);
    assert_eq!(adopted["document"], ".arp/documents/order.xlsx");

    let content = root.join(".arp/documents/order.xlsx/content/受注.yml");
    let mut page = document_fixture::read(&content, None).unwrap();
    page["blocks"]["table-1"]["rows"]["r2"]["F"] = json!("=SUM(1,2)");
    document_fixture::write(&content, &page).unwrap();
    let output = root.join(".arp/cache/export/order-updated.xlsx");
    let export = [
        "export",
        id,
        "--out",
        output.to_str().unwrap(),
        "--no-render",
    ];
    run(&root, &export, false); // Editing adopted YAML invalidates review.
    assert!(!output.exists());
    run(&root, &["check", id], true);
    run(&root, &["review", id, "--reviewer", "test"], true);
    run(&root, &["check", id, "--require-reviewed"], true);
    // Planning exports list details as pages; hashes only on request.
    let planned = run(&root, &["export", id], true);
    assert_eq!(planned["state"], "planned");
    assert_eq!(planned["summary"]["changes"], 5);
    assert_eq!(
        planned["page"]["total"],
        planned["items"].as_array().unwrap().len()
    );
    assert!(planned.get("source_sha256").is_none() && planned.get("content").is_none());
    let hashed = run(&root, &["export", id, "--include-hashes"], true);
    assert_eq!(hashed["source_sha256"].as_str().unwrap().len(), 64);
    assert_eq!(hashed["content"].as_str().unwrap().len(), 64);
    let exported = run(&root, &export, true);
    // The written export answers with counts and the report path, not the details.
    assert_eq!(exported["state"], "written");
    assert_eq!(exported["output"], json!(output));
    assert_eq!(
        exported["report"],
        json!(output.with_extension("xlsx.report.json"))
    );
    assert_eq!(exported["summary"]["changes"], 5);
    for absent in [
        "written",
        "changes",
        "excluded",
        "items",
        "content",
        "output_sha256",
    ] {
        assert!(exported.get(absent).is_none(), "{absent}: {exported}");
    }
    let report = document_fixture::read(&output.with_extension("xlsx.report.json"), None).unwrap();
    assert_eq!(report["written"], true);
    assert_eq!(report["complete"], true);
    let changes = report["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 5);
    for (address, expected) in [
        ("A2", json!("変更後の商品 & <確認>\n二行目")),
        ("B2", json!(7)),
        ("C2", json!(1500.25)),
        ("D2", json!(true)),
        ("F2", json!("=SUM(1,2)")),
    ] {
        assert!(
            changes
                .iter()
                .any(|c| c["cell"] == address && c["after"] == expected),
            "{address}: {report}"
        );
    }

    // Inspect OOXML directly: do not use the writer's own parser as the oracle.
    let before = parts(&source);
    let after = parts(&output);
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    for (name, bytes) in &before {
        if ![
            "xl/workbook.xml",
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml",
        ]
        .contains(&name.as_str())
        {
            assert_eq!(bytes, &after[name], "unexpected change to {name}");
        }
    }
    let sheet = std::str::from_utf8(&after["xl/worksheets/sheet1.xml"]).unwrap();
    let xml = roxmltree::Document::parse(sheet).unwrap();
    let cell = |address: &str| {
        xml.descendants()
            .find(|n| n.has_tag_name("c") && n.attribute("r") == Some(address))
            .unwrap()
    };
    let text = |address: &str, tag: &str| {
        cell(address)
            .descendants()
            .find(|n| n.has_tag_name(tag))
            .and_then(|n| n.text())
            .unwrap()
    };
    assert_eq!(text("A2", "t"), "変更後の商品 & <確認>\n二行目");
    assert_eq!(text("B2", "v"), "7");
    assert_eq!(text("C2", "v"), "1500.25");
    assert_eq!(cell("D2").attribute("t"), Some("b"));
    assert_eq!(text("D2", "v"), "1");
    assert_eq!(text("F2", "t"), "=SUM(1,2)");
    assert!(!cell("F2").descendants().any(|n| n.has_tag_name("f")));
    assert_eq!(text("E2", "f"), "B2*C2");
    assert_eq!(text("E3", "f"), "B3*C3");
    assert_eq!(text("A3", "t"), "保持する商品");
    assert!(
        xml.descendants()
            .any(|n| n.has_tag_name("mergeCell") && n.attribute("ref") == Some("A5:C5"))
    );
    assert_eq!(fs::read(&source).unwrap(), original);
    let saved = fs::read(&output).unwrap();
    run(&root, &export, false); // Existing output cannot be overwritten.
    assert_eq!(fs::read(&output).unwrap(), saved);
    assert_eq!(fs::read(&source).unwrap(), original);
    assert!(!root.join("knowledge").exists());
    assert!(!root.join(".arp/originals").exists());
    assert!(!root.join(".arp/evidence").exists());
    assert!(!root.join(imported["proposal"].as_str().unwrap()).exists());
    let meta =
        document_fixture::read(&root.join(".arp/documents/order.xlsx/document.yml"), None).unwrap();
    assert_eq!(meta["source"]["path"], "docs/order.xlsx");
    // Moving the repository preserves all source references; apply on an isolated copy.
    let moved = temp.path().join("moved");
    for (name, path) in data::files(&root).unwrap() {
        data::immutable(
            &data::under(&moved, &name).unwrap(),
            &fs::read(path).unwrap(),
        )
        .unwrap();
    }
    let moved = dunce::canonicalize(moved).unwrap();
    let applied = run(
        &moved,
        &[
            "apply",
            id,
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    );
    assert_eq!(applied["state"], "adopted", "{applied}");
    // apply summarizes its write-back report like export does.
    let applied_report = &applied["report"];
    assert_eq!(applied_report["summary"]["changes"], 5);
    assert_eq!(applied_report["complete"], true);
    assert!(
        applied_report["changed_parts"]
            .as_array()
            .unwrap()
            .contains(&json!("xl/worksheets/sheet1.xml"))
    );
    for absent in [
        "changes",
        "excluded",
        "unreflected",
        "content",
        "source_sha256",
        "output_sha256",
        "written",
        "schema_version",
    ] {
        assert!(applied_report.get(absent).is_none(), "{absent}: {applied}");
    }
    assert_eq!(parts(&moved.join("docs/order.xlsx")), after);
    assert!(applied.get("proposal").is_none(), "{applied}");
    let fresh = moved.join(".arp/documents/order.xlsx/content/受注.yml");
    let fresh = document_fixture::read(&fresh, None).unwrap();
    assert_eq!(fresh["blocks"]["table-1"]["rows"]["r2"]["B"], 7);
    // What apply extracted again holds the original as written: no review
    // waits on it.
    let status = run(&moved, &["status", id], true);
    assert_eq!(
        status["items"][0]["state"], "adopted_as_extracted",
        "{status}"
    );
    run(
        &moved,
        &[
            "apply",
            id,
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        false,
    ); // Old review cannot authorize another write.
    // A moved original is a new document: its ID is its new path.
    fs::create_dir(moved.join("docs/archive")).unwrap();
    fs::rename(
        moved.join("docs/order.xlsx"),
        moved.join("docs/archive/order.xlsx"),
    )
    .unwrap();
    let status = run(&moved, &["status", "--full"], true);
    let rows = status["items"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{status}");
    for row in rows {
        assert_eq!(row["document_id"], "order.xlsx", "{row}");
        assert_eq!(row["state"], "blocked", "{row}");
        assert_eq!(row["blockers"], json!(["source_missing"]), "{row}");
    }
    // The old ID cannot import the moved original.
    let error = run(&moved, &["import", "order.xlsx"], false);
    assert!(error["error"]["message"].is_string(), "{error}");
    let relocated = run(&moved, &["import", "archive/order.xlsx"], true);
    assert_eq!(relocated["document_id"], "archive/order.xlsx");
    assert_eq!(relocated["proposal"], ".arp/changes/archive/order.xlsx");
    let relocated_meta = document_fixture::read(
        &moved
            .join(relocated["proposal"].as_str().unwrap())
            .join("document.yml"),
        None,
    )
    .unwrap();
    assert_eq!(relocated_meta["document_id"], "archive/order.xlsx");
    assert_eq!(relocated_meta["source"]["path"], "docs/archive/order.xlsx");
    // The folder import finds the moved original unchanged and reports the old ID.
    let folder = run(&moved, &["import", "docs", "--full"], true);
    assert_eq!(folder["imported"], json!([]));
    assert_eq!(folder["unchanged"], json!(["archive/order.xlsx"]));
    assert_eq!(folder["skipped"], json!([]));
    assert_eq!(folder["missing"], json!(["order.xlsx"]));
    assert_eq!(folder["state"], "unchanged");
    // Removal refuses documents whose originals still exist.
    let refused = run(&moved, &["remove", "archive"], false);
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("archive/order.xlsx"),
        "{refused}"
    );
    assert!(moved.join(".arp/changes/archive/order.xlsx").is_dir());
    let removed = run(&moved, &["remove", "order.xlsx"], true);
    assert_eq!(removed["removed"], json!(["order.xlsx"]));
    assert_eq!(removed["state"], "removed");
    assert!(!moved.join(".arp/documents/order.xlsx").exists());
    assert!(!moved.join(".arp/changes/order.xlsx").exists());
    assert!(moved.join(".arp/changes/archive/order.xlsx").is_dir());
    assert_eq!(
        run(&moved, &["import", "docs", "--full"], true)["missing"],
        json!([])
    );
    run(&moved, &["remove", "order.xlsx"], false);
}

#[test]
fn pdf_word_and_powerpoint_yaml_roundtrip() {
    for extension in ["pdf", "docx", "docm", "pptx"] {
        let temp = tempfile::tempdir().unwrap();
        let retained = std::env::var_os("ARP4_TEXT_ROUNDTRIP_OUTPUT").map(PathBuf::from);
        let root = retained.as_deref().unwrap_or(temp.path()).join(extension);
        assert!(
            !root.exists(),
            "use a new ARP4_TEXT_ROUNDTRIP_OUTPUT directory"
        );
        fs::create_dir_all(&root).unwrap();
        let root = dunce::canonicalize(root).unwrap();
        let root = root.as_path();
        let name = format!("order.{extension}");
        fs::create_dir_all(root.join("docs")).unwrap();
        if extension == "docm" {
            write_docm(&fixture("order.docx"), &root.join("docs").join(&name));
        } else {
            fs::copy(fixture(&name), root.join("docs").join(&name)).unwrap();
        }
        let original = fs::read(root.join("docs").join(&name)).unwrap();
        run(root, &["init"], true);
        let imported = run(root, &["import", &name], true);
        let id = imported["document_id"].as_str().unwrap();
        let container = match extension {
            "pdf" => "page-1",
            "docx" | "docm" => "document",
            _ => "slide-1",
        };
        let proposal = root.join(imported["proposal"].as_str().unwrap());
        let content = proposal.join(format!("content/{container}.yml"));
        let mut page = document_fixture::read(&content, None).unwrap();
        let rows = page["blocks"]["table-1"]["rows"].as_object_mut().unwrap();
        let (_, row) = rows
            .iter_mut()
            .find(|(_, r)| {
                r["A"]
                    .as_str()
                    .is_some_and(|v| v.contains("Original product"))
            })
            .unwrap();
        let changed = if extension == "pdf" {
            "Updated product        7             1500.25"
        } else {
            "  更新した商品 & <確認>  "
        };
        row["A"] = json!(changed);
        document_fixture::write(&content, &page).unwrap();
        let prompt = root.join("prompt.txt");
        fs::write(
            &prompt,
            "Synthetic automated text edits; no LLM formation performed.",
        )
        .unwrap();
        run(
            root,
            &[
                "record",
                id,
                "--model",
                "test",
                "--actor",
                "test",
                "--prompt",
                prompt.to_str().unwrap(),
            ],
            true,
        );
        run(root, &["adopt", id], true);
        let content = root.join(format!(".arp/documents/{id}/content/{container}.yml"));
        let mut page = document_fixture::read(&content, None).unwrap();
        page["blocks"]["table-1"]["rows"]["r1"]["A"] = json!("Reviewed order");
        document_fixture::write(&content, &page).unwrap();
        let output = root.join(format!(".arp/cache/export/order-updated.{extension}"));
        let export = [
            "export",
            id,
            "--out",
            output.to_str().unwrap(),
            "--no-render",
        ];
        run(root, &export, false);
        assert!(!output.exists());
        run(root, &["review", id, "--reviewer", "test"], true);
        run(root, &["export", id], true);
        run(root, &export, true);
        let report = document_fixture::read(
            &output.with_extension(format!("{extension}.report.json")),
            None,
        )
        .unwrap();
        assert_eq!(report["complete"], true);
        assert_eq!(report["text_changes"], 2);
        assert_eq!(report["format"], extension);
        if extension == "pdf" {
            let doc = lopdf::Document::load(&output).unwrap();
            let text = doc.extract_text(&[1]).unwrap();
            assert!(text.contains(changed), "{text}");
            assert!(text.contains("Reviewed order"));
            assert!(!text.contains("Original product"));
            let before = lopdf::Document::load(root.join("docs").join(&name)).unwrap();
            assert_eq!(doc.get_pages().len(), before.get_pages().len());
            for (id, object) in &before.objects {
                if !before.get_pages().values().any(|p| p == id) {
                    assert_eq!(&doc.objects[id], object, "PDF object changed: {id:?}");
                }
            }
        } else {
            let before = parts(&root.join("docs").join(&name));
            let after = parts(&output);
            assert_eq!(
                before.keys().collect::<Vec<_>>(),
                after.keys().collect::<Vec<_>>()
            );
            if extension == "docm" {
                assert_eq!(after["word/vbaProject.bin"], b"opaque VBA project");
            }
            let changed_part = if matches!(extension, "docx" | "docm") {
                "word/document.xml"
            } else {
                "ppt/slides/slide1.xml"
            };
            for (name, bytes) in &before {
                if name != changed_part {
                    assert_eq!(bytes, &after[name], "unexpected modification: {name}");
                }
            }
            let body = std::str::from_utf8(&after[changed_part]).unwrap();
            let xml = roxmltree::Document::parse(body).unwrap();
            assert!(
                xml.descendants()
                    .any(|n| n.is_text() && n.text() == Some(changed))
            );
            assert!(
                xml.descendants()
                    .any(|n| n.is_text() && n.text() == Some("Reviewed order"))
            );
        }
        assert_eq!(fs::read(root.join("docs").join(&name)).unwrap(), original);
        let saved = fs::read(&output).unwrap();
        run(root, &export, false);
        assert_eq!(fs::read(&output).unwrap(), saved);
        // The exported document is a valid input for the same workflow.
        let reimport = run(root, &["import", output.to_str().unwrap()], false);
        // .arp artifacts are outside the sources folder, so they are not originals.
        assert!(
            reimport["error"]["message"]
                .as_str()
                .unwrap()
                .contains("place the original under the sources folder"),
            "{reimport}"
        );
        let copy = root.join(format!("docs/exported/reimport.{extension}"));
        fs::create_dir(root.join("docs/exported")).unwrap();
        fs::copy(&output, &copy).unwrap();
        let reimported = run(root, &["import", copy.to_str().unwrap()], true);
        assert_eq!(
            reimported["document_id"],
            format!("exported/reimport.{extension}")
        );
    }
}

#[test]
fn unedited_export_keeps_original_bytes() {
    for extension in ["xlsx", "docx", "pptx", "pdf"] {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let root = root.as_path();
        let name = format!("order.{extension}");
        run(root, &["init"], true);
        fs::copy(fixture(&name), root.join("docs").join(&name)).unwrap();
        let original = fs::read(root.join("docs").join(&name)).unwrap();
        let imported = run(root, &["import", &format!("docs/{name}")], true);
        let id = imported["document_id"].as_str().unwrap();
        assert_eq!(id, name);
        let prompt = root.join("prompt.txt");
        fs::write(&prompt, "No edits.").unwrap();
        run(
            root,
            &[
                "record",
                id,
                "--model",
                "test",
                "--actor",
                "test",
                "--prompt",
                prompt.to_str().unwrap(),
            ],
            true,
        );
        run(root, &["adopt", id], true);
        run(root, &["review", id, "--reviewer", "test"], true);
        let output = root.join(format!(".arp/cache/export/order.{extension}"));
        run(
            root,
            &[
                "export",
                id,
                "--out",
                output.to_str().unwrap(),
                "--no-render",
            ],
            true,
        );
        let report = document_fixture::read(
            &output.with_extension(format!("{extension}.report.json")),
            None,
        )
        .unwrap();
        assert_eq!(report["changes"], json!([]), "{extension}");
        // Rebuilding the ZIP or PDF would change the hash without any edit.
        assert!(fs::read(&output).unwrap() == original, "{extension}");
        assert_eq!(
            report["output_sha256"], report["source_sha256"],
            "{extension}"
        );
    }
}
