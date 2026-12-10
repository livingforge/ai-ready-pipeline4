//! What pictures show besides their words: the pictures of
//! `support/pictures`, drawn by its `generate.py`, are read with the words
//! the generator recorded for them (as an OCR engine gives words), and what
//! is read is compared with what each was drawn to show.
use arp4_cli::picture::{Seen, Word, of_pixels};
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf};

fn folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/pictures")
}

/// The opaque BGRA pixels of an 8-bit PNG that is not interlaced, with its
/// width and height.
fn png(bytes: &[u8]) -> (usize, usize, Vec<u8>) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let (mut at, mut data, mut palette) = (8, vec![], vec![]);
    let (mut width, mut height, mut kind) = (0, 0, 0);
    while at + 8 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let body = &bytes[at + 8..at + 8 + length];
        match &bytes[at + 4..at + 8] {
            b"IHDR" => {
                width = u32::from_be_bytes(body[..4].try_into().unwrap()) as usize;
                height = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                assert_eq!((body[8], body[12]), (8, 0), "8 bits, not interlaced");
                kind = body[9];
            }
            b"PLTE" => palette = body.to_vec(),
            b"IDAT" => data.extend_from_slice(body),
            _ => {}
        }
        at += 12 + length;
    }
    let channels = match kind {
        0 | 3 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        other => panic!("PNG colour type {other}"),
    };
    let mut raw = vec![];
    flate2::read::ZlibDecoder::new(&data[..])
        .read_to_end(&mut raw)
        .unwrap();
    let stride = width * channels;
    let mut rows = vec![0u8; stride * height];
    for y in 0..height {
        let filter = raw[y * (stride + 1)];
        let line = &raw[y * (stride + 1) + 1..][..stride];
        for x in 0..stride {
            let a = if x >= channels {
                rows[y * stride + x - channels]
            } else {
                0
            };
            let b = if y > 0 { rows[(y - 1) * stride + x] } else { 0 };
            let c = if x >= channels && y > 0 {
                rows[(y - 1) * stride + x - channels]
            } else {
                0
            };
            let predicted = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => {
                    let (pa, pb, pc) = (
                        (i16::from(b) - i16::from(c)).abs(),
                        (i16::from(a) - i16::from(c)).abs(),
                        (i16::from(a) + i16::from(b) - 2 * i16::from(c)).abs(),
                    );
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                other => panic!("PNG filter {other}"),
            };
            rows[y * stride + x] = line[x].wrapping_add(predicted);
        }
    }
    let mut pixels = Vec::with_capacity(width * height * 4);
    for pixel in rows.chunks_exact(channels) {
        let [r, g, b] = match kind {
            0 | 4 => [pixel[0]; 3],
            3 => {
                let i = usize::from(pixel[0]) * 3;
                [palette[i], palette[i + 1], palette[i + 2]]
            }
            _ => [pixel[0], pixel[1], pixel[2]],
        };
        pixels.extend_from_slice(&[b, g, r, 255]);
    }
    (width, height, pixels)
}

/// What the generator recorded of the picture `name`.
fn recorded(name: &str) -> Value {
    serde_json::from_slice(&std::fs::read(folder().join(format!("{name}.json"))).unwrap()).unwrap()
}

/// The picture `name` read with the words recorded for it.
fn read(name: &str) -> Value {
    let record = recorded(name);
    let (width, height, pixels) =
        png(&std::fs::read(folder().join(format!("{name}.png"))).unwrap());
    assert_eq!(record["size"], json!([width, height]));
    let words: Vec<Word> = record["words"]
        .as_array()
        .unwrap()
        .iter()
        .map(|word| Word {
            text: word["text"].as_str().unwrap().to_owned(),
            rect: serde_json::from_value(word["rect"].clone()).unwrap(),
            line: word["line"].as_u64().unwrap() as usize,
        })
        .collect();
    of_pixels(&Seen {
        width,
        height,
        pixels: &pixels,
        words: &words,
    })
    .unwrap()
}

/// Checks that what was read of a picture is a record the extraction
/// contract takes of an asset.
fn assert_recorded(picture: &Value) {
    static CONTRACT: std::sync::LazyLock<jsonschema::Validator> = std::sync::LazyLock::new(|| {
        let extraction = arp4_cli::schema("extraction").unwrap();
        let picture = &extraction["properties"]["assets"]["items"]["properties"]["picture"];
        jsonschema::validator_for(picture).unwrap()
    });
    let refused: Vec<String> = CONTRACT
        .iter_errors(picture)
        .map(|error| format!("{}: {error}", error.instance_path()))
        .collect();
    assert!(refused.is_empty(), "{refused:#?} in {picture:#}");
}

/// What a picture shows, a line each shape, connector and other finding.
fn brief(picture: &Value) -> String {
    let mut out = format!("\n{} ({})\n", picture["kind"], picture["basis"]);
    for key in ["shapes", "connectors", "marks", "emphasis", "controls"] {
        for item in picture[key].as_array().unwrap_or(&vec![]) {
            out.push_str(&format!("  {key}: {item}\n"));
        }
    }
    if let Some(chart) = picture.get("chart") {
        out.push_str(&format!("  chart: {chart}\n"));
    }
    out
}

