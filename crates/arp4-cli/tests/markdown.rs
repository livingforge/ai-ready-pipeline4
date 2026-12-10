use arp4_cli::{document_source::Source, documents::Store, semantic, specifications};
use serde_json::json;
use std::{fs, path::Path};

#[test]
fn blank_line_moves_reuse_semantics_but_keep_new_provenance() {
    for extension in ["md", "txt"] {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let store = Store::init(&root, "docs").unwrap();
        let path = format!("docs/source.{extension}");
        let id = format!("source.{extension}");
        fs::write(root.join(&path), "# Title\n\nAlpha\n\nBeta\n").unwrap();
        let first = store.import(Path::new(&path)).unwrap();
        let before = specifications::capture(
            &[Path::new(first["proposal"].as_str().unwrap()).join("extraction.json")],
            None,
        )
        .unwrap();
        fs::write(root.join(&path), "\n\n# Title\n\nAlpha\n\n\nBeta\n").unwrap();
        let next = store.import(Path::new(&path)).unwrap();
        let after = specifications::capture(
            &[Path::new(next["proposal"].as_str().unwrap()).join("extraction.json")],
            None,
        )
        .unwrap();
        let a = semantic::packet(&before, &id).unwrap();
        let b = semantic::packet(&after, &id).unwrap();
        assert_ne!(a["sources"], b["sources"]);
        assert_ne!(before.revisions, after.revisions);
        assert_eq!(a["packet"], b["packet"], "{extension}");
        assert_eq!(
            semantic::changes(&before, &after).unwrap()["reusable"],
            json!([id])
        );
    }
}

#[test]
fn markdown_blocks_keep_raw_quotes_ranges_and_heading_context() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let raw = "\u{feff}# 要件\r\n\r\n## **ログイン**\r\n\r\n利用者は\r\n認証する。😀\r\n\r\n- 管理者\r\n  - 子項目\r\n- 一般\r\n\r\n| 項目 | 上限 |\r\n| --- | --- |\r\n| 回数 | 05 |\r\n\r\n```rust\r\n# not a heading\r\nlet x = 1;\r\n```\r\n\r\n[ref]: https://example.com\r\n";
    let store = Store::init(&root, "docs").unwrap();
    fs::write(root.join("docs/requirements.MD"), raw).unwrap();
    let imported = store.import(Path::new("requirements.MD")).unwrap();
    let extraction = Path::new(imported["proposal"].as_str().unwrap()).join("extraction.json");
    let document = arp4_cli::extraction::read(&extraction).unwrap().to_value();
    let cells = document["sheets"][0]["cells"].as_array().unwrap();
    let kinds: Vec<_> = cells
        .iter()
        .map(|c| c["position"]["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "heading",
            "heading",
            "paragraph",
            "list",
            "table",
            "code",
            "raw"
        ]
    );
    for c in cells {
        let p = &c["position"];
        let start = p["byte_start"].as_u64().unwrap() as usize;
        let end = p["byte_end"].as_u64().unwrap() as usize;
        assert_eq!(&raw[start..end], c["value"].as_str().unwrap());
    }
    assert_eq!(cells[2]["value"], "利用者は\r\n認証する。😀");
    assert_eq!(cells[2]["position"]["line_start"], 5);
    assert_eq!(cells[2]["position"]["line_end"], 6);
    assert_eq!(
        cells[2]["position"]["headings"],
        json!(["要件", "ログイン"])
    );
    assert_eq!(cells[4]["position"]["columns"], json!(["項目", "上限"]));
    assert_eq!(
        cells[5]["position"]["headings"],
        json!(["要件", "ログイン"])
    );
    let input = specifications::capture(&[extraction], None).unwrap();
    let packet = semantic::packet(&input, "requirements.MD").unwrap();
    assert_eq!(packet["sources"]["rows"][2][6]["line_start"], 5);
    assert_eq!(packet["sources"]["rows"][2][4], "利用者は\r\n認証する。😀");
    assert_eq!(
        fs::read(root.join("docs/requirements.MD")).unwrap(),
        raw.as_bytes()
    );
}

