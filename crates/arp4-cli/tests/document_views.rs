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

fn cli(store: &Store, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(&store.root)
        .arg("documents")
        .args(args)
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert!(output.status.success(), "{args:?}: {reply}");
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

#[test]
fn a_view_draws_each_format_with_the_values_the_content_changes_marked() {
    for (id, page) in [
        ("order.xlsx", "受注"),
        ("order.docx", "document"),
        ("order.pptx", "slide-1"),
        ("order.pdf", "page-1"),
    ] {
        let (_temp, store) = project(id);
        let (address, before) = if id.ends_with("xlsx") {
            ("A2", "原本の商品")
        } else {
            ("A1", "Synthetic order")
        };
        // A PDF writes only the characters its fonts have.
        let (after, drawn) = if id.ends_with("pdf") {
            ("View & <check>", "View &amp; &lt;check&gt;")
        } else {
            ("表示 & <確認>", "表示 &amp; &lt;確認&gt;")
        };
        let inspected = store.inspect(&store.document(id).unwrap(), false).unwrap();
        let edit = json!({"base":inspected.fingerprint,
            "source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture",
            "reason":"View of an edited value","edits":[
                {"sheet":page,"cell":address,"before":before,"after":after}]});
        fs::write(store.root.join("edits.json"), edit.to_string()).unwrap();
        cli(&store, &["values", id, "--input", "edits.json"]);
        let kept = records(&store, id);
        let original = fs::read(store.root.join("docs").join(id)).unwrap();

        let reply = cli(&store, &["view", id]);
        assert_eq!(reply["state"], "saved", "{id}: {reply}");
        let reply = &reply["views"][0];
        assert_eq!(reply["differences"], 1, "{id}: {reply}");
        assert_eq!(reply["view"], format!(".arp/view/{id}.html"));
        let html = fs::read_to_string(store.root.join(reply["view"].as_str().unwrap())).unwrap();
        assert!(html.starts_with("<!doctype html>"), "{id}");
        // The difference is listed beside the document.
        assert!(html.contains(r#"<aside id="diffs""#), "{id}");
        // The content's value is drawn, escaped, and marked with the original's.
        assert!(html.contains(drawn), "{id}");
        assert!(
            html.contains(&format!(r#"data-changed="1" title="原本: {before}""#)),
            "{id}"
        );
        // Nothing but the page under the untracked cache is written.
        assert_eq!(records(&store, id), kept, "{id}");
        assert_eq!(
            fs::read(store.root.join("docs").join(id)).unwrap(),
            original
        );
        let ignored = fs::read_to_string(store.arp.join(".gitignore")).unwrap();
        assert!(ignored.lines().any(|line| line == "/view/"), "{ignored}");

        // A view is written again in place, and a proposal's beside it.
        cli(&store, &["view", id]);
        cli(&store, &["import", &format!("docs/{id}"), "--force"]);
        let proposal = cli(&store, &["view", id, "--proposal"]);
        assert_eq!(
            proposal["views"][0]["view"],
            format!(".arp/view/proposal/{id}.html")
        );

        // Discarding the proposal removes its view, and the folder it leaves empty.
        cli(&store, &["discard", id]);
        assert!(store.root.join(reply["view"].as_str().unwrap()).is_file());
        assert!(!store.arp.join("view/proposal").exists(), "{id}");
    }
}

/// A project with the originals `order.xlsx`, adopted, and `sub/order.docx`
/// and `sub/order.pptx`, imported as proposals.
fn folders() -> (tempfile::TempDir, Store) {
    let (temp, store) = project("order.xlsx");
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/document-roundtrip/fixtures");
    fs::create_dir(store.root.join("docs/sub")).unwrap();
    for name in ["order.docx", "order.pptx"] {
        fs::copy(fixtures.join(name), store.root.join("docs/sub").join(name)).unwrap();
    }
    cli(&store, &["import", "docs/sub"]);
    (temp, store)
}

/// The documents and pages `reply` lists as viewed.
fn viewed(reply: &Value) -> Vec<(&str, &str)> {
    reply["views"]
        .as_array()
        .unwrap()
        .iter()
        .map(|view| {
            (
                view["document_id"].as_str().unwrap(),
                view["view"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn views_are_written_for_several_documents_folders_and_original_paths() {
    let (_temp, store) = folders();
    // Every document: the adopted one, and by their proposals those not adopted yet.
    let all = cli(&store, &["view", "--all"]);
    assert_eq!(
        viewed(&all),
        [
            ("order.xlsx", ".arp/view/order.xlsx.html"),
            ("sub/order.docx", ".arp/view/proposal/sub/order.docx.html"),
            ("sub/order.pptx", ".arp/view/proposal/sub/order.pptx.html"),
        ]
    );
    assert_eq!(all["summary"], json!({"saved":3,"failed":0}));
    assert!(all["views"][0].get("proposal").is_none(), "{all}");
    assert_eq!(all["views"][1]["proposal"], true);
    for (_, view) in viewed(&all) {
        assert!(store.root.join(view).is_file(), "{view}");
    }

    // A folder, and originals named as import is given them or as Windows
    // writes them; a document named twice is viewed once.
    let named = cli(
        &store,
        &[
            "view",
            "sub",
            "docs/order.xlsx",
            r"sub\order.docx",
            "./docs/sub/",
        ],
    );
    assert_eq!(
        viewed(&named).iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["sub/order.docx", "sub/order.pptx", "order.xlsx"]
    );
    let absolute = store.root.join("docs/sub/order.pptx");
    let reply = cli(&store, &["view", absolute.to_str().unwrap()]);
    assert_eq!(viewed(&reply)[0].0, "sub/order.pptx");

    // The proposals alone, and the proposal awaiting beside an adopted document.
    let proposals = cli(&store, &["view", "--all", "--proposal"]);
    assert_eq!(proposals["summary"]["saved"], 2, "{proposals}");
    let inspected = store
        .inspect(&store.document("order.xlsx").unwrap(), false)
        .unwrap();
    let edit = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture",
        "reason":"An edit the original read again does not have","edits":[
            {"sheet":"受注","cell":"A2","before":"原本の商品","after":"商品"}]});
    fs::write(store.root.join("edits.json"), edit.to_string()).unwrap();
    cli(&store, &["values", "order.xlsx", "--input", "edits.json"]);
    cli(&store, &["import", "docs/order.xlsx", "--force"]);
    let adopted = cli(&store, &["view", "order.xlsx"]);
    assert_eq!(adopted["views"][0]["pending_proposal"], true, "{adopted}");
    assert_eq!(adopted["views"][0]["view"], ".arp/view/order.xlsx.html");
}

#[test]
fn a_view_that_cannot_be_written_is_listed_and_the_others_are_written() {
    let (_temp, store) = folders();
    fs::copy(
        store.root.join("docs/order.xlsx"),
        store.root.join("docs/new.xlsx"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(&store.root)
        .args(["documents", "view", "--proposal"])
        .args(["order.pptx", "missing.xlsx", "docs/new.xlsx", "order.xlsx"])
        .arg("sub/order.docx")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["state"], "saved");
    assert_eq!(reply["summary"], json!({"saved":1,"failed":4}));
    assert_eq!(viewed(&reply)[0].0, "sub/order.docx");
    let reasons: Vec<&str> = reply["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failed| failed["reason"].as_str().unwrap())
        .collect();
    assert_eq!(
        reasons,
        [
            "no document or folder of that ID; the documents of that name are sub/order.pptx",
            "no document or folder of that ID; documents status lists the document IDs",
            "the original is not imported; run documents import docs/new.xlsx --adopt, then view",
            "no proposal; without --proposal the adopted document is shown",
        ]
    );
    assert_eq!(reply["failed"][0]["document_id"], "order.pptx");

    // An original changed since its import is refused with the way on.
    fs::write(store.root.join("docs/order.xlsx"), b"changed").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(&store.root)
        .args(["documents", "view", "order.xlsx"])
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["state"], "unchanged", "{reply}");
    assert_eq!(
        reply["failed"][0]["reason"],
        "the original docs/order.xlsx changed or is missing since it was imported; run documents import docs/order.xlsx, then view again"
    );
}

#[test]
fn a_project_made_before_views_had_their_folder_ignores_it_once_viewed() {
    let (_temp, store) = project("order.xlsx");
    let ignore = store.arp.join(".gitignore");
    fs::write(&ignore, "/work/\n/cache/\n").unwrap();
    cli(&store, &["view", "order.xlsx"]);
    assert_eq!(
        fs::read_to_string(&ignore).unwrap(),
        "/work/\n/cache/\n/view/\n"
    );
}

#[test]
fn removing_a_document_removes_its_views() {
    let (_temp, store) = project("order.xlsx");
    cli(&store, &["view", "order.xlsx"]);
    fs::remove_file(store.root.join("docs/order.xlsx")).unwrap();
    cli(&store, &["remove", "order.xlsx"]);
    assert!(!store.arp.join("view").exists());
}

/// The value of the CSS property `name` in the first element of `html` that
/// starts with `start`, in pixels.
fn pixels(html: &str, start: &str, name: &str) -> f64 {
    let element = &html[html.find(start).unwrap_or_else(|| panic!("{start}"))..];
    let element = &element[..element.find('>').unwrap()];
    let value = &element[element.find(&format!("{name}:")).unwrap() + name.len() + 1..];
    value[..value.find("px").unwrap()].parse().unwrap()
}

/// A project with the workbook `book.xlsx` of the one sheet `表`, adopted.
fn book(sheet: crate::support::hard_cases::Sheet) -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(
        store.root.join("docs/book.xlsx"),
        crate::support::hard_cases::workbook(vec![("表".into(), sheet)]),
    )
    .unwrap();
    store.import(&store.root.join("docs/book.xlsx")).unwrap();
    let prompt = store.root.join("prompt.txt");
    fs::write(&prompt, "view fixture").unwrap();
    store
        .record("book.xlsx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("book.xlsx").unwrap();
    (temp, store)
}

/// The reply and page of the view of `book.xlsx` once the content changes
/// its cell `cell` from `before` to `after`.
fn edited_view(store: &Store, cell: &str, before: &str, after: &str) -> (Value, String) {
    let inspected = store
        .inspect(&store.document("book.xlsx").unwrap(), false)
        .unwrap();
    let edit = json!({"base":inspected.fingerprint,
        "source_sha256":inspected.meta["source"]["sha256"],"actor":"fixture",
        "reason":"Edit for the view","edits":[
            {"sheet":"表","cell":cell,"before":before,"after":after}]});
    fs::write(store.root.join("edits.json"), edit.to_string()).unwrap();
    cli(store, &["values", "book.xlsx", "--input", "edits.json"]);
    let reply = cli(store, &["view", "book.xlsx"]);
    let reply = reply["views"][0].clone();
    let html = fs::read_to_string(store.root.join(reply["view"].as_str().unwrap())).unwrap();
    (reply, html)
}

/// The opening tag of the cell `address` in `html`.
fn cell_tag<'a>(html: &'a str, address: &str) -> &'a str {
    let at = html
        .find(&format!(r#"data-a="{address}""#))
        .unwrap_or_else(|| panic!("{address}"));
    let start = html[..at].rfind("<div").unwrap();
    &html[start..=start + html[start..].find('>').unwrap()]
}

#[test]
fn an_excel_view_shows_hidden_columns_and_narrow_cells_as_excel_does() {
    use crate::support::hard_cases::{BODY, Sheet, shape};
    let mut sheet = Sheet::default();
    // B is hidden: its text shows nowhere, and A2's runs on over it,
    // though it holds a value.
    sheet.put("B1", "隠れた列の値", BODY);
    sheet.put("A2", "隠れた列を越えて続く長い文", BODY);
    sheet.put("B2", "隠", BODY);
    sheet.hide_column(2);
    // A number wider than its column is shortened as Excel's General
    // format shortens it.
    sheet.put("D1", "123456789.5", BODY);
    // A shape placed 20 pixels into the hidden column starts at its edge.
    sheet.set_drawing(format!(
        r#"<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>190500</xdr:colOff><xdr:row>3</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>{}<xdr:clientData/></xdr:twoCellAnchor>"#,
        shape(2, "rect", "図形")
    ));
    let (_temp, store) = book(sheet);
    // A value the content changes in the hidden column is listed, though
    // not drawn.
    let (reply, html) = edited_view(&store, "B1", "隠れた列の値", "隠れた列の新しい値");

    assert_eq!(reply["differences"], 1, "{reply}");
    assert!(html.contains("表 B1（非表示）"));
    assert!(!html.contains(r#"data-a="B1""#));
    let column = |c: u32| pixels(&html, &format!(r#"<div class="hd" data-c="{c}""#), "left");
    assert!(pixels(cell_tag(&html, "A2"), "<div", "width") > column(4) - column(1));
    assert!(html.contains("<span>1.23E+08</span>"));
    // The headings mark the hidden column with a double line.
    assert!(html.contains(&format!(
        r#"<div class="gap" style="left:{:.0}px;"#,
        column(3) - 2.0
    )));
    assert_eq!(pixels(&html, r#"<div class="shape"#, "left"), column(3));
}

#[test]
fn an_excel_view_lays_out_the_grid_and_drawings_of_the_original() {
    let (_temp, store) = project("order.xlsx");
    let html = fs::read_to_string(
        store.root.join(
            cli(&store, &["view", "order.xlsx"])["views"][0]["view"]
                .as_str()
                .unwrap(),
        ),
    )
    .unwrap();
    assert!(html.contains(r#"data-layout="sheets""#));
    assert!(html.contains(r#"class="grid""#));
    // The column letters and row numbers head the grid, each cell gives its
    // address to the formula bar, and a tab names each sheet.
    assert!(html.contains(">A</div>") && html.contains(">1</div>"));
    assert!(html.contains(r#"data-a="A2""#));
    assert!(html.contains(r#"id="formula""#));
    assert!(html.contains(r#"<button class="tab" data-go="0">受注</button>"#));
    assert!(html.contains("原本の商品"));
    // Without differences there is no list of them.
    assert!(!html.contains(r#"id="diffs""#));
    // The structure view reads the table: its headings, and the key and
    // nodes of each value.
    assert!(html.contains(r#"data-mode="structure""#));
    let start = html
        .find(r#"<script type="application/json" class="structure">"#)
        .unwrap();
    let json = &html[start..];
    let json = &json[json.find('>').unwrap() + 1..json.find("</script>").unwrap()];
    let structure: Value = serde_json::from_str(json).unwrap();
    let table = &structure["tables"][0];
    assert_eq!(table["element"], 0, "{table}");
    let cell = |address: &str| {
        table["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["address"] == address)
            .unwrap_or_else(|| panic!("{address} in {table}"))
            .clone()
    };
    assert_eq!(cell("A1")["heading"], true);
    assert_eq!(cell("A2")["key"], "商品", "{table}");
    assert_eq!(cell("A2")["shown"], true);
}

#[test]
fn an_excel_view_draws_merged_and_turned_cells_as_excel_does() {
    use crate::support::hard_cases::{BODY, Sheet};
    let mut sheet = Sheet::default();
    // A merge shows its first cell's value over all of it, and its text
    // does not run on beyond it.
    sheet.merge("B2:C3", "結合したセルの長い文はその外へはみ出さない", BODY);
    // Letters stacked one under another, a line each, and text turned.
    let stacked = BODY.aligned(r#"textRotation="255" vertical="center""#);
    sheet.merge("E2:E5", "縦書き", stacked);
    let turned = BODY.aligned(r#"textRotation="135""#);
    sheet.merge("G2:H3", "turned", turned);
    // Text centred across a selection is centred over the empty cells after
    // it centred so too.
    let across = BODY.aligned(r#"horizontal="centerContinuous""#);
    sheet.put("B7", "centred", across);
    sheet.put("C7", "", across);
    sheet.put("D7", "", across);
    sheet.put("E7", "", BODY);
    let (_temp, store) = book(sheet);
    let (reply, html) = edited_view(&store, "B7", "centred", "中央");
    assert_eq!(reply["differences"], 1, "{reply}");

    let column = |c: u32| pixels(&html, &format!(r#"<div class="hd" data-c="{c}""#), "left");
    let row = |r: u32| pixels(&html, &format!(r#"<div class="hd" data-r="{r}""#), "top") + 20.0;
    let merge = cell_tag(&html, "B2");
    assert_eq!(pixels(merge, "<div", "width"), column(4) - column(2));
    assert_eq!(pixels(merge, "<div", "height"), row(4) - row(2));
    assert!(!html.contains(r#"data-a="C2""#));
    // 135 degrees is 45 clockwise; the fixture's Yu Gothic sets its lines
    // 1.7 ems apart, and its stacked letters so.
    assert!(cell_tag(&html, "G2").contains("c k") && cell_tag(&html, "G2").contains(" t\""));
    assert!(html.contains("--turn:45deg;"));
    assert!(html.contains("writing-mode:vertical-rl;"));
    assert!(html.contains("letter-spacing:0.70em;"));
    assert_eq!(
        pixels(cell_tag(&html, "B7"), "<div", "width"),
        column(5) - column(2)
    );
}

/// The workbook `bytes` with `from` replaced by `to` in each of its parts.
fn respelled(bytes: &[u8], changes: &[(&str, &str)]) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut written = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let mut text = String::new();
        entry.read_to_string(&mut text).unwrap();
        for (from, to) in changes {
            text = text.replace(from, to);
        }
        written
            .start_file(
                entry.name().unwrap(),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        written.write_all(text.as_bytes()).unwrap();
    }
    written.finish().unwrap().into_inner()
}

#[test]
fn a_view_writes_what_an_original_names_shapes_and_colours_as_text() {
    use crate::support::hard_cases::{BODY, HEAD, Sheet, anchor, shape, workbook};
    let mut sheet = Sheet::default();
    sheet.put("A1", "見出し<!--", HEAD);
    sheet.put("A2", "値", BODY);
    sheet.set_drawing(anchor("C2:E5", &shape(2, "rect", "箱")));
    let book = workbook(vec![("表".into(), sheet)]);
    // A shape's ID that closes its attribute and opens an element, and
    // colours that are not six hexadecimal digits: one that closes the
    // style and opens a comment, and one whose last six bytes begin within
    // a character.
    let fill = book_fill(&book);
    for colour in ["FF&quot;&gt;&lt;!--", "ééééa"] {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::init(temp.path(), "docs").unwrap();
        fs::write(
            store.root.join("docs/book.xlsx"),
            respelled(
                &book,
                &[
                    (
                        r#"<xdr:cNvPr id="2""#,
                        r#"<xdr:cNvPr id="2&quot;&gt;&lt;img src=x onerror=alert(1)&gt;""#,
                    ),
                    (
                        &format!(r#"<fgColor rgb="{fill}"/>"#),
                        &format!(r#"<fgColor rgb="{colour}"/>"#),
                    ),
                ],
            ),
        )
        .unwrap();
        store.import(&store.root.join("docs/book.xlsx")).unwrap();
        let prompt = store.root.join("prompt.txt");
        fs::write(&prompt, "view fixture").unwrap();
        store
            .record("book.xlsx", "fixture", "fixture", &prompt)
            .unwrap();
        store.adopt("book.xlsx").unwrap();
        let reply = cli(&store, &["view", "book.xlsx"]);
        let html = fs::read_to_string(store.root.join(reply["views"][0]["view"].as_str().unwrap()))
            .unwrap();
        assert!(
            html.contains(r##"data-shape="#2&quot;&gt;&lt;img src=x onerror=alert(1)&gt;""##),
            "{colour}"
        );
        assert!(!html.contains("<img src=x"), "{colour}");
        assert!(!html.contains("<!--"), "{colour}");
        assert!(html.contains("見出し&lt;!--"), "{colour}");
        assert!(!html.contains("background:#\""), "{colour}");
    }
}

/// The colour the workbook `bytes` fills its heading cells with, as written.
fn book_fill(bytes: &[u8]) -> String {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut styles = String::new();
    archive
        .by_name("xl/styles.xml")
        .unwrap()
        .read_to_string(&mut styles)
        .unwrap();
    let start = styles.find(r#"<fgColor rgb=""#).unwrap() + 14;
    styles[start..start + styles[start..].find('"').unwrap()].to_owned()
}