/// Compares the shapes and connectors of `picture` with those `expected`:
/// the shapes in the order they are read by what each draws, is filled
/// with and stands in, the connectors by the shapes they join and their
/// arrowheads. `same` compares the text read of a shape or connector with
/// the text drawn.
fn assert_graph(picture: &Value, expected: &Value, same: &dyn Fn(&str, &str) -> bool) {
    let empty = vec![];
    let shapes = picture["shapes"].as_array().unwrap_or(&empty);
    let wanted = expected["shapes"].as_array().unwrap_or(&empty);
    assert_eq!(shapes.len(), wanted.len(), "shapes of {}", brief(picture));
    // The shape drawn with a text, as it was read.
    let read_as = |text: &Value| {
        let at = wanted.iter().position(|want| &want["text"] == text);
        at.map(|at| shapes[at]["id"].clone()).unwrap_or(Value::Null)
    };
    for (shape, want) in shapes.iter().zip(wanted) {
        let told = format!("{shape}, not {want}, of {}", brief(picture));
        assert_eq!(shape["geometry"], want["geometry"], "{told}");
        assert!(
            same(
                shape["text"].as_str().unwrap_or(""),
                want["text"].as_str().unwrap_or("")
            ),
            "{told}"
        );
        assert_eq!(shape.get("fill"), want.get("fill"), "{told}");
        match want.get("inside") {
            Some(outer) => assert_eq!(shape["inside"], read_as(outer), "{told}"),
            None => assert!(shape.get("inside").is_none(), "{told}"),
        }
    }
    let connectors = picture["connectors"].as_array().unwrap_or(&empty);
    let wanted = expected["connectors"].as_array().unwrap_or(&empty);
    assert_eq!(
        connectors.len(),
        wanted.len(),
        "connectors of {}",
        brief(picture)
    );
    for want in wanted {
        let text = |value: &Value| value.as_str().unwrap_or("").to_owned();
        let found = connectors.iter().any(|connector| {
            connector["from"] == read_as(&want["from"])
                && connector["to"] == read_as(&want["to"])
                && connector["arrow"] == want["arrow"]
                && same(&text(&connector["text"]), &text(&want["text"]))
        });
        assert!(found, "no connector {want} in {}", brief(picture));
    }
}

/// Whether a finding (a mark, an emphasis or a control) is the one
/// `want`ed: it has what was expected of it and no mark besides. `same`
/// compares a text read with the text drawn.
fn found_as(item: &Value, want: &Value, same: &dyn Fn(&str, &str) -> bool) -> bool {
    let told = item.as_object().unwrap().iter().all(|(name, value)| {
        match (name.as_str(), want.get(name)) {
            ("box" | "inside", _) => true,
            ("text" | "label", want) => same(
                value.as_str().unwrap(),
                want.and_then(Value::as_str).unwrap_or(""),
            ),
            ("color" | "highlight", Some(want)) => near(value, want),
            (_, want) => Some(value) == want,
        }
    });
    told && want.as_object().unwrap().iter().all(|(name, want)| {
        item.get(name).is_some()
            || (matches!(name.as_str(), "text" | "label") && same("", want.as_str().unwrap()))
    })
}

/// Compares the findings `key` of `picture` (its marks, emphasis or
/// controls) with those `expected`, in order. Where `loosely`, as many as
/// a quarter of those expected may be missing, as an OCR engine misses
/// words; none may be found that was not expected.
fn assert_list(
    picture: &Value,
    expected: &Value,
    key: &str,
    same: &dyn Fn(&str, &str) -> bool,
    loosely: bool,
) {
    let empty = vec![];
    let found = picture[key].as_array().unwrap_or(&empty);
    let wanted = expected[key].as_array().unwrap_or(&empty);
    let missing = if loosely { wanted.len().div_ceil(4) } else { 0 };
    assert!(
        found.len() <= wanted.len() && found.len() + missing >= wanted.len(),
        "{key} of {}",
        brief(picture)
    );
    let mut rest = wanted.iter();
    for item in found {
        assert!(
            rest.any(|want| found_as(item, want, same)),
            "{key}: {item} of {}",
            brief(picture)
        );
    }
}

