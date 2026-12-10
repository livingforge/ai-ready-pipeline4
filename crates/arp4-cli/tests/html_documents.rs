use arp4_cli::{data::hash, document_source::Source, documents::Store};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const PAGE: &str = "<!DOCTYPE html>\n<html lang=\"ja\"><head><meta charset=\"{charset}\"><title>操作マニュアル</title></head>\n<body>\n<h1 id=\"intro\">はじめに</h1>\n<p>この手順で<b>設定</b>します。</p>\n<ul class=\"steps\"><li>手順1</li><li>手順2</li></ul>\n<table><thead><tr><th>項目</th><th>既定値</th></tr></thead>\n<tbody><tr><td>timeout</td><td>30</td></tr></tbody></table>\n</body></html>\n";

fn page(charset: &str) -> String {
    PAGE.replace("{charset}", charset)
}

fn project(name: &str, bytes: &[u8]) -> (tempfile::TempDir, Store) {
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

fn cli(root: &Path, args: &[&str], expected: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(root)
        .args(["documents"])
        .args(args)
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(output.status.success(), expected, "{args:?}: {reply}");
    reply
}

/// Each text of the original at `path` as "address text".
fn texts(path: &Path) -> Vec<String> {
    Source::open(path).unwrap().sheets()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            format!(
                "{} {}",
                c["address"].as_str().unwrap(),
                c["value"].as_str().unwrap()
            )
        })
        .collect()
}