#[test]
fn setext_and_sibling_headings_do_not_leak_context_and_links_are_not_fetched() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("source.md");
    fs::write(&path, "Title\n=====\n\n### Deep\n\ntext\n\n## Sibling\n\n[link](missing.md) ![image](missing.png)\n").unwrap();
    let source = Source::open(&path).unwrap();
    let sheets = source.sheets();
    let cells = sheets[0]["cells"].as_array().unwrap();
    assert_eq!(
        cells.last().unwrap()["position"]["headings"],
        json!(["Title", "Sibling"])
    );
    assert!(
        cells.last().unwrap()["value"]
            .as_str()
            .unwrap()
            .contains("missing.png")
    );
}

/// Front matter is its own block, not a rule and a heading that would head
/// the whole document; blank lines before a block are not part of it; a line
/// of full-width spaces is text.
#[test]
fn front_matter_blank_lines_and_full_width_spaces_are_read_as_commonmark_reads_them() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("doc.md");
    fs::write(
        &path,
        "---\ntitle: 仕様\n# comment\n---\n本文\n\n```\ncode\n```\n\n\n[ref]: https://example.com\n\n\u{3000}\n",
    )
    .unwrap();
    let source = Source::open(&path).unwrap();
    let sheets = source.sheets();
    let cells = sheets[0]["cells"].as_array().unwrap();
    let blocks: Vec<_> = cells
        .iter()
        .map(|c| {
            (
                c["position"]["kind"].as_str().unwrap().to_owned(),
                c["value"].as_str().unwrap().to_owned(),
                c["position"]["headings"].clone(),
                c["position"]["line_start"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        blocks,
        [
            (
                "front_matter".to_owned(),
                "---\ntitle: 仕様\n# comment\n---".to_owned(),
                json!([]),
                1
            ),
            ("paragraph".to_owned(), "本文".to_owned(), json!([]), 5),
            ("code".to_owned(), "```\ncode\n```".to_owned(), json!([]), 7),
            (
                "raw".to_owned(),
                "[ref]: https://example.com".to_owned(),
                json!([]),
                12
            ),
            ("paragraph".to_owned(), "\u{3000}".to_owned(), json!([]), 14),
        ]
    );
}

#[test]
fn the_words_documents_write_that_no_lexicon_holds_are_listed_for_pictures() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    fs::write(
        root.join("docs/a.md"),
        "# ロヴェルナの設定\n\nロヴェルナは圧力センサーの一覧を出す。フオトプリンタ。\n",
    )
    .unwrap();
    fs::write(root.join("docs/b.md"), "ロヴェルナを使う。\n").unwrap();
    for name in ["a.md", "b.md"] {
        store.import(Path::new(name)).unwrap();
        store.adopt_import(name).unwrap();
    }
    // Words of the lexicon are no candidates, nor is a word written once.
    let found = store.ocr_word_candidates(2, false).unwrap();
    assert_eq!(
        found["candidates"],
        json!([{"word":"ロヴェルナ","count":3,"documents":2}])
    );
    assert_eq!(found["added"], 0);
    assert!(!root.join(".arp/ocr-words.yml").exists());
    let found = store.ocr_word_candidates(1, true).unwrap();
    assert_eq!(found["added"], 2);
    assert_eq!(
        arp4_cli::project::ocr_words(&root).unwrap(),
        ["フオトプリンタ", "ロヴェルナ"]
    );
    // Listed words are candidates no more, and the list stays as it is.
    let found = store.ocr_word_candidates(1, true).unwrap();
    assert_eq!((&found["listed"], &found["added"]), (&json!(2), &json!(0)));
    assert_eq!(found["candidates"], json!([]));
}