/// Whether two colours (`RRGGBB`) are the same but for the edges drawing
/// softens.
fn near(a: &Value, b: &Value) -> bool {
    let channels = |v: &Value| -> Vec<i32> {
        let text = v.as_str().unwrap();
        (0..3)
            .map(|i| i32::from_str_radix(&text[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    };
    channels(a)
        .iter()
        .zip(channels(b))
        .all(|(a, b)| (a - b).abs() <= 8)
}

/// Compares the chart of `picture` with the one `expected`: its kind, its
/// categories and series, each value within a hundredth and a half of the
/// axis.
fn assert_chart(picture: &Value, expected: &Value, same: &dyn Fn(&str, &str) -> bool) {
    let (chart, want) = (&picture["chart"], &expected["chart"]);
    if want.is_null() {
        assert!(chart.is_null(), "{}", brief(picture));
        return;
    }
    let told = brief(picture);
    assert_eq!(chart["type"], want["type"], "{told}");
    for mark in ["horizontal", "stacked"] {
        assert_eq!(chart.get(mark), want.get(mark), "{mark} of {told}");
    }
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_owned())
            .collect()
    };
    let (categories, wanted) = (names(&chart["categories"]), names(&want["categories"]));
    assert_eq!(categories.len(), wanted.len(), "{told}");
    for (read, drawn) in categories.iter().zip(&wanted) {
        assert!(same(read, drawn), "{told}");
    }
    let axis = &chart["value_axis"];
    let within = 0.015 * (axis["max"].as_f64().unwrap() - axis["min"].as_f64().unwrap());
    let (series, wanted) = (
        chart["series"].as_array().unwrap(),
        want["series"].as_array().unwrap(),
    );
    assert_eq!(series.len(), wanted.len(), "{told}");
    for (series, want) in series.iter().zip(wanted) {
        assert_eq!(series["type"], want["type"], "{told}");
        assert!(near(&series["color"], &want["color"]), "{told}");
        assert!(
            same(
                series["name"].as_str().unwrap_or(""),
                want["name"].as_str().unwrap()
            ),
            "{told}"
        );
        let (values, wanted) = (
            series["values"].as_array().unwrap(),
            want["values"].as_array().unwrap(),
        );
        assert_eq!(values.len(), wanted.len(), "{told}");
        for (value, want) in values.iter().zip(wanted) {
            let apart = (value.as_f64().unwrap_or(f64::MAX) - want.as_f64().unwrap()).abs();
            assert!(apart <= within, "{value}, not {want}, in {told}");
        }
    }
}

/// Compares all `picture` shows with what was `expected` of it; its
/// marks, emphasis and controls `loosely` where words may have been missed.
fn assert_shown(
    picture: &Value,
    expected: &Value,
    same: &dyn Fn(&str, &str) -> bool,
    loosely: bool,
) {
    assert_eq!(picture["kind"], expected["kind"], "{}", brief(picture));
    if expected["kind"] == "screen" {
        // What is left of a screen's boxes is not compared: its frames.
        assert!(picture.get("connectors").is_none(), "{}", brief(picture));
    } else {
        assert_graph(picture, expected, same);
    }
    for key in ["marks", "emphasis", "controls"] {
        assert_list(picture, expected, key, same, loosely);
    }
    assert_chart(picture, expected, same);
}

/// Checks the picture `name`, read with its recorded words, against what
/// it was drawn to show.
fn check(name: &str) -> Value {
    let picture = read(name);
    let expected = &recorded(name)["expected"];
    assert_eq!(picture["basis"], "pixels");
    assert_recorded(&picture);
    assert_shown(&picture, expected, &|a, b| a == b, false);
    picture
}

/// Whether most letters of a text read are those of the text drawn, in
/// order: an OCR engine misreads a letter here and there.
fn alike(a: &str, b: &str) -> bool {
    let strip = |s: &str| -> Vec<char> {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let (a, b) = (strip(a), strip(b));
    if a.is_empty() || b.is_empty() {
        return a.is_empty() && b.is_empty();
    }
    // The longest run of letters both have in order.
    let mut table = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in 0..a.len() {
        for j in 0..b.len() {
            table[i + 1][j + 1] = if a[i] == b[j] {
                table[i][j] + 1
            } else {
                table[i][j + 1].max(table[i + 1][j])
            };
        }
    }
    2 * table[a.len()][b.len()] >= a.len().max(b.len())
}

/// The pictures drawn, by name.
const PICTURES: [&str; 12] = [
    "flow",
    "system",
    "store",
    "review",
    "checklist",
    "table",
    "paragraph",
    "blank",
    "photo",
    "bars",
    "trend",
    "form",
];

#[test]
fn a_flowchart_is_read_as_its_shapes_and_arrows() {
    check("flow");
}

#[test]
fn a_system_diagram_is_read_with_its_frames_fills_and_dashed_lines() {
    check("system");
}

#[test]
fn a_cylinder_is_one_shape_of_its_lid_and_body() {
    check("store");
}

/// A picture drawn from records says what it draws: the same flowchart as
/// an SVG picture and as an enhanced metafile is read from its elements
/// and records, its text as written.
#[test]
fn a_flowchart_drawn_from_records_is_read_without_its_pixels() {
    let expected = &recorded("drawn")["expected"];
    let svg = std::fs::read(folder().join("drawn.svg")).unwrap();
    let picture = arp4_cli::picture::of_svg(&svg).unwrap();
    assert_eq!(picture["basis"], "records");
    assert_eq!(picture["size"], json!([700, 480]));
    assert_recorded(&picture);
    assert_shown(&picture, expected, &|a, b| a == b, false);
    let emf = std::fs::read(folder().join("drawn.emf")).unwrap();
    let picture = arp4_cli::picture::of_emf(&emf, [1400, 960]).unwrap();
    assert_eq!(picture["basis"], "records");
    assert_recorded(&picture);
    assert_shown(&picture, expected, &|a, b| a == b, false);
    // Measured in the pixels of the picture drawn, as far across and down
    // it as the box is across and down the drawing.
    let start: Vec<f64> = serde_json::from_value(picture["shapes"][0]["box"].clone()).unwrap();
    assert!(
        (start[0] / start[2] - 270.0 / 160.0).abs() <= 0.05,
        "{start:?}"
    );
    assert!(
        (start[2] / start[3] - 160.0 / 50.0).abs() <= 0.1,
        "{start:?}"
    );
}

/// The lines from a box of a tree to the boxes under it leave it at one
/// place and part there: a connector each, not one line from one box under
/// it to the other.
#[test]
fn lines_that_part_at_the_side_of_a_shape_are_a_connector_each() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="140">
<rect x="100" y="10" width="100" height="30" fill="#DDEBF7" stroke="#000"/>
<rect x="20" y="100" width="100" height="30" fill="#DDEBF7" stroke="#000"/>
<rect x="180" y="100" width="100" height="30" fill="#DDEBF7" stroke="#000"/>
<text x="130" y="30" font-size="12">社長</text>
<text x="40" y="120" font-size="12">品質課</text>
<text x="200" y="120" font-size="12">管理本部</text>
<path d="M150,40L150,70L70,70L70,100" fill="none" stroke="#595959"/>
<path d="M150,40L150,70L230,70L230,100" fill="none" stroke="#595959"/>
</svg>"##;
    let picture = arp4_cli::picture::of_svg(svg.as_bytes()).unwrap();
    let id = |text: &str| {
        picture["shapes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|shape| shape["text"] == text)
            .unwrap_or_else(|| panic!("{text} of {}", brief(&picture)))["id"]
            .clone()
    };
    let mut ends: Vec<(Value, Value)> = picture["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|connector| (connector["from"].clone(), connector["to"].clone()))
        .collect();
    ends.sort_by_key(|(_, to)| to.to_string());
    let mut wanted = vec![(id("社長"), id("品質課")), (id("社長"), id("管理本部"))];
    wanted.sort_by_key(|(_, to)| to.to_string());
    assert_eq!(ends, wanted, "{}", brief(&picture));
}

/// A cylinder drawn as the ellipse of its lid and an open line around its
/// body, as a page may draw it, is one shape with its text.
#[test]
fn a_cylinder_of_a_lid_and_an_open_line_about_its_body_is_one_shape() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120">
<rect x="20" y="30" width="100" height="40" fill="#DDEBF7" stroke="#000"/>
<text x="40" y="55" font-size="12">取込</text>
<path d="M200,30L200,80C200,86 218,90 240,90C262,90 280,86 280,80L280,30" fill="none" stroke="#000"/>
<ellipse cx="240" cy="30" rx="40" ry="8" fill="none" stroke="#000"/>
<text x="215" y="62" font-size="12">在庫DB</text>
<path d="M120,50L200,50" fill="none" stroke="#595959"/>
</svg>"##;
    let picture = arp4_cli::picture::of_svg(svg.as_bytes()).unwrap();
    let shapes = picture["shapes"].as_array().unwrap();
    assert_eq!(shapes.len(), 2, "{}", brief(&picture));
    let can = shapes
        .iter()
        .find(|shape| shape["geometry"] == "can")
        .unwrap_or_else(|| panic!("{}", brief(&picture)));
    assert_eq!(can["text"], "在庫DB");
    let connectors = picture["connectors"].as_array().unwrap();
    assert_eq!(connectors.len(), 1, "{}", brief(&picture));
    assert!(
        connectors[0]["from"].is_string() && connectors[0]["to"].is_string(),
        "{}",
        brief(&picture)
    );
}

/// What Office drew, as `support/pictures/office.ps1` had PowerPoint and
/// Excel draw it.
fn office(name: &str) -> Value {
    let all: Value =
        serde_json::from_slice(&std::fs::read(folder().join("office.json")).unwrap()).unwrap();
    all[name].clone()
}

/// The metafile PowerPoint writes of a slide draws the lines between its
/// shapes as thin filled outlines, their arrowheads as polygons, a
/// cylinder as its body and its lid and the slide's ground as a box: read
/// from the records, they are the slide's shapes and connectors, the text
/// as PowerPoint wrote it.
#[test]
fn a_slide_powerpoint_wrote_as_a_metafile_is_read_from_its_records() {
    let emf = std::fs::read(folder().join("office-flow.emf")).unwrap();
    let picture = arp4_cli::picture::of_emf(&emf, [2667, 1500]).unwrap();
    assert_eq!(picture["basis"], "records");
    assert_recorded(&picture);
    assert_shown(&picture, &office("flow"), &|a, b| a == b, false);
}

/// The pictures Office drew, read with Windows OCR: a slide exported as a
/// picture, and the charts Excel drew of columns, of lines, of bars lying
/// along and of columns stacked, whose values are those of the cells they
/// were drawn from. And a screen Windows drew of its own controls
/// (`support/pictures/screen.ps1`): fields, a list, boxes sunk into the
/// screen and buttons.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_ocr_reads_what_office_drew() {
    with_models();
    let counts = std::cell::Cell::new((0, 0));
    for name in ["flow", "columns", "lines", "bars", "stacked", "screen"] {
        // The screen is one Windows drew of its own controls.
        let file = match name {
            "screen" => "windows-screen.png".to_owned(),
            name => format!("office-{name}.png"),
        };
        let bytes = std::fs::read(folder().join(file)).unwrap();
        let (ocr, picture) = arp4_cli::ocr::read("image-001.png", &bytes);
        assert_eq!(ocr["status"], "available", "{name}: {ocr}");
        let picture = picture.unwrap();
        println!("{name}: {}", brief(&picture));
        assert_recorded(&picture);
        assert_shown(
            &picture,
            &office(name),
            &|read, drawn| {
                let (all, same) = counts.get();
                counts.set((all + 1, same + usize::from(alike(read, drawn))));
                true
            },
            true,
        );
    }
    let (texts, read_alike) = counts.get();
    println!("texts read as drawn: {read_alike} of {texts}");
    assert!(
        3 * read_alike >= 2 * texts,
        "{read_alike} of {texts} texts read as drawn"
    );
}

/// The letters of `drawn` that `read` has, wherever they stand (a picture
/// is read in another order than it was drawn): how many, of how many.
fn letters_read(read: &str, drawn: &str) -> (usize, usize) {
    let mut left: std::collections::BTreeMap<char, usize> = std::collections::BTreeMap::new();
    for c in read.chars().filter(|c| !c.is_whitespace()) {
        *left.entry(c).or_default() += 1;
    }
    let (mut found, mut all) = (0, 0);
    for c in drawn.chars().filter(|c| !c.is_whitespace()) {
        all += 1;
        if let Some(count) = left.get_mut(&c).filter(|count| **count > 0) {
            *count -= 1;
            found += 1;
        }
    }
    (found, all)
}

/// Every string a JSON value holds.
fn strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, out)),
        Value::Object(map) => map.values().for_each(|item| strings(item, out)),
        _ => {}
    }
}