/// Reviews, exports, confirms and applies the edits of `id`, and returns
/// the bytes written to the original.
fn apply(root: &Path, id: &str) -> Vec<u8> {
    let original = fs::read(root.join("docs").join(id)).unwrap();
    cli(root, &["review", id, "--reviewer", "fixture"], true);
    let candidate = root.join(".arp/cache/export").join(id);
    let report = cli(
        root,
        &[
            "export",
            id,
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    assert_eq!(report["engine"], "html", "{report}");
    let bytes = fs::read(&candidate).unwrap();
    assert_eq!(fs::read(root.join("docs").join(id)).unwrap(), original);
    let applied = cli(
        root,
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
    assert_eq!(fs::read(root.join("docs").join(id)).unwrap(), bytes);
    bytes
}

#[test]
fn html_is_laid_out_like_word_text() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("manual.html");
    fs::write(&path, page("utf-8")).unwrap();
    assert_eq!(
        texts(&path),
        [
            "A1 操作マニュアル",
            "A2 はじめに",
            "A3 この手順で設定します。",
            "A4 手順1",
            "A5 手順2",
            "A6 項目",
            "B6 既定値",
            "A7 timeout",
            "B7 30",
        ]
    );
    let source = Source::open(&path).unwrap();
    let sheet = &source.sheets()[0];
    assert_eq!(
        sheet["tables"],
        json!([{"name":"table-1","range":"A6:B7","header_rows":1,"totals_rows":0}])
    );
    assert_eq!(source.parser(), "html-blocks/1");
    assert!(source.note().contains("UTF-8"), "{}", source.note());
}

#[test]
fn html_blocks_give_their_headings_lines_and_bytes() {
    let temp = tempfile::tempdir().unwrap();
    for (name, encoding) in [
        ("manual.html", encoding_rs::UTF_8),
        ("manual-sjis.html", encoding_rs::SHIFT_JIS),
    ] {
        let path = temp.path().join(name);
        let raw = encoding.encode(&page(encoding.name())).0.into_owned();
        fs::write(&path, &raw).unwrap();
        let source = Source::open(&path).unwrap();
        let cells = source.sheets()[0]["cells"].as_array().unwrap().clone();
        let position = |address: &str| {
            let cell = cells.iter().find(|c| c["address"] == address).unwrap();
            let p = &cell["position"];
            let bytes = &raw[p["byte_start"].as_u64().unwrap() as usize
                ..p["byte_end"].as_u64().unwrap() as usize];
            (
                p["kind"].as_str().unwrap().to_owned(),
                p["headings"].clone(),
                p["line_start"].as_u64().unwrap(),
                encoding.decode_without_bom_handling(bytes).0.into_owned(),
            )
        };
        assert_eq!(
            position("A1"),
            ("title".into(), json!([]), 2, "操作マニュアル".into())
        );
        assert_eq!(
            position("A2"),
            ("heading".into(), json!(["はじめに"]), 4, "はじめに".into())
        );
        assert_eq!(
            position("A3"),
            (
                "paragraph".into(),
                json!(["はじめに"]),
                5,
                "この手順で<b>設定</b>します。".into()
            )
        );
        assert_eq!(
            position("A4"),
            ("list_item".into(), json!(["はじめに"]), 6, "手順1".into())
        );
        assert_eq!(
            position("B7"),
            ("table_cell".into(), json!(["はじめに"]), 8, "30".into())
        );
    }
}

#[test]
fn html_text_edits_are_written_back_in_the_original_encoding() {
    for (id, encoding) in [
        ("manual.html", encoding_rs::UTF_8),
        ("manual-sjis.htm", encoding_rs::SHIFT_JIS),
    ] {
        let text = page(encoding.name());
        let raw = encoding.encode(&text).0.into_owned();
        let (temp, store) = project(id, &raw);
        let root = temp.path();
        let inspected = store.inspect(&store.document(id).unwrap(), false).unwrap();
        let edit = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture",
        "reason":"HTML manual edits","edits":[
            {"sheet":"document","cell":"A3","before":"この手順で設定します。","after":"この手順で<初期>設定します。"},
            {"sheet":"document","cell":"B7","before":"30","after":"60"},
            {"sheet":"document","cell":"A1","before":"操作マニュアル","after":"操作マニュアル 第2版"}
        ]});
        fs::write(root.join("edits.json"), serde_json::to_vec(&edit).unwrap()).unwrap();
        cli(root, &["values", id, "--input", "edits.json"], true);
        let written = apply(root, id);
        let expected = text
            .replace("この手順で<b>", "この手順で&lt;初期&gt;<b>")
            .replace("<td>30</td>", "<td>60</td>")
            .replace(
                "<title>操作マニュアル</title>",
                "<title>操作マニュアル 第2版</title>",
            );
        assert_eq!(written, encoding.encode(&expected).0.into_owned(), "{id}");
        let refused = json!({"base":store.inspect(&store.document(id).unwrap(), false).unwrap().fingerprint,
            "source_sha256":hash(&written),"actor":"fixture","reason":"emoji",
            "edits":[{"sheet":"document","cell":"A2","before":"はじめに","after":"はじめに😀"}]});
        fs::write(
            root.join("edits.json"),
            serde_json::to_vec(&refused).unwrap(),
        )
        .unwrap();
        // The edit is checked against the encoding before it is recorded.
        let reply = cli(
            root,
            &["values", id, "--input", "edits.json"],
            encoding == encoding_rs::UTF_8,
        );
        if encoding == encoding_rs::SHIFT_JIS {
            assert_eq!(reply["error"]["code"], "writeback_refused", "{reply}");
            assert!(reply.to_string().contains("Shift_JIS"), "{reply}");
        }
    }
}

