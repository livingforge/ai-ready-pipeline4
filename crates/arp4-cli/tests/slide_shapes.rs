//! Shapes, pictures and connectors of slides changed, added and deleted
//! through `documents shapes`, recorded as operations and written on export.
use crate::support::slide_deck;
use arp4_cli::{data::hash, document_source::Source, documents::Store};
use serde_json::{Value, json};
use slide_deck::{deck, png};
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

fn adopted(root: &Path) -> Store {
    let store = Store::init(root, "docs").unwrap();
    let source = root.join("docs/deck.pptx");
    fs::write(&source, deck()).unwrap();
    store.import(&source).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "Synthetic fixture").unwrap();
    store
        .record("deck.pptx", "fixture", "fixture", &prompt)
        .unwrap();
    store.adopt("deck.pptx").unwrap();
    store
}

fn drawings(sheet: &Value) -> Vec<Value> {
    sheet["drawings"].as_array().cloned().unwrap_or_default()
}

fn named<'a>(list: &'a [Value], name: &str) -> Option<&'a Value> {
    list.iter().find(|d| d["name"] == name)
}

#[test]
fn shapes_are_changed_added_joined_and_deleted_through_recorded_operations() {
    let temp = tempfile::tempdir().unwrap();
    let store = adopted(temp.path());
    let assets = temp.path().join(".arp/documents/deck.pptx/assets");
    fs::write(assets.join("photo.png"), png("photo")).unwrap();
    fs::write(assets.join("new-logo.png"), png("logo")).unwrap();
    let doc = "deck.pptx";
    let before = fs::read(temp.path().join(".arp/documents/deck.pptx/mappings.yml")).unwrap();
    let planned = cli(
        &store,
        &[
            "shapes",
            "update",
            doc,
            "--slide",
            "slide-1",
            "--shape",
            "ppt/slides/slide1.xml#11",
            "--left",
            "300",
            "--fill",
            "00B050",
            "--line",
            "none",
            "--reason",
            "move",
            "--dry-run",
        ],
        true,
    );
    assert_eq!(planned["state"], "planned");
    assert_eq!(
        fs::read(temp.path().join(".arp/documents/deck.pptx/mappings.yml")).unwrap(),
        before
    );
    for args in [
        vec![
            "shapes",
            "update",
            doc,
            "--slide",
            "slide-1",
            "--shape",
            "ppt/slides/slide1.xml#11",
            "--left",
            "300",
            "--fill",
            "00B050",
            "--line",
            "none",
            "--name",
            "Moved box",
            "--reason",
            "move",
        ],
        vec![
            "shapes",
            "add",
            doc,
            "--slide",
            "slide-1",
            "--type",
            "rounded_rectangle",
            "--name",
            "Note",
            "--left",
            "400",
            "--top",
            "300",
            "--width",
            "120",
            "--height",
            "60",
            "--fill",
            "FF0000",
            "--text",
            "新規\n二行目",
            "--id",
            "note",
            "--reason",
            "add",
        ],
        vec![
            "shapes",
            "add-connector",
            doc,
            "--slide",
            "slide-1",
            "--type",
            "elbow",
            "--name",
            "Link",
            "--from",
            "ppt/slides/slide1.xml#11",
            "--from-site",
            "3",
            "--to",
            "note",
            "--to-site",
            "1",
            "--line",
            "C00000",
            "--line-weight",
            "1.5",
            "--reason",
            "join",
        ],
        vec![
            "shapes",
            "add-picture",
            doc,
            "--slide",
            "slide-2",
            "--asset",
            "assets/photo.png",
            "--name",
            "Photo",
            "--description",
            "現場写真",
            "--left",
            "10",
            "--top",
            "20",
            "--width",
            "100",
            "--height",
            "80",
            "--reason",
            "photo",
        ],
        vec![
            "shapes",
            "replace-picture",
            doc,
            "--slide",
            "slide-1",
            "--shape",
            "ppt/slides/slide1.xml#14",
            "--asset",
            "assets/new-logo.png",
            "--reason",
            "new logo",
        ],
        vec![
            "shapes",
            "delete",
            doc,
            "--slide",
            "slide-1",
            "--shape",
            "ppt/slides/slide1.xml#13",
            "--reason",
            "drop arrow",
        ],
        vec![
            "shapes",
            "delete",
            doc,
            "--slide",
            "slide-1",
            "--shape",
            "ppt/slides/slide1.xml#12",
            "--reason",
            "drop oval",
        ],
    ] {
        let reply = cli(&store, &args, true);
        assert_eq!(reply["state"], "written", "{args:?}");
    }
    // Refusals: a shape with the slide's text, one joined by a connector, a
    // placeholder placed by its layout, an unknown shape and a missing asset.
    for (args, message) in [
        (
            vec![
                "shapes",
                "delete",
                doc,
                "--slide",
                "slide-1",
                "--shape",
                "ppt/slides/slide1.xml#2",
                "--reason",
                "x",
            ],
            "shows text",
        ),
        (
            vec![
                "shapes", "delete", doc, "--slide", "slide-1", "--shape", "note", "--reason", "x",
            ],
            "remove that operation",
        ),
        (
            vec![
                "shapes",
                "update",
                doc,
                "--slide",
                "slide-1",
                "--shape",
                "ppt/slides/slide1.xml#2",
                "--left",
                "5",
                "--reason",
                "x",
            ],
            "together",
        ),
        (
            vec![
                "shapes",
                "update",
                doc,
                "--slide",
                "slide-1",
                "--shape",
                "ppt/slides/slide1.xml#99",
                "--left",
                "5",
                "--reason",
                "x",
            ],
            "not a shape of the slide",
        ),
        (
            vec![
                "shapes",
                "add-picture",
                doc,
                "--slide",
                "slide-1",
                "--asset",
                "assets/missing.png",
                "--name",
                "x",
                "--left",
                "1",
                "--top",
                "1",
                "--width",
                "1",
                "--height",
                "1",
                "--reason",
                "x",
            ],
            "image asset missing",
        ),
        (
            vec![
                "shapes", "update", doc, "--slide", "notes-1", "--shape", "x#1", "--left", "1",
                "--reason", "x",
            ],
            "not a slide here",
        ),
    ] {
        let reply = cli(&store, &args, false);
        assert!(reply.to_string().contains(message), "{args:?}: {reply}");
    }
    let joined = cli(
        &store,
        &[
            "shapes",
            "delete",
            doc,
            "--slide",
            "slide-1",
            "--shape",
            "ppt/slides/slide1.xml#11",
            "--reason",
            "x",
        ],
        false,
    );
    assert!(
        joined.to_string().contains("shows text") || joined.to_string().contains("connector"),
        "{joined}"
    );

    cli(&store, &["review", doc, "--reviewer", "fixture"], true);
    let candidate = temp.path().join(".arp/cache/export/deck.pptx");
    cli(
        &store,
        &[
            "export",
            doc,
            "--out",
            candidate.to_str().unwrap(),
            "--no-render",
        ],
        true,
    );
    let written = Source::open(&candidate).unwrap();
    let sheets = written.sheets();
    let slide = drawings(&sheets[0]);
    let moved = named(&slide, "Moved box").unwrap();
    assert_eq!(moved["anchor"]["left"], 300);
    assert_eq!(moved["fill"], "00B050");
    assert_eq!(moved["line"]["color"], "none");
    let note = named(&slide, "Note").unwrap();
    assert_eq!(note["geometry"], "roundRect");
    assert_eq!(note["fill"], "FF0000");
    assert_eq!(note["text"], "新規\n二行目");
    let link = named(&slide, "Link").unwrap();
    assert_eq!(link["kind"], "connector");
    assert_eq!(link["line"], json!({"color":"C00000","width":1.5}));
    let targets: Vec<_> = link["connections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["target"].clone())
        .collect();
    assert_eq!(targets[0], "ppt/slides/slide1.xml#11");
    assert_eq!(targets[1], note["id"]);
    // The connector runs from the box's right side to the note's left side.
    assert_eq!(link["anchor"]["left"], 350);
    assert!(named(&slide, "Arrow").is_none() && named(&slide, "Oval").is_none());
    assert_eq!(
        named(&slide, "Logo").unwrap()["image"]["sha256"],
        hash(&png("logo"))
    );
    let second = drawings(&sheets[1]);
    let photo = named(&second, "Photo").unwrap();
    assert_eq!(
        photo["anchor"],
        json!({"kind":"slide","left":10,"top":20,"width":100,"height":80,"rotation":0})
    );
    assert_eq!(photo["description"], "現場写真");
    assert_eq!(photo["image"]["sha256"], hash(&png("photo")));
    // The new shape's text joins the slide's text.
    let texts: Vec<_> = sheets[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].clone())
        .collect();
    assert!(
        texts.ends_with(&[json!("新規"), json!("二行目")]),
        "{texts:?}"
    );
    let bytes = fs::read(&candidate).unwrap();
    cli(
        &store,
        &[
            "apply",
            doc,
            "--reviewer",
            "fixture",
            "--reason",
            "fixture",
            "--layout-reviewed",
        ],
        true,
    );
    // The original is the candidate looked at.
    assert_eq!(fs::read(store.root.join("docs").join(doc)).unwrap(), bytes);
}
