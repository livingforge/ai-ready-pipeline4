//! Shapes, pictures, connectors and groups of slides as drawings of the
//! extraction, at their places on the slide in points, and as references in
//! the content body like Excel's drawings.
use crate::support::slide_deck;
use arp4_cli::{document_source::Source, documents::Store};
use serde_json::{Value, json};
use slide_deck::deck;
use std::fs;

fn drawing<'a>(drawings: &'a [Value], name: &str) -> &'a Value {
    drawings.iter().find(|d| d["name"] == name).unwrap()
}

#[test]
fn slide_drawings_record_places_in_points_fills_lines_and_pictures() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("deck.pptx");
    fs::write(&path, deck()).unwrap();
    let source = Source::open(&path).unwrap();
    let sheets = source.sheets();
    let drawings = sheets[0]["drawings"].as_array().unwrap();
    // Group children are mapped out of the group, scaled to half size.
    assert_eq!(
        drawing(drawings, "Group")["anchor"],
        json!({"kind":"slide","left":100,"top":100,"width":100,"height":50,"rotation":0})
    );
    let boxed = drawing(drawings, "Box");
    assert_eq!(
        boxed["anchor"],
        json!({"kind":"slide","left":150,"top":100,"width":50,"height":50,"rotation":0})
    );
    assert_eq!(boxed["group"], "ppt/slides/slide1.xml#10");
    assert_eq!(boxed["fill"], "FFC000");
    assert_eq!(boxed["line"], json!({"color":"4F81BD","width":2}));
    assert_eq!(boxed["font"]["size"], 10);
    assert_eq!(drawing(drawings, "Oval")["fill"], "none");
    assert_eq!(
        drawing(drawings, "Arrow")["connections"],
        json!([
            {"end":"stCxn","target":"ppt/slides/slide1.xml#11","site":"3","basis":"explicit"},
            {"end":"endCxn","target":"ppt/slides/slide1.xml#12","site":"1","basis":"explicit"}
        ])
    );
    let logo = drawing(drawings, "Logo");
    assert_eq!(logo["kind"], "picture");
    assert_eq!(logo["anchor"]["rotation"], 90);
    assert_eq!(logo["image"]["asset"], "image-001.png");
    assert_eq!(
        drawing(drawings, "Title 1")["placeholder"],
        json!({"type":"title","index":null})
    );
    assert_eq!(
        source
            .image_assets(&arp4_cli::project::AssetLimits::default())
            .unwrap()
            .files["image-001.png"],
        b"\x89PNG logo"
    );
    // The box's text is the slide's paragraph, not shape text of its own.
    let cells: Vec<_> = sheets[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].clone())
        .collect();
    assert!(cells.contains(&json!("箱")), "{cells:?}");
}

#[test]
fn imported_slides_reference_their_drawings_in_the_content_body() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::init(temp.path(), "docs").unwrap();
    let source = temp.path().join("docs/deck.pptx");
    fs::write(&source, deck()).unwrap();
    store.import(&source).unwrap();
    let prompt = temp.path().join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("deck.pptx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("deck.pptx").unwrap();
    let page = arp4_cli::data::read(
        &temp
            .path()
            .join(".arp/documents/deck.pptx/content/slide-1.yml"),
        Some("content"),
    )
    .unwrap();
    let kinds: Vec<_> = page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e.as_object().unwrap().keys().next().cloned())
        .collect();
    assert_eq!(
        kinds.iter().filter(|k| *k == "image").count(),
        1,
        "{kinds:?}"
    );
    // The title and the table frame; the connector joins the group's two
    // shapes into a diagram, which holds the box's paragraph as its text.
    assert_eq!(
        kinds.iter().filter(|k| *k == "drawing").count(),
        2,
        "{kinds:?}"
    );
    let diagram = page["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|e| e.get("diagram"))
        .unwrap();
    let shapes = diagram["shapes"].as_array().unwrap();
    let ids: Vec<_> = shapes.iter().map(|s| s["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 2, "{diagram}");
    assert!(ids.contains(&"s11") && ids.contains(&"s12"), "{diagram}");
    let boxed = shapes.iter().find(|s| s["id"] == "s11").unwrap();
    assert_eq!(boxed["text"], "箱");
    assert_eq!(boxed["shape"], "四角形");
    // No arrowhead: the line joins the box and the oval without a direction.
    assert_eq!(diagram["lines"], json!(["箱 — s12"]));
    assert!(
        !page["elements"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.get("text") == Some(&json!("箱"))),
        "{page}"
    );
    let read = store.elements("deck.pptx", false).unwrap();
    let visuals = read["pages"]["sheet-1"]["visuals"].as_object().unwrap();
    let logo = visuals
        .values()
        .find(|v| v["drawing_id"] == "ppt/slides/slide1.xml#14")
        .unwrap();
    assert_eq!(logo["asset"], "assets/image-001.png");
    assert_eq!(logo["anchor"]["kind"], "slide");
    assert!(
        temp.path()
            .join(".arp/documents/deck.pptx/assets/image-001.png")
            .exists()
    );
    let boxed = visuals
        .values()
        .find(|v| v["drawing_id"] == "ppt/slides/slide1.xml#11")
        .unwrap();
    assert!(
        boxed["parent"]
            .as_str()
            .is_some_and(|p| p.starts_with("visual_"))
    );
}