#[test]
fn html_rows_are_inserted_and_deleted() {
    let (temp, _store) = project("manual.html", page("utf-8").as_bytes());
    let root = temp.path();
    let values = root.join("item.yml");
    fs::write(&values, "- {A: 手順3}\n").unwrap();
    let row = root.join("row.yml");
    fs::write(&row, "- {A: retry, B: \"3\"}\n").unwrap();
    for args in [
        vec![
            "rows",
            "insert",
            "manual.html",
            "--sheet",
            "document",
            "--after",
            "r7",
            "--values",
            row.to_str().unwrap(),
            "--reason",
            "add",
        ],
        vec![
            "rows",
            "insert",
            "manual.html",
            "--sheet",
            "document",
            "--after",
            "r5",
            "--values",
            values.to_str().unwrap(),
            "--reason",
            "add",
        ],
        vec![
            "rows",
            "delete",
            "manual.html",
            "--sheet",
            "document",
            "--from",
            "r4",
            "--reason",
            "drop",
        ],
    ] {
        assert_eq!(cli(root, &args, true)["state"], "written", "{args:?}");
    }
    let refused = cli(
        root,
        &[
            "rows",
            "delete",
            "manual.html",
            "--sheet",
            "document",
            "--from",
            "r1",
            "--reason",
            "drop",
        ],
        false,
    );
    assert!(refused.to_string().contains("document title"), "{refused}");
    cli(
        root,
        &[
            "columns",
            "insert",
            "manual.html",
            "--sheet",
            "document",
            "--after",
            "A",
            "--reason",
            "add",
        ],
        false,
    );
    let written = String::from_utf8(apply(root, "manual.html")).unwrap();
    assert_eq!(
        written,
        page("utf-8")
            .replace("<li>手順1</li>", "")
            .replace("<li>手順2</li>", "<li>手順2</li><li>手順3</li>")
            .replace(
                "<td>30</td></tr>",
                "<td>30</td></tr><tr><td>retry</td><td>3</td></tr>"
            )
    );
    assert_eq!(
        texts(&root.join("docs/manual.html")),
        [
            "A1 操作マニュアル",
            "A2 はじめに",
            "A3 この手順で設定します。",
            "A4 手順2",
            "A5 手順3",
            "A6 項目",
            "B6 既定値",
            "A7 timeout",
            "B7 30",
            "A8 retry",
            "B8 3",
        ]
    );
}

#[test]
fn a_page_over_the_configured_limit_is_listed_as_failed_until_it_is_raised() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    // 2 MiB of paragraphs of 64 bytes, with a link each.
    let paragraph = "<p>本文の段落です。<a href=#top>top</a> 説明。ok</p>\n";
    assert_eq!(paragraph.len(), 64);
    fs::write(
        root.join("docs/large.html"),
        format!("<h1 id=top>T</h1>\n{}", paragraph.repeat(32_768)),
    )
    .unwrap();
    crate::support::configure(root, "max_text_original_mib", json!(2));
    let reply = cli(root, &["import", "docs", "--adopt"], false);
    let failed = reply["failed"].to_string();
    assert!(
        failed.contains("large.html takes 3 MiB, over the 2 MiB that max_text_original_mib"),
        "{reply}"
    );
    crate::support::configure(root, "max_text_original_mib", json!(3));
    cli(root, &["import", "docs", "--adopt"], true);
    let reply = cli(root, &["link-check"], true);
    assert_eq!(reply["links"], 32_768, "{reply}");
    assert_eq!(reply["broken"], 0, "{reply}");
}

#[test]
fn a_picture_over_the_configured_limit_is_left_out_and_the_page_imported() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Store::init(root, "docs").unwrap();
    fs::write(
        root.join("docs/page.html"),
        "<h1>T</h1><p>本文 <img src=big.png alt=図></p>",
    )
    .unwrap();
    fs::write(root.join("docs/big.png"), vec![0; 1024 * 1024 + 1]).unwrap();
    crate::support::configure(root, "assets", json!({"max_picture_mib": 1}));
    let reply = cli(root, &["import", "docs/page.html", "--adopt"], true);
    let note = reply["findings"].to_string();
    assert!(
        note.contains("次の画像は1 MiBを超えるため、assetsに保存せずOCRもしていません: big.png。"),
        "{reply}"
    );
    assert!(!note.contains("次の画像は読めない"), "{reply}");
    let assets = root.join(".arp/documents/page.html/assets");
    assert!(!assets.exists() || fs::read_dir(&assets).unwrap().next().is_none());
    // Raised, the picture is kept once the page is imported again.
    crate::support::configure(root, "assets", json!({"max_picture_mib": 2}));
    let reply = cli(
        root,
        &["import", "docs/page.html", "--force", "--adopt"],
        true,
    );
    assert!(
        !reply["findings"].to_string().contains("MiBを超える"),
        "{reply}"
    );
    assert_eq!(fs::read_dir(&assets).unwrap().count(), 1);
}

