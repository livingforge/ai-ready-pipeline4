//! Document IDs are the originals' paths below the sources folder.
use arp4_cli::data;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn run(root: &Path, args: &[&str], expected_success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .args(["documents", "--root"])
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    let result: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "{args:?}: stdout={}, stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(
        output.status.success(),
        expected_success,
        "{args:?}: {result}"
    );
    result
}

fn message(result: &Value) -> &str {
    result["error"]["message"].as_str().unwrap()
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    run(&root, &["init"], true);
    assert!(
        root.join("docs").is_dir(),
        "init creates the sources folder"
    );
    fs::write(root.join("prompt.txt"), "Automated fixture; no LLM.").unwrap();
    (temp, root)
}

fn original(root: &Path, id: &str, text: &str) {
    let path = root.join("docs").join(id);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn adopt(root: &Path, id: &str) {
    let prompt = root.join("prompt.txt");
    let prompt = prompt.to_str().unwrap();
    run(
        root,
        &[
            "record", id, "--model", "test", "--actor", "test", "--prompt", prompt,
        ],
        true,
    );
    let adopted = run(root, &["adopt", id], true);
    assert_eq!(adopted["document_id"], id);
    assert_eq!(adopted["document"], format!(".arp/documents/{id}"));
    assert_eq!(adopted["state"], "needs_review");
    run(root, &["review", id, "--reviewer", "test"], true);
}

fn status(root: &Path) -> Vec<Value> {
    run(root, &["status", "--full"], true)["items"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn nested_folders_and_japanese_names_are_mirrored_as_ids() {
    let (_temp, root) = project();
    original(&root, "xxx/yyy/仕様.md", "# 仕様\n\n上限は5回\n");
    original(&root, "設計/画面 一覧.txt", "画面一覧\n");

    // The original may be named from the sources folder, the project root or absolutely.
    let nested = "xxx/yyy/仕様.md";
    for (index, source) in [
        nested.to_owned(),
        format!("docs/{nested}"),
        root.join("docs").join(nested).to_str().unwrap().to_owned(),
    ]
    .into_iter()
    .enumerate()
    {
        let imported = run(&root, &["import", &source], true);
        assert_eq!(imported["document_id"], nested, "{source}");
        if index == 0 {
            assert_eq!(imported["proposal"], format!(".arp/changes/{nested}"));
            assert_eq!(imported["state"], "needs_record");
        } else {
            assert_eq!(imported["state"], "unchanged");
            assert_eq!(imported["pending_proposal"], true);
        }
    }
    // Re-import left the single proposal of the document in place.
    assert_eq!(
        fs::read_dir(root.join(".arp/changes/xxx/yyy"))
            .unwrap()
            .count(),
        1
    );
    let japanese = run(&root, &["import", "設計/画面 一覧.txt"], true);
    assert_eq!(japanese["document_id"], "設計/画面 一覧.txt");

    let rows = status(&root);
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(row["proposal"], true, "{row}");
        assert_eq!(row["state"], "needs_record", "{row}");
    }

    for id in [nested, "設計/画面 一覧.txt"] {
        adopt(&root, id);
        let document = root.join(".arp/documents").join(id);
        let meta = data::read(&document.join("document.yml"), None).unwrap();
        assert_eq!(meta["document_id"], id);
        assert_eq!(meta["source"]["path"], format!("docs/{id}"));
        for record in [
            "extraction.json",
            "mappings.yml",
            "formation.json",
            "review.json",
        ] {
            assert!(document.join(record).is_file(), "{id}: {record}");
        }
        assert!(!root.join(".arp/changes").join(id).exists());
    }
    // Adoption removed the proposal folders it emptied.
    assert!(!root.join(".arp/changes/xxx").exists());
    assert!(!root.join(".arp/changes/設計").exists());
    assert!(!root.join(".arp/changes").exists());
    assert!(!root.join(".arp/work").exists());
    let rows = status(&root);
    assert_eq!(
        rows.iter().map(|r| &r["document_id"]).collect::<Vec<_>>(),
        [nested, "設計/画面 一覧.txt"]
    );
    for row in &rows {
        assert_eq!(row["state"], "reviewed", "{row}");
        assert!(row.get("proposal").is_none(), "{row}");
    }

    // Inspection binds the record to the original its ID names.
    let meta_path = root
        .join(".arp/documents")
        .join(nested)
        .join("document.yml");
    let mut meta = data::read(&meta_path, None).unwrap();
    meta["source"]["path"] = json!("docs/設計/画面 一覧.txt");
    data::write(&meta_path, &meta).unwrap();
    let result = run(&root, &["status"], false);
    let invalid = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["state"] == "invalid")
        .unwrap();
    assert_eq!(invalid["document_id"], nested, "{result}");
    assert_eq!(result["summary"]["invalid"], 1);
}

#[test]
fn folder_import_reports_unchanged_skipped_and_missing_originals() {
    let (_temp, root) = project();
    original(&root, "a.md", "# A\n");
    original(&root, "sub/b.txt", "B\n");
    original(&root, "sub/deeper/c.md", "C\n");
    original(&root, "old.xls", "binary");
    original(&root, "notes.bin", "data");
    // Hidden files and Office lock files are not documents.
    original(&root, ".hidden.md", "hidden");
    original(&root, "sub/~$lock.docx", "lock");

    let first = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(
        first["imported"],
        json!(["a.md", "sub/b.txt", "sub/deeper/c.md"])
    );
    assert_eq!(first["unchanged"], json!([]));
    assert_eq!(
        first["skipped"],
        json!([
            {"document_id":"notes.bin","reason":"unsupported format"},
            {"document_id":"old.xls","reason":"binary Office format; save as .xlsx/.xlsm, or convert it with documents convert once the user approves"}
        ])
    );
    assert_eq!(first["failed"], json!([]));
    assert_eq!(first["missing"], json!([]));
    assert_eq!(first["state"], "needs_record");
    assert!(!root.join(".arp/changes/.hidden.md").exists());
    assert!(!root.join(".arp/changes/sub/~$lock.docx").exists());

    // Unchanged proposals are left alone; the proposal is not rewritten.
    let proposal = root.join(".arp/changes/a.md/proposal.json");
    let before = fs::read(&proposal).unwrap();
    let again = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(again["imported"], json!([]));
    assert_eq!(
        again["unchanged"],
        json!(["a.md", "sub/b.txt", "sub/deeper/c.md"])
    );
    assert_eq!(again["state"], "unchanged");
    assert_eq!(fs::read(&proposal).unwrap(), before);

    // Adopted documents are compared with their original as well.
    adopt(&root, "sub/b.txt");
    original(&root, "a.md", "# A changed\n");
    let changed = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(changed["imported"], json!(["a.md"]));
    assert_eq!(
        changed["unchanged"],
        json!(["sub/b.txt", "sub/deeper/c.md"])
    );

    // A folder from the sources folder scopes the import and the missing list.
    fs::remove_file(root.join("docs/sub/b.txt")).unwrap();
    fs::remove_file(root.join("docs/a.md")).unwrap();
    let scoped = run(&root, &["import", "sub", "--full"], true);
    assert_eq!(scoped["imported"], json!([]));
    assert_eq!(scoped["unchanged"], json!(["sub/deeper/c.md"]));
    assert_eq!(scoped["skipped"], json!([]));
    assert_eq!(scoped["missing"], json!(["sub/b.txt"]));
    let all = run(&root, &["import", "docs"], true);
    assert_eq!(all["missing"], json!(["a.md", "sub/b.txt"]));

    let blocked: Vec<_> = status(&root)
        .into_iter()
        .filter(|r| r["state"] == "blocked")
        .collect();
    assert_eq!(blocked.len(), 2);
    for row in blocked {
        assert_eq!(row["blockers"], json!(["source_missing"]), "{row}");
    }
}

/// Sets the `exclude` patterns of the project configuration.
fn exclude(root: &Path, patterns: &[&str]) {
    crate::support::configure(root, "exclude", json!(patterns));
}

#[test]
fn excluded_files_and_folders_are_left_out_of_import_without_being_listed() {
    let (_temp, root) = project();
    original(&root, "a.md", "# A\n");
    original(&root, "sub/b.md", "# B\n");
    original(&root, "sub/旧版/c.md", "# C\n");
    original(&root, "旧版/d.md", "# D\n");
    original(&root, "sub/e.tmp.md", "# E\n");
    original(&root, "draft/f.md", "# F\n");
    original(&root, "sub/draft/g.md", "# G\n");
    // An excluded original in an unsupported format is not listed either.
    original(&root, "旧版/old.xls", "binary");
    exclude(&root, &["(^|/)旧版/", r"\.tmp\.md$", "^draft/$"]);

    let first = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(
        first["imported"],
        json!(["a.md", "sub/b.md", "sub/draft/g.md"])
    );
    assert_eq!(first["skipped"], json!([]));
    assert!(first.get("excluded").is_none(), "{first}");
    assert!(!root.join(".arp/changes/旧版").exists());

    // A file or folder named directly is refused with the pattern excluding it.
    for (target, pattern) in [
        ("docs/sub/旧版/c.md", "(^|/)旧版/"),
        ("docs/sub/e.tmp.md", r"\.tmp\.md$"),
        ("docs/draft/f.md", "^draft/$"),
        ("docs/draft", "^draft/$"),
        ("docs/旧版", "(^|/)旧版/"),
    ] {
        let error = run(&root, &["import", target], false);
        assert!(
            message(&error).contains(&format!("excluded by the pattern {pattern}")),
            "{target}: {error}"
        );
    }
    assert!(!root.join(".arp/changes/draft").exists());
    // Nor is a document moved to an excluded path.
    let error = run(
        &root,
        &[
            "move",
            "sub/draft/g.md",
            "旧版/g.md",
            "--actor",
            "test",
            "--reason",
            "test",
        ],
        false,
    );
    assert!(message(&error).contains("(^|/)旧版/"), "{error}");
    assert!(root.join("docs/sub/draft/g.md").is_file());

    // A document imported before its original was excluded is listed, and
    // removing it keeps the original.
    adopt(&root, "sub/b.md");
    exclude(&root, &["^sub/b"]);
    let again = run(&root, &["import", "sub", "--full"], true);
    assert_eq!(again["unchanged"], json!(["sub/draft/g.md"]));
    assert_eq!(again["excluded"], json!(["sub/b.md"]));
    let error = run(&root, &["import", "docs/sub/b.md"], false);
    assert!(message(&error).contains("^sub/b"), "{error}");
    // An original that is not excluded is still refused.
    let error = run(&root, &["remove", "sub"], false);
    assert!(message(&error).contains("sub/draft/g.md"), "{error}");
    let removed = run(&root, &["remove", "sub/b.md"], true);
    assert_eq!(removed["removed"], json!(["sub/b.md"]));
    assert_eq!(removed["kept_originals"], json!(["sub/b.md"]));
    assert!(removed.get("deleted_originals").is_none(), "{removed}");
    assert!(root.join("docs/sub/b.md").is_file());
    assert!(!root.join(".arp/documents/sub").exists());
    assert!(
        run(&root, &["import", "docs"], true)
            .get("excluded")
            .is_none()
    );
}

#[test]
fn an_exclude_pattern_that_is_not_a_regular_expression_is_refused() {
    let (_temp, root) = project();
    original(&root, "a.md", "# A\n");
    exclude(&root, &["(unclosed"]);
    let error = run(&root, &["import", "docs"], false);
    assert!(
        message(&error).contains("exclude pattern (unclosed of .arp/config.yml"),
        "{error}"
    );
}

#[test]
fn unchanged_and_reproducing_imports_keep_the_review_without_a_proposal() {
    let (_temp, root) = project();
    let id = "sub/reviewed.md";
    original(&root, id, "# Reviewed\n");
    run(&root, &["import", id], true);
    adopt(&root, id);
    let current = root.join(".arp/documents").join(id);
    let review = fs::read(current.join("review.json")).unwrap();
    let mappings = fs::read(current.join("mappings.yml")).unwrap();

    let repeated = run(&root, &["import", id], true);
    assert_eq!(repeated["state"], "unchanged");
    assert_eq!(repeated["pending_proposal"], false);
    assert!(!root.join(".arp/changes").join(id).exists());
    assert_eq!(status(&root)[0]["state"], "reviewed");

    // A forced reextraction reproducing the adopted document leaves no
    // proposal, and neither does an original edited and then put back.
    let forced = run(&root, &["import", id, "--force"], true);
    assert_eq!(forced["state"], "unchanged");
    assert_eq!(forced["pending_proposal"], false);
    assert!(!root.join(".arp/changes").exists());
    original(
        &root,
        id,
        "# Edited
",
    );
    run(&root, &["import", id], true);
    assert!(root.join(".arp/changes").join(id).exists());
    original(
        &root,
        id,
        "# Reviewed
",
    );
    let restored = run(&root, &["import", id], true);
    assert_eq!(restored["state"], "unchanged");
    assert_eq!(restored["pending_proposal"], false);
    let folder = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(folder["pending_proposals"], json!([]));
    assert_eq!(fs::read(current.join("review.json")).unwrap(), review);
    assert_eq!(fs::read(current.join("mappings.yml")).unwrap(), mappings);
    assert!(!root.join(".arp/changes").exists());
    assert_eq!(status(&root)[0]["state"], "reviewed");
}

#[test]
fn discard_removes_only_the_selected_proposal() {
    let (_temp, root) = project();
    original(&root, "a.md", "A");
    original(&root, "sub/b.md", "B");
    run(&root, &["import", "docs"], true);
    let discarded = run(&root, &["discard", "sub/b.md"], true);
    assert_eq!(discarded["state"], "discarded");
    assert!(!root.join(".arp/changes/sub").exists());
    assert!(root.join(".arp/changes/a.md").exists());
    assert!(root.join("docs/sub/b.md").exists());
    let missing = run(&root, &["discard", "sub/b.md"], false);
    assert!(!message(&missing).is_empty());
}

#[test]
fn folder_import_lists_unreadable_originals_and_imports_the_rest() {
    let (_temp, root) = project();
    original(&root, "a.md", "# A\n");
    original(&root, "b/broken.xlsx", "not a zip archive");
    original(&root, "c.md", "# C\n");

    let result = run(&root, &["import", "docs", "--full"], false);
    assert_eq!(result["error"]["code"], "operation_failed", "{result}");
    assert_eq!(result["imported"], json!(["a.md", "c.md"]));
    assert_eq!(result["skipped"], json!([]));
    let failed = result["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 1, "{result}");
    assert_eq!(failed[0]["document_id"], "b/broken.xlsx");
    assert!(!failed[0]["reason"].as_str().unwrap().is_empty());
    assert_eq!(result["state"], "needs_record");
    assert!(!root.join(".arp/changes/b").exists());

    // Imported originals stay unchanged while the unreadable one keeps failing.
    let again = run(&root, &["import", "docs", "--full"], false);
    assert_eq!(again["imported"], json!([]));
    assert_eq!(again["unchanged"], json!(["a.md", "c.md"]));
    assert_eq!(again["failed"][0]["document_id"], "b/broken.xlsx");
    assert_eq!(again["state"], "unchanged");

    fs::remove_file(root.join("docs/b/broken.xlsx")).unwrap();
    let fixed = run(&root, &["import", "docs", "--full"], true);
    assert_eq!(fixed["failed"], json!([]));
}

#[test]
fn remove_deletes_documents_below_a_folder_and_their_empty_parents() {
    let (_temp, root) = project();
    original(&root, "x/y/a.md", "# A\n");
    original(&root, "x/y/z/b.md", "# B\n");
    original(&root, "x/keep.md", "# Keep\n");
    run(&root, &["import", "docs"], true);
    adopt(&root, "x/y/a.md");
    adopt(&root, "x/keep.md");
    // x/y/z/b.md stays a proposal.

    let error = run(&root, &["remove", "x/y"], false);
    assert!(message(&error).contains("originals still exist"), "{error}");
    fs::remove_dir_all(root.join("docs/x/y")).unwrap();
    // A scope that still has an original is refused as a whole.
    let error = run(&root, &["remove", "x"], false);
    assert!(message(&error).contains("x/keep.md"), "{error}");
    assert!(root.join(".arp/documents/x/y/a.md").is_dir());

    let removed = run(&root, &["remove", "x/y"], true);
    assert_eq!(removed["removed"], json!(["x/y/a.md", "x/y/z/b.md"]));
    assert_eq!(removed["state"], "removed");
    assert!(!root.join(".arp/documents/x/y").exists());
    assert!(!root.join(".arp/changes/x").exists());
    assert!(root.join(".arp/documents/x/keep.md/document.yml").is_file());
    // Neither the emptied proposal area nor staging stays behind.
    assert!(!root.join(".arp/changes").exists());
    assert!(!root.join(".arp/work").exists());
    assert_eq!(status(&root).len(), 1);

    let error = run(&root, &["remove", "x/y"], false);
    assert!(
        message(&error).contains("no document at or below"),
        "{error}"
    );
    for invalid in ["../x", "x/../keep.md", "CON.txt", "x./keep.md"] {
        run(&root, &["remove", invalid], false);
    }
    assert!(root.join(".arp/documents/x/keep.md/document.yml").is_file());
}

#[test]
fn records_of_any_length_are_kept_outside_git() {
    let (_temp, root) = project();
    // Its records lie far beyond the 260 characters Windows takes by default.
    let id = format!("long/{}/{}.md", "a".repeat(120), "b".repeat(120));
    original(&root, &id, "# A\n\n本文\n");
    let imported = run(&root, &["import", &id], true);
    assert_eq!(imported["document_id"], id);
    adopt(&root, &id);
    let records = root.join(".arp/documents").join(&id);
    assert!(records.join("content/text.yml").is_file());
    let view = run(&root, &["view", &id], true);
    assert!(view["ok"] == true, "{view}");
}

#[cfg(windows)]
#[test]
fn record_paths_git_without_long_paths_cannot_keep_are_rejected() {
    let (_temp, root) = project();
    git(&root, &["init", "-q"]);
    git(&root, &["config", "core.longpaths", "false"]);
    // `.arp/documents/<ID>/content` is the longest folder of a Markdown
    // document; Git for Windows without long paths makes folders of up to
    // 247 characters, counted from the drive where this clone is.
    let folder = |id: &str| root.join(".arp/documents").join(id).join("content");
    let length = |path: PathBuf| path.to_str().unwrap().encode_utf16().count();
    let base = length(folder("long/.md"));
    let id = |folder_length: usize| format!("long/{}.md", "a".repeat(folder_length - base));
    original(&root, &id(247), "# A\n");
    original(&root, &id(248), "# B\n");
    let accepted = run(&root, &["import", &id(247)], true);
    assert_eq!(accepted["document_id"], id(247));
    let rejected = run(&root, &["import", &id(248)], false);
    assert!(
        message(&rejected).contains("document folder too long for Git on Windows"),
        "{rejected}"
    );
    assert!(message(&rejected).contains("(248 > 247"), "{rejected}");
    assert!(message(&rejected).contains("core.longpaths"), "{rejected}");
    let batch = run(&root, &["import", "long"], false);
    assert_eq!(batch["failed"][0]["document_id"], id(248));
    assert!(
        batch["failed"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("document folder too long"),
        "{batch}"
    );
    assert_eq!(
        fs::read_dir(root.join(".arp/changes/long"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>(),
        [id(247).strip_prefix("long/").unwrap()]
    );

    // A clone that enables long paths keeps it.
    git(&root, &["config", "core.longpaths", "true"]);
    let accepted = run(&root, &["import", &id(248)], true);
    assert_eq!(accepted["document_id"], id(248));
}

#[test]
fn originals_outside_the_sources_folder_and_invalid_ids_are_rejected() {
    let (_temp, root) = project();
    fs::write(root.join("outside.md"), "# Outside\n").unwrap();
    let error = run(&root, &["import", "outside.md"], false);
    assert!(
        message(&error).contains("place the original under the sources folder"),
        "{error}"
    );
    let error = run(&root, &["import", "missing.md"], false);
    assert!(message(&error).contains("original not found"), "{error}");
    assert!(status(&root).is_empty());

    for valid in [
        "xxx/yyy/仕様.xlsx",
        " lead.md",
        "a.b/c.md",
        "設計/画面 一覧.txt",
    ] {
        assert!(data::document_id(valid).is_ok(), "{valid}");
    }
    for invalid in [
        "",
        "/a.md",
        "a//b.md",
        "a/./b.md",
        "a/../b.md",
        "a\\b.md",
        "a:b.md",
        "a?.md",
        "dot./a.md",
        "space /a.md",
        "a.md.",
        "CON.txt",
        "x/nul",
        "x/Com1.md",
        "LPT9",
    ] {
        assert!(data::document_id(invalid).is_err(), "{invalid:?}");
    }
    // An invalid ID is refused before it names a record directory.
    for id in ["CON.txt", "dot./a.md", "a/../b.md"] {
        run(&root, &["status", id], false);
    }

    // Names Windows cannot create can still reach the sources folder from other systems.
    #[cfg(not(windows))]
    for name in ["CON.txt", "trailing.md.", "trailing.md ", "back\\slash.md"] {
        original(&root, name, "# Name\n");
        let error = run(&root, &["import", name], false);
        assert!(error["error"]["message"].is_string(), "{name}: {error}");
        let folder = run(&root, &["import", "docs"], false);
        assert!(folder["error"]["message"].is_string(), "{name}: {folder}");
        fs::remove_file(root.join("docs").join(name)).unwrap();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_clone_keeps_originals_and_records_byte_for_byte_despite_line_ending_settings() {
    let (_temp, root) = project();
    // The repository asks Git to normalize text, as Windows installs and many repositories do.
    fs::write(root.join(".gitattributes"), "* text=auto eol=lf\n").unwrap();
    original(&root, "crlf.md", "# CRLF\r\n\r\n上限は5回\r\n");
    original(&root, "lf.md", "# LF\n\n上限は5回\n");
    fs::write(root.join("prompt.txt"), "Automated fixture;\nno LLM.\n").unwrap();
    run(&root, &["import", "docs"], true);
    adopt(&root, "crlf.md");
    adopt(&root, "lf.md");

    git(&root, &["init", "-q"]);
    git(&root, &["-c", "core.autocrlf=true", "add", "."]);
    git(
        &root,
        &["-c", "core.autocrlf=true", "commit", "-qm", "Adopted"],
    );
    let clone = root.join("clone");
    git(
        &root,
        &[
            "clone",
            "-q",
            "--config",
            "core.autocrlf=true",
            ".",
            "clone",
        ],
    );

    for id in ["crlf.md", "lf.md"] {
        assert_eq!(
            fs::read(clone.join("docs").join(id)).unwrap(),
            fs::read(root.join("docs").join(id)).unwrap(),
            "{id}"
        );
    }
    let import = run(&clone, &["import", "docs", "--full"], true);
    assert_eq!(import["unchanged"], json!(["crlf.md", "lf.md"]), "{import}");
    let check = run(&clone, &["check", "--full"], true);
    assert_eq!(check["summary"], json!({"reviewed": 2}), "{check}");

    // Initializing keeps what a project already wrote and adds the line once.
    let attributes = root.join("docs/.gitattributes");
    fs::write(&attributes, "*.pdf binary").unwrap();
    run(&root, &["init"], true);
    run(&root, &["init"], true);
    assert_eq!(
        fs::read_to_string(&attributes).unwrap(),
        "*.pdf binary\n* -text\n"
    );
}