/// The models kept in the source are those its record names: the files
/// it tells the origin and the licence of.
#[test]
fn the_models_kept_are_those_their_record_names() {
    let kept = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third-party/ppocr");
    let record = std::fs::read_to_string(kept.join("README.md")).unwrap();
    let mut models = 0;
    for entry in std::fs::read_dir(&kept).unwrap() {
        let path = entry.unwrap().path();
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        // Nothing to run them with is kept: this program runs them.
        assert!(
            !file.ends_with(".dll") && !file.ends_with(".so") && !file.ends_with(".dylib"),
            "{file} is a library"
        );
        if file.ends_with(".onnx") {
            use sha2::Digest;
            let digest = sha2::Sha256::digest(std::fs::read(&path).unwrap());
            let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
            assert!(
                record.contains(&format!("{hex}  {file}")),
                "{file} is {hex}"
            );
            models += 1;
        }
    }
    assert_eq!(models, 2);
}

/// Has the PP-OCRv6 models read from where the source keeps them: an
/// executable finds them in the folder `ocr` beside it.
fn with_models() {
    static NAMED: std::sync::Once = std::sync::Once::new();
    NAMED.call_once(|| {
        let kept = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third-party/ppocr");
        // Before the models are first loaded, which reads it once.
        unsafe { std::env::set_var("ARP4_OCR_DIR", kept) };
    });
}