#[test]
fn links_between_html_pages_are_resolved_and_checked() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = Store::init(root, "docs").unwrap();
    let pages = [
        (
            "guide/index.html",
            "<h1 id=top>Guide</h1><p><a href=\"install.html#linux\">Linux</a> <a href=\"install.html#mac\">mac</a> <a href=\"../api/設定.html\">設定</a></p><p><a href=missing.html>gone</a> <a href=notes.txt>notes</a> <a href=https://example.com>web</a> <a href=#top>top</a> <a href=/root.html>root</a></p>",
        ),
        (
            "guide/install.html",
            // As Sphinx makes a page: a heading links back to its entry in the
            // table of contents, a <nav> of the main content.
            "<main><nav class=contents><a id=toc-linux href=#linux>Linux</a></nav><h2 id=linux><a href=#toc-linux>Linux</a></h2><p><a href=./>back</a></p></main>",
        ),
        ("api/設定.html", "<p>options</p>"),
    ];
    for (path, html) in pages {
        let file = root.join("docs").join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, html).unwrap();
    }
    fs::write(root.join("docs/guide/notes.txt"), "not imported").unwrap();
    for (path, _) in pages {
        store.import(&root.join("docs").join(path)).unwrap();
    }
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    for (path, _) in pages {
        let id = path.to_owned();
        store.record(&id, "fixture", "fixture", &prompt).unwrap();
        store.adopt(&id).unwrap();
    }
    let reply = cli(root, &["link-check", "--all", "--limit", "50"], true);
    assert_eq!(reply["links"], 10, "{reply}");
    assert_eq!(reply["broken"], 2, "{reply}");
    let states: Vec<(String, String, Value)> = reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["url"].as_str().unwrap().to_owned(),
                i["state"].as_str().unwrap().to_owned(),
                i["target"].clone(),
            )
        })
        .collect();
    let expected = [
        (
            "install.html#linux",
            "ok",
            json!({"path":"docs/guide/install.html","document":"guide/install.html","cell":"A1","anchor":"linux"}),
        ),
        (
            "install.html#mac",
            "missing_anchor",
            json!({"path":"docs/guide/install.html","document":"guide/install.html","anchor":"mac"}),
        ),
        (
            "../api/設定.html",
            "ok",
            json!({"path":"docs/api/設定.html","document":"api/設定.html"}),
        ),
        (
            "missing.html",
            "missing_page",
            json!({"path":"docs/guide/missing.html","document":null}),
        ),
        (
            "notes.txt",
            "not_imported",
            json!({"path":"docs/guide/notes.txt","document":null}),
        ),
        ("https://example.com", "external", Value::Null),
        (
            "#top",
            "ok",
            json!({"path":"docs/guide/index.html","document":"guide/index.html","cell":"A1","anchor":"top"}),
        ),
        ("/root.html", "root_relative", Value::Null),
        (
            "#toc-linux",
            "ok",
            json!({"path":"docs/guide/install.html","document":"guide/install.html","cell":"A1","anchor":"toc-linux"}),
        ),
        (
            "./",
            "ok",
            json!({"path":"docs/guide/index.html","document":"guide/index.html"}),
        ),
    ];
    assert_eq!(
        states,
        expected.map(|(u, s, t)| (u.to_owned(), s.to_owned(), t)),
        "{reply}"
    );
    // Without --all, the links to look at; with --document, one page's.
    let reply = cli(
        root,
        &["link-check", "--document", "guide/index.html"],
        true,
    );
    let urls: Vec<_> = reply["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["url"].clone())
        .collect();
    assert_eq!(
        urls,
        [
            json!("install.html#mac"),
            json!("missing.html"),
            json!("notes.txt"),
            json!("/root.html")
        ]
    );
}

