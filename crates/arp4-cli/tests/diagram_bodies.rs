//! Drawings joined by lines as one diagram element of the content body: what
//! each end of a line meets, recorded or inferred from where it lies, the
//! direction its arrowheads give, and the texts that are its only values.
use crate::support::export_confirmation;
use crate::support::hard_cases::{BODY, HEAD, Sheet, anchor, shape, workbook};
use arp4_cli::{data, documents::Store, excel::Workbook};
use serde_json::{Value, json};
use std::fs;

/// A line `id` of `geometry` with the line properties `line`, attached to
/// the shapes `ends` when given.
fn line(id: u32, geometry: &str, ends: Option<(u32, u32)>, line: &str) -> String {
    let ends = ends.map_or(String::new(), |(from, to)| {
        format!(r#"<a:stCxn id="{from}" idx="3"/><a:endCxn id="{to}" idx="1"/>"#)
    });
    format!(
        r#"<xdr:cxnSp macro=""><xdr:nvCxnSpPr><xdr:cNvPr id="{id}" name="Line {id}"/><xdr:cNvCxnSpPr>{ends}</xdr:cNvCxnSpPr></xdr:nvCxnSpPr><xdr:spPr><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom><a:ln>{line}</a:ln></xdr:spPr></xdr:cxnSp>"#
    )
}

/// Three steps on row 3: the first two joined by a connector, the second
/// and the third by a line drawn between them with its arrowhead at its
/// start, and a dashed arrow from the third to a cell holding text. A line
/// elsewhere touches nothing, and a note stands alone.
fn book() -> Vec<u8> {
    let mut sheet = Sheet::default();
    sheet.put("A1", "流れ", HEAD);
    sheet.put("K3", "差戻し", BODY);
    sheet.set_drawing(
        [
            anchor("B3:C4", &shape(2, "roundRect", "受付")),
            anchor("E3:F4", &shape(3, "roundRect", "審査")),
            anchor("H3:I4", &shape(4, "flowChartDecision", "承認?")),
            anchor(
                "D3:D3",
                &line(
                    5,
                    "straightConnector1",
                    Some((2, 3)),
                    r#"<a:tailEnd type="triangle"/>"#,
                ),
            ),
            anchor(
                "G3:G3",
                &line(6, "line", None, r#"<a:headEnd type="arrow"/>"#),
            ),
            anchor(
                "J3:J3",
                &line(
                    7,
                    "line",
                    None,
                    r#"<a:prstDash val="dash"/><a:tailEnd type="triangle"/>"#,
                ),
            ),
            anchor("B10:C10", &line(8, "line", None, "")),
            anchor("B12:C13", &shape(9, "rect", "メモ")),
        ]
        .concat(),
    );
    workbook(vec![("図".into(), sheet)])
}

/// Shapes a shape encloses are written with it as one diagram without
/// lines, which tells what each is, where, and which holds which.
#[test]
fn shapes_a_shape_encloses_are_written_together_without_lines() {
    let mut sheet = Sheet::default();
    sheet.put("A1", "配置", HEAD);
    sheet.set_drawing(
        [
            anchor("B3:G8", &shape(2, "rect", "受注管理")),
            anchor("C4:D5", &shape(3, "roundRect", "入力")),
            anchor("E6:F7", &shape(4, "ellipse", "出力")),
            anchor("B12:C13", &shape(5, "rect", "メモ")),
        ]
        .concat(),
    );
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(
        store.root.join("docs/book.xlsx"),
        workbook(vec![("図".into(), sheet)]),
    )
    .unwrap();
    store.import(&store.root.join("docs/book.xlsx")).unwrap();
    let dir = store.proposal("book.xlsx").unwrap();
    let page = data::read(&dir.join("content/図.yml"), Some("content")).unwrap();
    let elements = page["elements"].as_array().unwrap();
    let diagrams: Vec<&Value> = elements.iter().filter_map(|e| e.get("diagram")).collect();
    assert_eq!(
        diagrams,
        [&json!({"at":"B3:G8","shapes":[
            {"id":"s2","shape":"四角形","at":"B3:G8","text":"受注管理"},
            {"id":"s3","shape":"角丸四角形","at":"C4:D5","in":"s2","text":"入力"},
            {"id":"s4","shape":"楕円","at":"E6:F7","in":"s2","text":"出力"}]})]
    );
    // A shape apart stays a drawing.
    assert!(elements.contains(&json!({"drawing": null})), "{page}");
    store.inspect(&dir, false).unwrap();
}

fn project() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(store.root.join("docs/book.xlsx"), book()).unwrap();
    store.import(&store.root.join("docs/book.xlsx")).unwrap();
    let prompt = store.root.join("prompt.txt");
    fs::write(&prompt, "diagram fixture").unwrap();
    store
        .record("book.xlsx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("book.xlsx").unwrap();
    (temp, store)
}

fn content(store: &Store) -> std::path::PathBuf {
    store.document("book.xlsx").unwrap().join("content/図.yml")
}

fn diagrams(page: &Value) -> Vec<&Value> {
    page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e.get("diagram"))
        .collect()
}

#[test]
fn lines_join_shapes_by_recorded_connections_or_where_their_ends_lie() {
    let (_temp, store) = project();
    let page = data::read(&content(&store), Some("content")).unwrap();
    let found = diagrams(&page);
    assert_eq!(found.len(), 2, "{page}");
    assert_eq!(
        *found[0],
        json!({
            "at": "B3:J4",
            "shapes": [
                {"id":"s2","shape":"角丸四角形","at":"B3:C4","text":"受付"},
                {"id":"s3","shape":"角丸四角形","at":"E3:F4","text":"審査"},
                {"id":"s4","shape":"判断","at":"H3:I4","text":"承認?"}
            ],
            "lines": [
                "受付 → 審査",
                "承認? → 審査（両端は近接で推定）",
                "承認? → セルK3「差戻し」（破線・両端は近接で推定）"
            ]
        })
    );
    assert_eq!(
        *found[1],
        json!({"at":"B10:C10","lines":["未接続(B10) — 未接続(D11)"]})
    );
    // A shape no line joins stays a drawing with its text after it.
    let elements = page["elements"].as_array().unwrap();
    let note = elements
        .iter()
        .position(|e| e.get("text") == Some(&json!("メモ")))
        .unwrap();
    assert_eq!(elements[note - 1], json!({"drawing": null}));
    assert!(
        !elements
            .iter()
            .any(|e| ["受付", "審査", "承認?"].contains(&e["text"].as_str().unwrap_or(""))),
        "{page}"
    );
    // The extraction keeps the arrowheads, the dash and the sizes of the grid.
    let dir = store.document("book.xlsx").unwrap();
    let extraction = arp4_cli::extraction::read(&dir.join("extraction.json")).unwrap();
    let drawings = extraction.sheets[0]["drawings"].as_array().unwrap();
    let marks = |id: &str| {
        let drawing = drawings
            .iter()
            .find(|d| d["id"].as_str().unwrap().ends_with(id))
            .unwrap();
        ["head_end", "tail_end", "dash"].map(|key| drawing[key].clone())
    };
    assert_eq!(marks("#6"), [json!("arrow"), Value::Null, Value::Null]);
    assert_eq!(marks("#7"), [Value::Null, json!("triangle"), json!("dash")]);
    assert!(extraction.sheets[0]["grid"]["column_width"].is_number());
}

#[test]
fn texts_of_a_diagram_are_edited_in_it_and_written_to_the_shapes() {
    let (_temp, store) = project();
    let path = content(&store);
    let dir = store.document("book.xlsx").unwrap();
    let original = fs::read(store.root.join("docs/book.xlsx")).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    // The lines still name the shape by its old text until the page is written again.
    let edited = text.replacen("      text: 審査\n", "      text: 確認\n", 1);
    assert_ne!(edited, text);
    fs::write(&path, &edited).unwrap();
    store.inspect(&dir, false).unwrap();

    for (changed, message) in [
        (
            edited.replacen("shape: 判断", "shape: 四角形", 1),
            "follow the original's drawings",
        ),
        (
            edited.replacen("    - 受付 → 審査\n", "", 1),
            "follow the original's drawings",
        ),
        (
            edited.replacen("      text: 受付\n", "", 1),
            "shape s2 lost its text",
        ),
    ] {
        fs::write(&path, changed).unwrap();
        let Err(error) = store.inspect(&dir, false) else {
            panic!("{message}: accepted");
        };
        let error = format!("{error:#}");
        assert!(error.contains(message), "{error}");
    }
    fs::write(&path, &edited).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let after = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    let texts: Vec<_> = after.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["text"].as_str())
        .collect();
    assert!(
        texts.contains(&"確認") && !texts.contains(&"審査"),
        "{texts:?}"
    );
    assert_ne!(
        fs::read(store.root.join("docs/book.xlsx")).unwrap(),
        original
    );
    // Imported again, the diagram names the shape by its new text.
    let page = data::read(
        &store.proposal("book.xlsx").unwrap().join("content/図.yml"),
        Some("content"),
    )
    .unwrap();
    assert_eq!(diagrams(&page)[0]["lines"][0], "受付 → 確認");
}

