//! Slides added from a layout, moved in the show order and hidden from or
//! shown in the slide show through the CLI, recorded like other slide
//! operations and written on apply.
use arp4_cli::{document_source::Source, documents::Store};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn cli(store: &Store, args: &[&str], expected: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_arp4"))
        .current_dir(&store.root)
        .args(["documents"])
        .args(args)
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(output.status.success(), expected, "{args:?}: {reply}");
    reply
}

#[test]
fn slides_are_moved_hidden_and_shown_through_recorded_operations() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = temp.path().join("docs/order.pptx");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.pptx"),
        &source,
    )
    .unwrap();
    store.import(&source).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("order.pptx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("order.pptx").unwrap();
    let before = fs::read(temp.path().join(".arp/documents/order.pptx/mappings.yml")).unwrap();
    let planned = cli(
        &store,
        &[
            "slides",
            "move",
            "order.pptx",
            "--slide",
            "slide-2",
            "--before",
            "slide-1",
            "--id",
            "first",
            "--reason",
            "agenda first",
            "--dry-run",
        ],
        true,
    );
    assert_eq!(planned["slides"], serde_json::json!(["slide-2", "slide-1"]));
    assert_eq!(
        fs::read(temp.path().join(".arp/documents/order.pptx/mappings.yml")).unwrap(),
        before
    );
    let moved = cli(
        &store,
        &[
            "slides",
            "move",
            "order.pptx",
            "--slide",
            "slide-2",
            "--before",
            "slide-1",
            "--id",
            "first",
            "--reason",
            "agenda first",
        ],
        true,
    );
    assert_eq!(moved["operation"]["kind"], "move_slide");
    assert_eq!(moved["added_pages"], serde_json::json!([]));
    // Repeating the command is reported unchanged; reusing its ID otherwise is refused.
    let again = cli(
        &store,
        &[
            "slides",
            "move",
            "order.pptx",
            "--slide",
            "slide-2",
            "--before",
            "slide-1",
            "--id",
            "first",
            "--reason",
            "agenda first",
        ],
        true,
    );
    assert_eq!(again["state"], "unchanged");
    let conflict = cli(
        &store,
        &[
            "slides",
            "hide",
            "order.pptx",
            "--slide",
            "slide-1",
            "--id",
            "first",
            "--reason",
            "draft",
        ],
        false,
    );
    assert_eq!(conflict["error"]["code"], "operation_id_conflict");
    let hidden = cli(
        &store,
        &[
            "slides",
            "hide",
            "order.pptx",
            "--slide",
            "slide-1",
            "--reason",
            "draft",
        ],
        true,
    );
    assert_eq!(hidden["operation"]["id"], "hide-slide-1");
    assert_eq!(hidden["operation"]["hidden"], true);
    let refused = cli(
        &store,
        &[
            "slides",
            "move",
            "order.pptx",
            "--slide",
            "slide-1",
            "--after",
            "slide-1",
            "--reason",
            "x",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_slide");

    cli(
        &store,
        &["review", "order.pptx", "--reviewer", "fixture"],
        true,
    );
    let candidate = temp.path().join(".arp/cache/export/order.pptx");
    let report = cli(
        &store,
        &[
            "export",
            "order.pptx",
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    assert_eq!(
        report["slide_order"],
        serde_json::json!(["slide-2", "slide-1"])
    );
    let written = Source::open(&candidate).unwrap();
    let sheets = written.sheets();
    assert_eq!(sheets[0]["state"], "visible");
    assert_eq!(sheets[1]["state"], "hidden");
    assert_eq!(sheets[1]["cells"][0]["value"], "Synthetic order");
    let bytes = fs::read(&candidate).unwrap();
    cli(
        &store,
        &[
            "apply",
            "order.pptx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    );
    // The original is the candidate looked at.
    assert_eq!(
        fs::read(store.root.join("docs").join("order.pptx")).unwrap(),
        bytes
    );
    // After apply the slide that was first is slide-2, hidden; show it again.
    let shown = cli(
        &store,
        &[
            "slides",
            "show",
            "order.pptx",
            "--slide",
            "slide-2",
            "--reason",
            "final",
        ],
        true,
    );
    assert_eq!(shown["operation"]["hidden"], false);
}

fn adopted(temp: &Path) -> Store {
    let store = Store::init(temp, "docs").unwrap();
    let source = temp.join("docs/order.pptx");
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/document-roundtrip/fixtures/order.pptx"),
        &source,
    )
    .unwrap();
    store.import(&source).unwrap();
    let prompt = temp.join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("order.pptx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("order.pptx").unwrap();
    store
}

#[test]
fn a_slide_added_from_a_layout_takes_its_text_into_the_empty_placeholders() {
    let temp = tempfile::tempdir().unwrap();
    let store = adopted(temp.path());
    let extraction = arp4_cli::extraction::read(
        &temp
            .path()
            .join(".arp/documents/order.pptx/extraction.json"),
    )
    .unwrap();
    let layout = extraction["slide_layouts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == "Title and Content")
        .unwrap();
    // The layout's title and content placeholders; date, footer and number are left off.
    assert_eq!(layout["cells"].as_array().unwrap().len(), 2);
    assert_eq!(layout["cells"][0]["font"]["size"], 44);
    let refused = cli(
        &store,
        &[
            "slides",
            "add",
            "order.pptx",
            "--layout",
            "No Such Layout",
            "--after",
            "slide-1",
            "--reason",
            "x",
        ],
        false,
    );
    assert_eq!(refused["error"]["code"], "invalid_layout");
    assert!(
        refused.to_string().contains("Title and Content"),
        "{refused}"
    );
    let added = cli(
        &store,
        &[
            "slides",
            "add",
            "order.pptx",
            "--layout",
            "Title and Content",
            "--after",
            "slide-1",
            "--id",
            "agenda",
            "--reason",
            "agenda",
        ],
        true,
    );
    assert_eq!(
        added["operation"]["layout"],
        "ppt/slideLayouts/slideLayout2.xml"
    );
    assert_eq!(
        added["added_pages"],
        serde_json::json!(["content/agenda.yml"])
    );
    assert_eq!(
        added["slides"],
        serde_json::json!(["slide-1", "agenda", "slide-2"])
    );
    // The page lists the empty placeholders; their text is written there.
    let page_path = temp
        .path()
        .join(".arp/documents/order.pptx/content/agenda.yml");
    let mut page = arp4_cli::data::read(&page_path, Some("content")).unwrap();
    assert_eq!(
        page["elements"],
        serde_json::json!([{"text":""},{"text":""}])
    );
    page["elements"][0]["text"] = serde_json::json!("議題");
    page["elements"][1]["text"] = serde_json::json!(
        "背景
目的"
    );
    arp4_cli::data::write(&page_path, &page).unwrap();
    cli(
        &store,
        &["review", "order.pptx", "--reviewer", "fixture"],
        true,
    );
    let candidate = temp.path().join(".arp/cache/export/order.pptx");
    let report = cli(
        &store,
        &[
            "export",
            "order.pptx",
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    assert_eq!(
        report["slide_order"],
        serde_json::json!(["slide-1", "agenda", "slide-2"])
    );
    let written = Source::open(&candidate).unwrap();
    let sheets = written.sheets();
    let values: Vec<_> = sheets[1]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].clone())
        .collect();
    assert_eq!(
        values,
        [
            serde_json::json!("議題"),
            serde_json::json!(
                "背景
目的"
            )
        ]
    );
    assert_eq!(sheets[1]["cells"][0]["font"]["size"], 44);
    let bytes = fs::read(&candidate).unwrap();
    cli(
        &store,
        &[
            "apply",
            "order.pptx",
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    );
    // The original is the candidate looked at.
    assert_eq!(
        fs::read(store.root.join("docs").join("order.pptx")).unwrap(),
        bytes
    );
}