#[test]
fn html_pictures_are_kept_as_assets_and_their_alt_text_is_searched() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = Store::init(root, "docs").unwrap();
    fs::create_dir_all(root.join("docs/img")).unwrap();
    use base64::Engine;
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap();
    fs::write(root.join("docs/img/flow.png"), &png).unwrap();
    let html = format!(
        "<h1>構成</h1><p><img src=\"img/flow.png\" alt=\"受注から出荷までの処理フロー\"></p><p>本文</p><p><img src=\"data:image/png;base64,{PNG}\" alt=\"埋め込み図\"></p>"
    );
    fs::write(root.join("docs/page.html"), &html).unwrap();
    store.import(&root.join("docs/page.html")).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("page.html", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("page.html").unwrap();
    let dir = store.document("page.html").unwrap();
    let inspected = store.inspect(&dir, false).unwrap();
    let assets: Vec<_> = inspected.extraction["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(assets, ["image-001.png", "image-002.png"]);
    assert_eq!(fs::read(dir.join("assets/image-001.png")).unwrap(), png);
    assert_eq!(
        inspected.extraction.sheets[0]["images"],
        json!([
            {"address":"A2","src":"img/flow.png","alt":"受注から出荷までの処理フロー","asset":"image-001.png"},
            // A picture in a paragraph of its own is the next block's, or the last one's.
            {"address":"A2","src":format!("data:image/png;base64,{PNG}"),"alt":"埋め込み図","asset":"image-002.png"}
        ])
    );
    // The pictures are reviewed in the structure, as Word's are.
    let requirements =
        arp4_cli::document_structure::requirements(&inspected.extraction, None).unwrap();
    assert_eq!(requirements, ["image"]);
    cli(root, &["search-refresh"], true);
    let found = cli(root, &["search", "処理フロー"], true);
    assert_eq!(found["items"][0]["kind"], "image", "{found}");
    assert_eq!(found["items"][0]["sources"][0]["address"], "A2", "{found}");
}

/// Besides `<img>`, the pictures of an image input, an object, an SVG
/// drawing and an element's background style are kept, a lazily loaded
/// picture's from its data attribute, all from the folder `<base>` names.
#[test]
fn html_pictures_of_other_elements_backgrounds_and_base_are_kept() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    use base64::Engine;
    let png = base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let store = Store::init(root, "docs").unwrap();
    fs::create_dir_all(root.join("docs/files")).unwrap();
    for name in [
        "input.png",
        "object.png",
        "drawing.png",
        "back.png",
        "lazy.png",
        "blank.png",
    ] {
        fs::write(root.join("docs/files").join(name), &png).unwrap();
    }
    let html = r#"<html><head><base href="files/"></head><body><p>本文</p><input type="image" src="input.png"><object data="object.png" type="image/png"></object><svg width="10" height="10"><image href="drawing.png" width="10" height="10"/></svg><div style="color:red; background-image: url('back.png')">背景</div><img src="blank.png" data-src="lazy.png"></body></html>"#;
    fs::write(root.join("docs/page.html"), html).unwrap();
    let imported = store.import(&root.join("docs/page.html")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    let sources: Vec<_> = extraction.sheets[0]["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|image| image["src"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        sources,
        [
            "input.png",
            "object.png",
            "drawing.png",
            "back.png",
            "lazy.png"
        ]
    );
    assert_eq!(extraction["assets"].as_array().unwrap().len(), 5);
    // A picture whose file is not there is named, not left out unsaid.
    fs::write(
        root.join("docs/gap.html"),
        r#"<p>本文</p><img src="files/gone.png"><img src="https://example.com/remote.png">"#,
    )
    .unwrap();
    let imported = store.import(&root.join("docs/gap.html")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    let note = extraction["findings"][0]["message"].as_str().unwrap();
    assert!(
        note.contains("files/gone.png、https://example.com/remote.png"),
        "{note}"
    );
    // The import tells what it found of this original, without the text
    // every HTML original's note begins with; a folder tells it by document.
    let base = arp4_cli::document_source::base_note("html");
    assert!(note.starts_with(base), "{note}");
    let told = imported["findings"][0]["message"].as_str().unwrap();
    assert_eq!(format!("{base}{told}"), note);
    assert!(told.contains("files/gone.png"), "{told}");
    fs::write(root.join("docs/plain.txt"), "本文\n").unwrap();
    let folder = cli(root, &["import", "docs", "--force"], true);
    let findings = folder["findings"].as_array().unwrap();
    let gap = findings
        .iter()
        .find(|finding| finding["document_id"] == "gap.html")
        .unwrap();
    assert_eq!(gap["message"], told);
    assert_eq!(gap["code"], "R001");
    // An original with nothing to tell beyond its format has no finding.
    assert!(
        findings
            .iter()
            .all(|finding| finding["document_id"] != "plain.txt"),
        "{folder}"
    );
    assert_eq!(folder["summary"]["findings"], findings.len());
    let single = cli(root, &["import", "docs/plain.txt", "--force"], true);
    assert!(single.get("findings").is_none(), "{single}");
    assert!(single.get("structure").is_none(), "{single}");
}

#[test]
fn html_pictures_are_read_only_from_the_folders_the_project_allows() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    Store::init(&root, "docs").unwrap();
    let outside = temp.path().join("outside");
    for (file, bytes) in [
        (root.join("docs/img/a.png"), b"a"),
        (root.join("shared/b.png"), b"b"),
        (outside.join("c.png"), b"c"),
    ] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }
    fs::write(
        root.join("docs/page.html"),
        "<p>図 <img src=img/a.png><img src=../shared/b.png><img src=../../outside/c.png></p>",
    )
    .unwrap();
    let assets = |root: &Path| -> Vec<Value> {
        let extraction: Value = serde_json::from_slice(
            &fs::read(root.join(".arp/documents/page.html/extraction.json")).unwrap(),
        )
        .unwrap();
        extraction["sheets"][0]["images"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["asset"].clone())
            .collect()
    };
    // The sources folder alone, unless the configuration names others.
    cli(&root, &["import", "docs/page.html", "--adopt"], true);
    assert_eq!(
        assets(&root),
        [json!("image-001.png"), Value::Null, Value::Null]
    );
    crate::support::configure(&root, "picture_folders", json!(["shared"]));
    // A folder outside the project is this machine's, in .arp/local.yml,
    // which Git ignores even in a project made before it.
    let ignore = root.join(".arp/.gitignore");
    assert!(
        fs::read_to_string(&ignore)
            .unwrap()
            .contains("/local.yml\n")
    );
    fs::write(&ignore, "/work/\n/cache/\n/view/\n").unwrap();
    fs::write(
        root.join(".arp/local.yml"),
        format!("picture_folders:\n- '{}'\n", outside.display()),
    )
    .unwrap();
    cli(
        &root,
        &["import", "docs/page.html", "--adopt", "--force"],
        true,
    );
    assert_eq!(
        assets(&root),
        [
            json!("image-001.png"),
            json!("image-002.png"),
            json!("image-003.png")
        ]
    );
    let dir = root.join(".arp/documents/page.html/assets");
    assert_eq!(fs::read(dir.join("image-003.png")).unwrap(), b"c");
    assert_eq!(
        fs::read_to_string(&ignore).unwrap(),
        "/work/\n/cache/\n/view/\n/local.yml\n"
    );
    crate::support::configure(&root, "picture_folders", json!(["../outside"]));
    let refused = cli(&root, &["import", "docs/page.html", "--force"], false);
    assert!(refused.to_string().contains("local.yml"), "{refused}");
}