/// How much of the text drawn in the pictures is read: the letters of each
/// picture's words found in the text read, by the engine of Windows
/// alone, by the PP-OCRv6 models alone and by both. The pictures drawn
/// here know their words; those Office and Windows drew, the texts they
/// were given.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_ocr_reads_most_letters_of_the_pictures() {
    with_models();
    let mut drawn: Vec<(String, String)> = vec![];
    for name in PICTURES {
        let words: Vec<String> = recorded(name)["words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|word| word["text"].as_str().unwrap().to_owned())
            .collect();
        if !words.is_empty() {
            drawn.push((format!("{name}.png"), words.concat()));
        }
    }
    let labels = |file: &str| -> Value {
        serde_json::from_slice(&std::fs::read(folder().join(file)).unwrap()).unwrap()
    };
    let office = labels("office-labels.json");
    let mut flow = vec![];
    strings(&office["shapes"], &mut flow);
    drawn.push(("office-flow.png".into(), flow.concat()));
    // The title is on the window's bar, which the picture leaves out.
    let mut on_screen = labels("screen-labels.json");
    on_screen.as_object_mut().unwrap().remove("title");
    let mut screen = vec![];
    strings(&on_screen, &mut screen);
    drawn.push(("windows-screen.png".into(), screen.concat()));
    use arp4_cli::ocr::Engine;
    let mut read_by = vec![];
    for engine in [Engine::Windows, Engine::Ppocr, Engine::Auto] {
        let (mut found, mut all) = (0, 0);
        let started = std::time::Instant::now();
        for (file, text) in &drawn {
            let bytes = std::fs::read(folder().join(file)).unwrap();
            let (ocr, _) = arp4_cli::ocr::read_in(file, &bytes, &Default::default(), engine);
            let (read, of) = letters_read(ocr["text"].as_str().unwrap_or(""), text);
            println!("{engine:?} {file}: {read} of {of} letters");
            found += read;
            all += of;
        }
        println!(
            "{engine:?}: {found} of {all} letters read in {} ms",
            started.elapsed().as_millis()
        );
        read_by.push((found, all));
    }
    let [windows, models, both] = read_by[..] else {
        unreachable!()
    };
    assert!(100 * windows.0 >= 90 * windows.1, "{windows:?} by Windows");
    assert!(100 * models.0 >= 97 * models.1, "{models:?} by the models");
    assert!(100 * both.0 >= 97 * both.1, "{both:?} by both");
}

/// A 32-bit bitmap file of opaque BGRA pixels.
fn bitmap(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
    let mut file = b"BM".to_vec();
    file.extend(((54 + pixels.len()) as u32).to_le_bytes());
    file.extend([0; 4]);
    file.extend(54u32.to_le_bytes());
    file.extend(40u32.to_le_bytes());
    file.extend((width as i32).to_le_bytes());
    // A negative height: the rows from the top down.
    file.extend((-(height as i32)).to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(32u16.to_le_bytes());
    file.extend([0; 24]);
    file.extend_from_slice(pixels);
    file
}

/// A picture that lies on its side or stands on its head, as a page
/// scanned so does, is read as the picture upright is, and what is found in
/// it is told where it stands in the picture given.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_ocr_reads_a_picture_scanned_on_its_side() {
    with_models();
    let bytes = std::fs::read(folder().join("paragraph.png")).unwrap();
    let (width, height, pixels) = png(&bytes);
    let (upright, _) = arp4_cli::ocr::read("paragraph.png", &bytes);
    let text = upright["text"].as_str().unwrap().to_owned();
    assert!(text.chars().count() > 40, "{text}");
    assert!(
        !upright["reason"]
            .as_str()
            .unwrap()
            .contains("stood upright"),
        "{upright}"
    );
    for quarters in 1..4 {
        // Turned `quarters` quarter turns anticlockwise: as many clockwise
        // stand it upright.
        let (to_width, to_height) = if quarters % 2 == 0 {
            (width, height)
        } else {
            (height, width)
        };
        let mut turned = vec![0u8; pixels.len()];
        for y in 0..to_height {
            for x in 0..to_width {
                let (from_x, from_y) = match quarters {
                    1 => (width - 1 - y, x),
                    2 => (width - 1 - x, height - 1 - y),
                    _ => (y, height - 1 - x),
                };
                let (to, from) = ((y * to_width + x) * 4, (from_y * width + from_x) * 4);
                turned[to..to + 4].copy_from_slice(&pixels[from..from + 4]);
            }
        }
        let (ocr, _) = arp4_cli::ocr::read("turned.bmp", &bitmap(to_width, to_height, &turned));
        let reason = ocr["reason"].as_str().unwrap();
        assert!(
            reason.contains(&format!("stood upright by {quarters} quarter turn")),
            "{quarters}: {reason}"
        );
        let (read, of) = letters_read(ocr["text"].as_str().unwrap(), &text);
        assert!(20 * read >= 19 * of, "{quarters}: {read} of {of} letters");
        assert_eq!(
            ocr["layout"]["size"],
            serde_json::json!([to_width, to_height]),
            "{quarters}"
        );
    }
}

