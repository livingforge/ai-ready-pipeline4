//! The content of a document in reading order: the Markdown view, and new
//! Word, Excel and PowerPoint files written from it and read back.
use arp4_cli::documents::Store;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn project(name: &str) -> (tempfile::TempDir, Store) {
    let bytes = fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures")
            .join(name),
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(temp.path().join("docs").join(name), bytes).unwrap();
    store.import(&temp.path().join("docs").join(name)).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store.record(name, "fixture", "fixture", &prompt).unwrap();
    store.adopt(name).unwrap();
    (temp, store)
}

fn run(store: &Store, args: &[&str]) -> (bool, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(&store.root)
        .arg("documents")
        .args(args)
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    (output.status.success(), reply)
}

fn cli(store: &Store, args: &[&str]) -> Value {
    let (ok, reply) = run(store, args);
    assert!(ok, "{args:?}: {reply}");
    reply
}

/// The managed files of the document `id`, with their bytes.
fn records(store: &Store, id: &str) -> Vec<(String, Vec<u8>)> {
    arp4_cli::data::files(&store.document(id).unwrap())
        .unwrap()
        .into_iter()
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect()
}

/// The content pages of the proposal of `id`, one after another.
fn proposed_content(store: &Store, id: &str) -> String {
    let dir = store.proposal(id).unwrap().join("content");
    let mut names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    names
        .iter()
        .map(|path| fs::read_to_string(path).unwrap())
        .collect()
}

#[test]
fn a_markdown_view_holds_the_content_in_reading_order_with_what_it_changes() {
    let (_temp, store) = project("order.xlsx");
    let inspected = store
        .inspect(&store.document("order.xlsx").unwrap(), false)
        .unwrap();
    let edit = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture",
        "reason":"View of an edited value","edits":[
            {"sheet":"受注","cell":"A2","before":"原本の商品","after":"表示 & <確認>"}]});
    fs::write(store.root.join("edits.json"), edit.to_string()).unwrap();
    cli(&store, &["values", "order.xlsx", "--input", "edits.json"]);
    let kept = records(&store, "order.xlsx");

    let reply = cli(&store, &["view", "order.xlsx", "--format", "md"]);
    assert_eq!(reply["state"], "saved", "{reply}");
    let view = &reply["views"][0];
    assert_eq!(view["view"], ".arp/view/order.xlsx.md");
    assert_eq!(view["differences"], 1, "{reply}");
    assert_eq!(view["pages"], 2, "{reply}");
    assert_eq!(
        fs::read_to_string(store.root.join(".arp/view/order.xlsx.md")).unwrap(),
        "# order.xlsx

## 受注

| 商品 | 数量 | 単価 | 承認 | 金額 | 備考 |
|---|---|---|---|---|---|
| 表示 & \\<確認> | 2 | 1200.5 | false | `=B2*C2` | 変更前 |
| 保持する商品 | 3 | 500 | true | `=B3*C3` | 保持する備考 |

結合見出し

## 保持

別シートは変更しない

## 内容の変更

| 場所 | 内容の値 | 原本との違い |
|---|---|---|
| 受注 A2 | 表示 & \\<確認> | 原本: 原本の商品 |
"
    );
    // Nothing but the view is written, and the page drawn as the original
    // lays it out stands beside it.
    assert_eq!(records(&store, "order.xlsx"), kept);
    cli(&store, &["view", "order.xlsx"]);
    assert!(store.root.join(".arp/view/order.xlsx.html").is_file());
    assert!(store.root.join(".arp/view/order.xlsx.md").is_file());

    // A proposal's view is written beside, and goes with the proposal.
    cli(&store, &["import", "docs/order.xlsx", "--force"]);
    let proposal = cli(
        &store,
        &["view", "order.xlsx", "--proposal", "--format", "md"],
    );
    assert_eq!(
        proposal["views"][0]["view"],
        ".arp/view/proposal/order.xlsx.md"
    );
    cli(&store, &["discard", "order.xlsx"]);
    assert!(!store.arp.join("view/proposal").exists());
    assert!(store.root.join(".arp/view/order.xlsx.md").is_file());
}