#[test]
fn unedited_html_export_keeps_the_original_bytes() {
    let raw = encoding_rs::ISO_2022_JP
        .encode(&page("iso-2022-jp"))
        .0
        .into_owned();
    let (temp, store) = project("manual.html", &raw);
    let root = temp.path();
    store.review("manual.html", "fixture").unwrap();
    let candidate = root.join(".arp/cache/export/manual.html");
    store
        .export("manual.html", Some(&candidate), false)
        .unwrap();
    assert_eq!(fs::read(&candidate).unwrap(), raw);
    let note = Source::open(&root.join("docs/manual.html")).unwrap().note();
    assert!(
        note.contains("ISO-2022-JP") && note.contains("書き戻せません"),
        "{note}"
    );
}

#[test]
fn an_html_view_shows_the_page_as_a_browser_does() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let html = format!(
        "<!DOCTYPE html><html lang=ja><head><meta charset=utf-8><title>手順書</title></head><body>\
         <h1>設定</h1><p>次の順に進めます。</p><ol start=3><li>取得する</li><li>起動する<ul><li>Windows</li></ul></li></ol>\
         <pre>C:\\App\\app.exe</pre><p><img src=\"data:image/png;base64,{PNG}\" alt=構成図></p><p>図1</p>\
         <table><tr><th>項目</th><th>値</th></tr><tr><td>port</td><td>8080</td></tr></table></body></html>"
    );
    let id = "steps.html";
    let (temp, store) = project(id, html.as_bytes());
    let root = temp.path();
    let inspected = store.inspect(&store.document(id).unwrap(), false).unwrap();
    let edit = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture",
        "reason":"View of an edited value","edits":[
            {"sheet":"document","cell":"A4","before":"取得する","after":"ダウンロードする"}]});
    fs::write(root.join("edits.json"), serde_json::to_vec(&edit).unwrap()).unwrap();
    cli(root, &["values", id, "--input", "edits.json"], true);

    let reply = cli(root, &["view", id], true)["views"][0].clone();
    assert_eq!(reply["differences"], 1, "{reply}");
    let view = fs::read_to_string(root.join(reply["view"].as_str().unwrap())).unwrap();
    assert!(view.contains(r#"<body data-layout="web">"#));
    // The title stands where a browser's tab shows it, not in the text.
    assert!(view.contains(r#"<div class="title" data-a="A1">手順書</div>"#));
    // A list item has its number, counted from the list's start, or its
    // bullet, indented as deep as its lists; the edited value is marked.
    assert!(
        view.contains(
            r#"<p class="list_item" data-a="A4" style="font-size:12pt;margin-left:40px;""#
        )
    );
    assert!(
        view.contains(
            r#"title="原本: 取得する"><span class="marker">3.</span>ダウンロードする</p>"#
        )
    );
    assert!(view.contains(r#"margin-left:80px;"><span class="marker">◦</span>Windows</p>"#));
    // Code is in a fixed-width font, its backslashes as they are.
    assert!(view.contains(
        r#"font-family:Consolas,'Courier New',monospace;font-size:13px;">C:\App\app.exe</p>"#
    ));
    // The picture is drawn above the block it belongs to, a table as a table.
    assert!(view.contains(r#"<figure><img src="data:image/png;base64,"#));
    assert!(view.contains(r#"alt="構成図"></figure><p class="paragraph" data-a="A8""#));
    assert!(view.contains(r#"<table"#) && view.contains(r#"<td data-a="B10""#));
}

#[test]
fn an_html_table_whose_cells_span_more_than_a_sheet_holds_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    for (name, table) in [
        (
            "spans.html",
            format!(
                "<table><tr>{}</tr>{}</table>",
                "<td rowspan=0 colspan=1000>x</td>".repeat(16),
                "<tr></tr>".repeat(2000)
            ),
        ),
        (
            "wide.html",
            format!(
                "<table><tr>{}</tr></table>",
                "<td colspan=1000>x</td>".repeat(17)
            ),
        ),
    ] {
        let path = temp.path().join(name);
        fs::write(&path, format!("<html><body>{table}</body></html>")).unwrap();
        let error = Source::open(&path).err().unwrap();
        assert!(
            format!("{error:#}").contains("HTML table exceeds column/cell budget"),
            "{name}: {error:#}"
        );
    }
}