/// A page of text with a picture of a table pasted on it `angle` degrees
/// off level (clockwise), between two copies of a paragraph: the pixels
/// of the page, its width and height.
fn page_with_table(angle: f64) -> (usize, usize, Vec<u8>) {
    let text = png(&std::fs::read(folder().join("paragraph.png")).unwrap());
    let table = png(&std::fs::read(folder().join("table.png")).unwrap());
    let width = text.0.max(table.0);
    let height = 2 * text.1 + table.1;
    let mut pixels = vec![255u8; width * height * 4];
    paste(&mut pixels, width, &text, [0, 0], 0.0);
    paste(&mut pixels, width, &table, [0, text.1], angle);
    paste(&mut pixels, width, &text, [0, text.1 + table.1], 0.0);
    (width, height, pixels)
}

/// Pastes a picture (its width, height and pixels) on a page `width`
/// wide with its top left `at`, turned clockwise by `angle` degrees about
/// its middle: each pixel as the one of the picture it turns from shows it,
/// the page showing beyond the picture.
fn paste(
    page: &mut [u8],
    width: usize,
    (picture_width, picture_height, picture): &(usize, usize, Vec<u8>),
    at: [usize; 2],
    angle: f64,
) {
    let (picture_width, picture_height) = (*picture_width, *picture_height);
    let (sin, cos) = angle.to_radians().sin_cos();
    let centre = [picture_width as f64 / 2.0, picture_height as f64 / 2.0];
    for y in 0..picture_height {
        for x in 0..picture_width {
            let (dx, dy) = (x as f64 + 0.5 - centre[0], y as f64 + 0.5 - centre[1]);
            let from = [
                centre[0] + dx * cos + dy * sin - 0.5,
                centre[1] - dx * sin + dy * cos - 0.5,
            ];
            let (x0, y0) = (from[0].floor(), from[1].floor());
            let (fx, fy) = (from[0] - x0, from[1] - y0);
            let target = ((at[1] + y) * width + at[0] + x) * 4;
            for channel in 0..3 {
                let sample = |x: f64, y: f64| -> f64 {
                    if x < 0.0 || y < 0.0 || x >= picture_width as f64 || y >= picture_height as f64
                    {
                        f64::from(page[target + channel])
                    } else {
                        f64::from(picture[(y as usize * picture_width + x as usize) * 4 + channel])
                    }
                };
                let value = sample(x0, y0) * (1.0 - fx) * (1.0 - fy)
                    + sample(x0 + 1.0, y0) * fx * (1.0 - fy)
                    + sample(x0, y0 + 1.0) * (1.0 - fx) * fy
                    + sample(x0 + 1.0, y0 + 1.0) * fx * fy;
                page[target + channel] = value.round() as u8;
            }
        }
    }
}

/// A table pasted slanted on a page whose text is level is read as the
/// same table pasted level is: the text over and under it as lines of
/// their own, and the table as its rows and columns, where it is turned
/// level where it stands.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_ocr_reads_a_table_pasted_slanted_on_a_level_page() {
    with_models();
    let read = |angle: f64| {
        let (width, height, pixels) = page_with_table(angle);
        arp4_cli::ocr::read("page.bmp", &bitmap(width, height, &pixels)).0
    };
    // The cells of the table of a reading, a row a line and its cells a
    // tab apart.
    let table = |ocr: &Value| -> String {
        let tables = ocr["layout"]["tables"].as_array().unwrap();
        assert_eq!(tables.len(), 1, "{ocr}");
        let range = tables[0]["range"].as_str().unwrap();
        let (first, last) = range.split_once(':').unwrap();
        let row = |address: &str| {
            address
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .parse::<usize>()
                .unwrap()
        };
        let lines: Vec<&str> = ocr["text"].as_str().unwrap().lines().collect();
        lines[row(first) - 1..row(last)].join("\n")
    };
    let level = read(0.0);
    assert!(
        !level["reason"].as_str().unwrap().contains("drawn slanted"),
        "{level}"
    );
    let level_table = table(&level);
    assert_eq!(level_table.lines().count(), 4, "{level_table}");
    for angle in [2.0, -3.0] {
        let slanted = read(angle);
        let reason = slanted["reason"].as_str().unwrap();
        assert!(
            reason.contains("1 table(s) drawn slanted turned level"),
            "{angle}: {reason}"
        );
        let slanted_table = table(&slanted);
        assert_eq!(
            slanted_table
                .lines()
                .map(|line| line.split('\t').count())
                .collect::<Vec<_>>(),
            level_table
                .lines()
                .map(|line| line.split('\t').count())
                .collect::<Vec<_>>(),
            "{angle}: {slanted_table}"
        );
        let (found, of) = letters_read(&slanted_table, &level_table);
        assert!(
            20 * found >= 19 * of,
            "{angle}: {found} of {of}: {slanted_table}"
        );
        // The text over the table is read before it, and that under it after.
        let text = slanted["text"].as_str().unwrap();
        let (over, under) = (text.find("本書").unwrap(), text.rfind("本書").unwrap());
        let first_cell = text.find(level_table.split('\t').next().unwrap()).unwrap();
        assert!(over < first_cell && first_cell < under, "{angle}: {text}");
    }
}