#[test]
fn a_copied_slide_writes_the_diagram_of_its_source() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = store.root.join("docs/deck.pptx");
    fs::write(&source, crate::support::slide_deck::deck()).unwrap();
    store.import(&source).unwrap();
    let prompt = store.root.join("prompt.txt");
    fs::write(&prompt, "diagram fixture").unwrap();
    store
        .record("deck.pptx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("deck.pptx").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(&store.root)
        .args([
            "documents",
            "slides",
            "insert",
            "deck.pptx",
            "--from",
            "slide-1",
            "--after",
            "slide-1",
            "--id",
            "copy1",
            "--reason",
            "copy",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let dir = store.document("deck.pptx").unwrap();
    let source = data::read(&dir.join("content/slide-1.yml"), Some("content")).unwrap();
    let copy = data::read(&dir.join("content/copy1.yml"), Some("content")).unwrap();
    assert_eq!(diagrams(&copy), diagrams(&source));
    assert_eq!(diagrams(&copy).len(), 1, "{copy}");
    store.inspect(&dir, false).unwrap();
}

/// A check box `id` labelled `text` in cell B3, `offset` EMU below its top.
fn check_box(id: u32, offset: u32, text: &str) -> String {
    format!(
        r#"<xdr:twoCellAnchor editAs="oneCell"><xdr:from><xdr:col>1</xdr:col><xdr:colOff>20000</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>{offset}</xdr:rowOff></xdr:from><xdr:to><xdr:col>1</xdr:col><xdr:colOff>900000</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:to>{}<xdr:clientData/></xdr:twoCellAnchor>"#,
        offset + 40000,
        shape(id, "rect", text)
    )
}

/// Four check boxes stacked in the tall cell B3 beside the item they
/// answer, listed in the drawing in another order than they are shown:
/// B, C, A, D from the top. B is checked; D is linked to no cell.
fn check_box_book() -> Vec<u8> {
    let mut sheet = Sheet::default();
    sheet.put("A1", "項目", HEAD);
    sheet.put("B1", "値", HEAD);
    sheet.put("A2", "Item-1", BODY);
    sheet.put("B2", "value-1", BODY);
    sheet.put("A3", "Item-2", BODY);
    sheet.set_drawing(
        [
            check_box(2, 90000, "Option-A"),
            check_box(3, 0, "Option-B"),
            check_box(4, 45000, "Option-C"),
            check_box(5, 135000, "Option-D"),
        ]
        .concat(),
    );
    sheet.check_box(2, false, Some("$D$5"));
    sheet.check_box(3, true, Some("D3"));
    sheet.check_box(4, false, Some("D4"));
    sheet.check_box(5, false, None);
    workbook(vec![("図".into(), sheet)])
}

fn check_box_project() -> (tempfile::TempDir, Store) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    fs::write(store.root.join("docs/book.xlsx"), check_box_book()).unwrap();
    store.import(&store.root.join("docs/book.xlsx")).unwrap();
    let prompt = store.root.join("prompt.txt");
    fs::write(&prompt, "check box fixture").unwrap();
    store
        .record("book.xlsx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("book.xlsx").unwrap();
    (temp, store)
}

#[test]
fn check_boxes_hold_their_labels_and_states_in_the_order_shown() {
    let (_temp, store) = check_box_project();
    let page = data::read(&content(&store), Some("content")).unwrap();
    let elements = page["elements"].as_array().unwrap();
    let boxes: Vec<_> = elements.iter().filter_map(|e| e.get("checkbox")).collect();
    assert_eq!(
        boxes,
        [
            &json!({"text":"Option-B","checked":true,"linked_cell":"D3","at":"B3"}),
            &json!({"text":"Option-C","checked":false,"linked_cell":"D4","at":"B3"}),
            &json!({"text":"Option-A","checked":false,"linked_cell":"D5","at":"B3"}),
            &json!({"text":"Option-D","checked":false,"at":"B3"}),
        ],
        "{page}"
    );
    // Neither the drawings nor their labels are elements of their own.
    assert!(
        elements
            .iter()
            .all(|e| e.get("drawing").is_none() && e.get("text").is_none()),
        "{page}"
    );
    let text = fs::read_to_string(content(&store)).unwrap();
    assert!(
        text.contains(
            "- checkbox:\n    text: Option-B\n    checked: true\n    linked_cell: D3\n    at: B3\n"
        ),
        "{text}"
    );
}

#[test]
fn the_label_of_a_check_box_is_edited_in_it_and_its_state_is_kept() {
    let (_temp, store) = check_box_project();
    let path = content(&store);
    let dir = store.document("book.xlsx").unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let edited = text.replacen("    text: Option-C\n", "    text: Option-E\n", 1);
    assert_ne!(edited, text);
    fs::write(&path, &edited).unwrap();
    store.inspect(&dir, false).unwrap();
    for (changed, message) in [
        (
            edited.replacen("    checked: false\n", "    checked: true\n", 1),
            "follow the original's check box",
        ),
        (
            edited.replacen("    linked_cell: D4\n", "    linked_cell: D9\n", 1),
            "follow the original's check box",
        ),
        (
            edited.replacen(
                "- checkbox:\n    text: Option-E\n",
                "- drawing: null\n- text: Option-E\n- checkbox:\n",
                1,
            ),
            "written as one checkbox element",
        ),
        (
            edited.replacen("    text: Option-E\n", "", 1),
            "lost its text",
        ),
    ] {
        fs::write(&path, changed).unwrap();
        let Err(error) = store.inspect(&dir, false) else {
            panic!("{message}: accepted");
        };
        let error = format!("{error:#}");
        assert!(error.contains(message), "{error}");
    }
    fs::write(&path, &edited).unwrap();
    store.review("book.xlsx", "fixture").unwrap();
    export_confirmation::apply(&store, "book.xlsx").unwrap();
    let after = Workbook::open(&store.root.join("docs/book.xlsx")).unwrap();
    let drawings = after.sheets[0]["drawings"].as_array().unwrap();
    let labels: Vec<_> = drawings.iter().filter_map(|d| d["text"].as_str()).collect();
    assert!(
        labels.contains(&"Option-E") && !labels.contains(&"Option-C"),
        "{labels:?}"
    );
    let states: Vec<_> = drawings
        .iter()
        .map(|d| d["control"]["checked"].clone())
        .collect();
    assert_eq!(
        states,
        [json!(false), json!(true), json!(false), json!(false)]
    );
}