#[test]
fn a_markdown_view_reads_each_format() {
    for (id, text) in [
        ("order.docx", "Synthetic order"),
        ("order.pptx", "Synthetic order"),
        ("order.pdf", "Synthetic order"),
    ] {
        let (_temp, store) = project(id);
        let reply = cli(&store, &["view", id, "--format", "md"]);
        let view = reply["views"][0]["view"].as_str().unwrap();
        let markdown = fs::read_to_string(store.root.join(view)).unwrap();
        assert!(
            markdown.starts_with(&format!("# {id}\n")),
            "{id}: {markdown}"
        );
        assert!(markdown.contains(text), "{id}: {markdown}");
    }
}

#[test]
fn a_document_is_written_in_each_other_format_and_read_back() {
    for (id, texts) in [
        (
            "order.xlsx",
            &[
                "保持する商品",
                "保持する備考",
                "結合見出し",
                "別シートは変更しない",
            ][..],
        ),
        ("order.docx", &["Synthetic order"][..]),
        ("order.pptx", &["Synthetic order"][..]),
        ("order.pdf", &["Synthetic order"][..]),
    ] {
        let (_temp, store) = project(id);
        let kept = records(&store, id);
        let original = fs::read(store.root.join("docs").join(id)).unwrap();
        for format in ["docx", "xlsx", "pptx"] {
            let out = format!("docs/made/{id}.{format}");
            let reply = cli(&store, &["transform", id, "--out", &out]);
            assert_eq!(reply["state"], "saved", "{id} {format}: {reply}");
            assert_eq!(reply["format"], format, "{reply}");
            assert_eq!(reply["out"], out, "{reply}");
            // The new file is read as an original of its format, and
            // holds the texts of the content.
            let made = format!("made/{id}.{format}");
            let imported = cli(&store, &["import", &out]);
            assert_eq!(imported["document_id"], made, "{imported}");
            let content = proposed_content(&store, &made);
            for text in texts {
                assert!(content.contains(text), "{id} {format}: {text}\n{content}");
            }
        }
        // The document and its original are as they were.
        assert_eq!(records(&store, id), kept, "{id}");
        assert_eq!(
            fs::read(store.root.join("docs").join(id)).unwrap(),
            original
        );
    }
}

#[test]
fn a_workbook_keeps_its_values_typed_and_tells_what_a_format_leaves_out() {
    let (_temp, store) = project("order.xlsx");
    let reply = cli(
        &store,
        &["transform", "order.xlsx", "--out", "docs/copy.xlsx"],
    );
    // A formula names cells of the original, which are elsewhere now.
    assert_eq!(
        reply["left_out"],
        json!([{"code":"formula_as_text","count":2,
            "message":"a formula is written as its text: the cells it names are not where the original has them"}])
    );
    cli(&store, &["import", "docs/copy.xlsx"]);
    let page = proposed_content(&store, "copy.xlsx");
    // Numbers and booleans are read back as such, a formula as its text.
    for line in ["数量: 2", "単価: 1200.5", "承認: false", "金額: =B2*C2"] {
        assert!(page.contains(line), "{line}\n{page}");
    }

    // The format is that of --to, else of the extension of --out; a file
    // in the way is kept.
    let (ok, refused) = run(
        &store,
        &["transform", "order.xlsx", "--out", "docs/copy.xlsx"],
    );
    assert!(!ok, "{refused}");
    let (ok, refused) = run(
        &store,
        &["transform", "order.xlsx", "--out", "docs/copy.txt"],
    );
    assert!(!ok, "{refused}");
    assert!(!store.root.join("docs/copy.txt").exists());
    let reply = cli(
        &store,
        &[
            "transform",
            "order.xlsx",
            "--to",
            "md",
            "--out",
            "notes/order.txt",
        ],
    );
    assert_eq!(reply["format"], "md");
    let markdown = fs::read_to_string(store.root.join("notes/order.txt")).unwrap();
    assert!(markdown.contains("| 保持する商品 | 3 | 500 | true | `=B3*C3` | 保持する備考 |"));
}