/// A page of text in two columns over a table is parted into its blocks:
/// each column a block of text of its own, read left then right, and the
/// table under the middle of the page a block read after them, where it is
/// drawn and at the slant it is drawn at.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_ocr_parts_a_page_into_its_columns_and_its_table() {
    with_models();
    let text = png(&std::fs::read(folder().join("paragraph.png")).unwrap());
    let table = png(&std::fs::read(folder().join("table.png")).unwrap());
    // The lines of the paragraph, each the rows and columns of the picture
    // it darkens.
    let dark = |x: usize, y: usize| text.2[(y * text.0 + x) * 4] < 160;
    let mut lines: Vec<(usize, usize, Vec<u8>)> = vec![];
    let mut y = 0;
    while y < text.1 {
        if !(0..text.0).any(|x| dark(x, y)) {
            y += 1;
            continue;
        }
        let first = y;
        while y < text.1 && (0..text.0).any(|x| dark(x, y)) {
            y += 1;
        }
        let inked = |x: usize| (first..y).any(|y| dark(x, y));
        let (from, to) = (
            (0..text.0).find(|x| inked(*x)).unwrap(),
            (0..text.0).rfind(|x| inked(*x)).unwrap() + 1,
        );
        let rows = (first..y)
            .flat_map(|y| text.2[(y * text.0 + from) * 4..(y * text.0 + to) * 4].to_vec())
            .collect();
        lines.push((to - from, y - first, rows));
    }
    assert_eq!(lines.len(), 3);
    // Two columns of nine lines, the right one's in another order, and the
    // table under the middle of the page. A column of a few short lines is
    // not told from a table without rulings: three a side are read as rows
    // across the gutter.
    let (margin, gutter, spacing) = (40, 60, 14);
    let column = lines.iter().map(|line| line.0).max().unwrap();
    let pitch = lines.iter().map(|line| line.1).max().unwrap() + spacing;
    let width = 2 * (margin + column) + gutter;
    let table_top = margin + 9 * pitch + 3 * margin;
    let height = table_top + table.1;
    let parting = (margin + column + gutter / 2) as f64;
    for angle in [0.0, 2.5, -3.5] {
        let mut pixels = vec![255u8; width * height * 4];
        for n in 0..9 {
            let top = margin + n * pitch;
            paste(&mut pixels, width, &lines[n % 3], [margin, top], 0.0);
            let right = margin + column + gutter;
            paste(&mut pixels, width, &lines[(n + 1) % 3], [right, top], 0.0);
        }
        let left = (width - table.0) / 2;
        paste(&mut pixels, width, &table, [left, table_top], angle);
        let ocr = arp4_cli::ocr::read("page.bmp", &bitmap(width, height, &pixels)).0;
        let regions = ocr["layout"]["regions"].as_array().unwrap();
        let boxes = |kind: &str| -> Vec<(usize, [f64; 4], f64)> {
            regions
                .iter()
                .enumerate()
                .filter(|(_, r)| r["kind"] == kind)
                .map(|(at, r)| {
                    let b: Vec<f64> = r["box"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|n| n.as_f64().unwrap())
                        .collect();
                    (at, [b[0], b[1], b[2], b[3]], r["angle"].as_f64().unwrap())
                })
                .collect()
        };
        let tables = boxes("table");
        assert_eq!(tables.len(), 1, "{angle}: {regions:?}");
        let (table_at, [x, y, w, h], turned) = tables[0];
        assert!((turned - angle).abs() <= 0.5, "{angle}: {regions:?}");
        // The rulings of the picture of the table lie about its middle.
        let middle = [
            left as f64 + table.0 as f64 / 2.0,
            (table_top + table.1 / 2) as f64,
        ];
        assert!(
            (x + w / 2.0 - middle[0]).abs() <= 12.0 && (y + h / 2.0 - middle[1]).abs() <= 12.0,
            "{angle}: {regions:?}"
        );
        assert!(
            w > 0.8 * table.0 as f64 && w < table.0 as f64,
            "{angle}: {regions:?}"
        );
        // Each block of text lies in one column, both columns have one, and
        // the left is read before the right, both before the table.
        let texts = boxes("text");
        let lefts: Vec<usize> = texts
            .iter()
            .filter(|(_, b, _)| b[0] + b[2] <= parting)
            .map(|(at, _, _)| *at)
            .collect();
        let rights: Vec<usize> = texts
            .iter()
            .filter(|(_, b, _)| b[0] >= parting)
            .map(|(at, _, _)| *at)
            .collect();
        assert_eq!(
            lefts.len() + rights.len(),
            texts.len(),
            "{angle}: {regions:?}"
        );
        assert!(
            !lefts.is_empty() && !rights.is_empty(),
            "{angle}: {regions:?}"
        );
        assert!(
            lefts.iter().max() < rights.iter().min() && rights.iter().all(|at| *at < table_at),
            "{angle}: {regions:?}"
        );
    }
}

/// A label the engine reads several ways is read the way the document
/// writes it elsewhere: the screen's labels, read with and without the
/// text of a document that names its fields.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_ocr_reads_a_label_the_way_the_document_writes_it() {
    let bytes = std::fs::read(folder().join("windows-screen.png")).unwrap();
    let labels: Value =
        serde_json::from_slice(&std::fs::read(folder().join("screen-labels.json")).unwrap())
            .unwrap();
    // The title is on the window's bar, which the picture leaves out.
    let mut labels = labels;
    labels.as_object_mut().unwrap().remove("title");
    let mut written = vec![];
    strings(&labels, &mut written);
    let drawn = written.concat();
    // By the engine of Windows alone, whose readings of a label differ.
    let engine = arp4_cli::ocr::Engine::Windows;
    let alone = arp4_cli::ocr::read_in("image-001.png", &bytes, &Default::default(), engine).0;
    let known = arp4_cli::ocr::read_in(
        "image-001.png",
        &bytes,
        &arp4_cli::ocr::Known::of(written.join("\n"), &[]),
        engine,
    )
    .0;
    let (alone, known) = (
        letters_read(alone["text"].as_str().unwrap(), &drawn).0,
        letters_read(known["text"].as_str().unwrap(), &drawn).0,
    );
    println!(
        "letters read: {alone} alone, {known} with the document, of {}",
        drawn.chars().count()
    );
    assert!(known > alone, "{known} with the document, {alone} alone");
}

/// A metafile read as a document's picture is: Windows draws it for the
/// words to be read, and its shapes are those of its records, measured in
/// the pixels drawn. The words read stand in the shapes recorded.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_metafile_is_read_from_its_records_where_windows_draws_it() {
    with_models();
    let bytes = std::fs::read(folder().join("drawn.emf")).unwrap();
    let (ocr, picture) = arp4_cli::ocr::read("image-001.emf", &bytes);
    assert_eq!(ocr["status"], "available", "{ocr}");
    let picture = picture.unwrap();
    println!("{}", brief(&picture));
    assert_eq!(picture["basis"], "records");
    assert_recorded(&picture);
    assert_eq!(picture["size"], ocr["layout"]["size"]);
    assert_shown(
        &picture,
        &recorded("drawn")["expected"],
        &|a, b| a == b,
        false,
    );
    let boxes: Vec<Vec<f64>> = picture["shapes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|shape| serde_json::from_value(shape["box"].clone()).unwrap())
        .collect();
    let within = ocr["layout"]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|cell| {
            let b: Vec<f64> = serde_json::from_value(cell["box"].clone()).unwrap();
            let (x, y) = (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
            boxes
                .iter()
                .any(|s| x >= s[0] && x <= s[0] + s[2] && y >= s[1] && y <= s[1] + s[3])
        })
        .count();
    assert!(
        within >= 3,
        "{within} of the words read stand in shapes: {ocr}"
    );
}

#[test]
fn words_in_a_colour_struck_through_underlined_or_marked_are_told() {
    check("review");
}

#[test]
fn boxes_to_tick_are_read_with_their_words() {
    check("checklist");
}

#[test]
fn a_ruled_table_text_nothing_and_a_photograph_are_told_apart() {
    for name in ["table", "paragraph", "blank", "photo"] {
        let picture = check(name);
        assert!(
            picture.get("shapes").is_none(),
            "{name}: {}",
            brief(&picture)
        );
    }
}

#[test]
fn the_bars_of_a_chart_are_read_against_its_axis() {
    check("bars");
}

#[test]
fn the_lines_of_a_chart_are_read_at_each_category() {
    check("trend");
}

#[test]
fn the_fields_and_buttons_of_a_screen_are_read_with_their_names() {
    check("form");
}

/// The pictures read with Windows OCR. What each shows is found whatever
/// the engine makes of the words: it misreads letters and misses small
/// labels, so the texts are counted, not each required, while the shapes,
/// what stands in what, the lines and their arrowheads are as drawn.
#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_ocr_reads_what_pictures_show() {
    with_models();
    let mut failed = vec![];
    let (mut texts, mut read_alike) = (0, 0);
    for name in PICTURES {
        let bytes = std::fs::read(folder().join(format!("{name}.png"))).unwrap();
        let (ocr, picture) = arp4_cli::ocr::read(&format!("{name}.png"), &bytes);
        assert_eq!(ocr["status"], "available", "{name}: {ocr}");
        let picture = picture.unwrap();
        println!("{name}: {}", brief(&picture));
        assert_recorded(&picture);
        let expected = &recorded(name)["expected"];
        let counts = std::cell::Cell::new((0, 0));
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_shown(
                &picture,
                expected,
                &|read, drawn| {
                    let (all, same) = counts.get();
                    counts.set((all + 1, same + usize::from(alike(read, drawn))));
                    true
                },
                true,
            );
        }));
        if checked.is_err() {
            failed.push(name);
        }
        texts += counts.get().0;
        read_alike += counts.get().1;
    }
    println!("texts read as drawn: {read_alike} of {texts}");
    assert!(
        failed.is_empty(),
        "pictures read otherwise than drawn: {failed:?}"
    );
    assert!(
        4 * read_alike >= 3 * texts,
        "{read_alike} of {texts} texts read as drawn"
    );
}
