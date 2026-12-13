use crate::support::document_fixture;
use arp4_cli::{
    document_source::{Edits, Source},
    documents::Store,
};
use lopdf::{
    Document, Object, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/document-roundtrip/fixtures")
        .join(name)
}

fn illustrated_word(path: &Path, image: &[u8]) {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
    for (name, content) in [
        ("_rels/.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.as_slice()),
        ("word/document.xml", br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:fldSimple w:instr="PAGE"><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p><w:sectPr><w:pgSz w:w="11906"/></w:sectPr></w:body></w:document>"#.as_slice()),
        ("word/media/image1.png", image),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn word_import_records_image_field_and_print_settings() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let path = root.join("docs/illustrated.docx");
    illustrated_word(&path, b"unreadable image");
    let imported = store.import(Path::new("illustrated.docx")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    assert_eq!(extraction["field_codes"][0]["instruction"], "PAGE");
    assert_eq!(extraction["print_settings"][0]["component"], "sectPr");
    assert_eq!(extraction["assets"][0]["path"], "image-001.png");
    assert_eq!(extraction["assets"][0]["ocr"]["status"], "unavailable");
    assert!(proposal.join("assets/image-001.png").is_file());
}

#[test]
fn word_picture_takes_an_image_region_without_a_sheet() {
    use arp4_cli::document_structure::{self as structure, StructureCommand};
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    illustrated_word(&root.join("docs/illustrated.docx"), b"unreadable image");
    let imported = store.import(Path::new("illustrated.docx")).unwrap();
    let extraction = Path::new(imported["proposal"].as_str().unwrap()).join("extraction.json");
    let interpretation = root.join("interpretations/illustrated.yml");
    structure::execute(
        &root,
        StructureCommand::Init {
            extraction: extraction.clone(),
            out: interpretation.clone(),
        },
    )
    .unwrap();
    // A PNG converted from the picture, for a viewer that cannot open the original format.
    fs::create_dir_all(root.join("evidence")).unwrap();
    fs::write(
        root.join("evidence/picture.png"),
        include_bytes!("support/excel_corpus/assets/label.png"),
    )
    .unwrap();
    let region = |element: &str, range: Option<&str>| {
        structure::execute(
            &root,
            StructureCommand::Region {
                extraction: extraction.clone(),
                structure: interpretation.clone(),
                element: element.into(),
                id: Some("picture".into()),
                image: "evidence/picture.png".into(),
                range: range.map(Into::into),
                bbox: vec![0.0, 0.0, 1.0, 1.0],
            },
        )
    };
    let before = fs::read(&interpretation).unwrap();
    // The picture is on no sheet, so it has no range; the text of a page always has one.
    assert!(region("asset-0", Some("A1")).is_err());
    assert!(region("sheet-1", None).is_err());
    assert_eq!(fs::read(&interpretation).unwrap(), before);

    region("asset-0", None).unwrap();
    let value = arp4_cli::data::read(&interpretation, None).unwrap();
    let registered = &value["regions"][0];
    assert_eq!(registered["id"], "picture");
    assert!(registered.get("sheet").is_none() && registered.get("range").is_none());
    let visual = value["visuals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "asset-0")
        .unwrap();
    assert_eq!(visual["evidence"], json!(["picture"]));
    let read = structure::execute(
        &root,
        StructureCommand::Read {
            extraction: extraction.clone(),
            structure: interpretation.clone(),
            sheet: vec![],
            range: None,
            whole: true,
        },
    )
    .unwrap();
    assert!(
        read["image_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|image| image["id"] == "region-picture")
    );
}

#[test]
fn word_picture_region_is_carried_while_the_picture_is_unchanged() {
    use arp4_cli::document_structure::{self as structure, StructureCommand};
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let write_word = |path: &Path, text: &str| {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        let document = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
        );
        for (name, content) in [
            ("_rels/.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.as_slice()),
            ("word/document.xml", document.as_bytes()),
            ("word/media/image1.png", b"unreadable image".as_slice()),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap();
    };
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let original = root.join("docs/pictured.docx");
    write_word(&original, "first");
    let id = store.import(Path::new("pictured.docx")).unwrap()["document_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "fixture import").unwrap();
    store.record(&id, "test", "fixture", &prompt).unwrap();
    store.adopt(&id).unwrap();
    let extraction = store.document(&id).unwrap().join("extraction.json");
    let interpretation = root.join("interpretations/pictured.yml");
    structure::execute(
        &root,
        StructureCommand::Init {
            extraction: extraction.clone(),
            out: interpretation.clone(),
        },
    )
    .unwrap();
    fs::create_dir_all(root.join("evidence")).unwrap();
    fs::write(
        root.join("evidence/picture.png"),
        include_bytes!("support/excel_corpus/assets/label.png"),
    )
    .unwrap();
    structure::execute(
        &root,
        StructureCommand::Region {
            extraction: extraction.clone(),
            structure: interpretation.clone(),
            element: "asset-0".into(),
            id: Some("picture".into()),
            image: "evidence/picture.png".into(),
            range: None,
            bbox: vec![0.0, 0.0, 1.0, 1.0],
        },
    )
    .unwrap();
    let saved = arp4_cli::data::read(&interpretation, None).unwrap();
    store.save_structure(&id, &saved, false).unwrap();

    // The text changes and the picture stays, so its image still shows it.
    write_word(&original, "second");
    let imported = store.import(Path::new("pictured.docx")).unwrap();
    let proposal = PathBuf::from(imported["proposal"].as_str().unwrap());
    let inspected = store.inspect(&proposal, false).unwrap();
    let (carried, _) = store
        .interpretation(&inspected)
        .unwrap()
        .map(|(s, r)| (s.to_value(), r))
        .unwrap();
    let region = &carried["regions"][0];
    assert_eq!(region["id"], "picture", "{carried}");
    assert_ne!(region["source_sha256"], saved["source"]["sha256"]);
    assert_eq!(region["source_sha256"], carried["source"]["sha256"]);
    let visual = carried["visuals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == "asset-0")
        .unwrap();
    assert_eq!(visual["evidence"], json!(["picture"]));
}

#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_word_import_ocr_reads_embedded_image() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let path = root.join("docs/illustrated.docx");
    illustrated_word(
        &path,
        include_bytes!("support/excel_corpus/assets/label.png"),
    );
    let imported = store.import(Path::new("illustrated.docx")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    assert_eq!(extraction["assets"][0]["ocr"]["status"], "available");
    assert!(
        extraction["assets"][0]["ocr"]["text"]
            .as_str()
            .unwrap()
            .contains("PUMP-03")
    );
}

/// Pages that only draw images, each page drawing the image XObjects named
/// in its list; `images` are the image streams.
fn image_pdf(path: &Path, images: Vec<Stream>, pages: &[&[usize]]) {
    let mut doc = Document::with_version("1.5");
    let tree = doc.new_object_id();
    let images: Vec<_> = images.into_iter().map(|i| doc.add_object(i)).collect();
    let mut kids = vec![];
    for drawn in pages {
        let mut xobjects = lopdf::Dictionary::new();
        let mut operations = vec![];
        for &i in *drawn {
            let name = format!("Im{i}");
            xobjects.set(name.as_bytes(), images[i]);
            operations.push(Operation::new("q", vec![]));
            operations.push(Operation::new(
                "cm",
                vec![
                    612.into(),
                    0.into(),
                    0.into(),
                    792.into(),
                    0.into(),
                    0.into(),
                ],
            ));
            operations.push(Operation::new("Do", vec![Object::Name(name.into_bytes())]));
            operations.push(Operation::new("Q", vec![]));
        }
        let content = doc.add_object(Stream::new(
            dictionary! {},
            Content { operations }.encode().unwrap(),
        ));
        kids.push(Object::Reference(doc.add_object(dictionary! {
            "Type"=>"Page","Parent"=>tree,"Contents"=>content,
            "Resources"=>dictionary! {"XObject"=>xobjects},
            "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],
        })));
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>kids,"Count"=>count}),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>tree});
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn pdf_images_are_imported_as_assets_of_their_pages_and_read_as_visuals() {
    use arp4_cli::document_structure::{self as structure, StructureCommand};
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let gray = Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>2,"Height"=>2,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        vec![0, 255, 255, 0],
    );
    let jbig2 = Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>1,"Height"=>1,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>1,"Filter"=>"JBIG2Decode"},
        b"jbig2".to_vec(),
    );
    // A scanned page and a page drawing it again beside a damaged JBIG2 image.
    image_pdf(
        &root.join("docs/scanned.pdf"),
        vec![gray, jbig2],
        &[&[0], &[0, 1]],
    );
    let imported = store.import(Path::new("scanned.pdf")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    let assets = extraction["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 1, "{assets:?}");
    assert_eq!(assets[0]["path"], "image-001.png");
    assert_eq!(assets[0]["pages"], json!([1, 2]));
    assert!(
        assets[0]["ocr"]["reason"]
            .as_str()
            .is_some_and(|r| !r.is_empty())
    );
    let png = fs::read(proposal.join("assets/image-001.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    let note = extraction["findings"][0]["message"].as_str().unwrap();
    assert!(note.contains("2ページ（JBIG2の画像を読めない"), "{note}");
    // The page has no text; its image is a visual the structure has to read.
    assert!(extraction.sheets[0].cells.is_empty());
    let interpretation = root.join("interpretations/scanned.yml");
    structure::execute(
        &root,
        StructureCommand::Init {
            extraction: proposal.join("extraction.json"),
            out: interpretation.clone(),
        },
    )
    .unwrap();
    let structure = arp4_cli::data::read(&interpretation, None).unwrap();
    let visual = &structure["visuals"][0];
    assert_eq!(visual["id"], "asset-0", "{structure}");
    assert_eq!(visual["kind"], "image");
    assert_eq!(visual["sources"], json!(["/assets/0"]));
    assert_eq!(visual["ocr"], assets[0]["ocr"]);
}

#[test]
fn pdf_figures_are_imported_as_svg_assets_unless_the_configuration_leaves_them_out() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    // Two boxes joined by a curve with a label, three bars that make a band
    // more than 20 times longer than it is high, and a line of text.
    single_page_pdf(
        &root.join("docs/drawn.pdf"),
        helvetica("Helvetica"),
        b"0.2 0.4 0.8 rg 100 600 80 40 re f 300 600 80 40 re f \
0 0 0 RG 1 w 180 620 m 220 660 260 580 300 620 c S \
BT /F1 10 Tf 110 615 Td (Start) Tj ET \
0.5 g 100 300 400 5 re f 100 306 400 5 re f 100 312 400 5 re f \
BT /F1 10 Tf 100 200 Td (Body) Tj ET",
    );
    let assets = |imported: &serde_json::Value| {
        let proposal = Path::new(imported["proposal"].as_str().unwrap()).to_owned();
        let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
        (
            proposal,
            extraction["assets"].as_array().unwrap().clone(),
            extraction["findings"][0]["message"]
                .as_str()
                .unwrap()
                .to_owned(),
        )
    };
    let (proposal, saved, note) = assets(&store.import(Path::new("drawn.pdf")).unwrap());
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0]["path"], "figure-001.svg");
    assert_eq!(saved[0]["pages"], json!([1]));
    assert_eq!(saved[0]["ocr"]["status"], "available");
    assert_eq!(saved[0]["ocr"]["text"], "Start");
    let svg = fs::read_to_string(proposal.join("assets/figure-001.svg")).unwrap();
    // Where the figure lies on the page, from its top left: the boxes and
    // the points that bend the curve.
    assert!(
        svg.contains(r#"viewBox="99.00 130.50 282.00 83.00""#),
        "{svg}"
    );
    assert_eq!(svg.matches("<path ").count(), 3, "{svg}");
    assert!(
        svg.contains(">Start</tspan>") && !svg.contains("Body"),
        "{svg}"
    );
    assert!(
        note.contains("飾りとみなしてassetsに保存していません: 1ページ（1件）"),
        "{note}"
    );
    // The configuration says how slender a figure may be.
    crate::support::configure(&root, "assets", json!({"max_aspect_ratio": null}));
    let (_, saved, note) = assets(
        &store
            .import_with_force(Path::new("drawn.pdf"), true)
            .unwrap(),
    );
    let paths: Vec<_> = saved.iter().map(|a| a["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["figure-001.svg", "figure-002.svg"]);
    assert!(
        !note.contains("飾りとみなしてassetsに保存していません"),
        "{note}"
    );
    crate::support::configure(&root, "assets", json!({"max_aspect_ratio": 0.5}));
    let error = store
        .import_with_force(Path::new("drawn.pdf"), true)
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("max_aspect_ratio"),
        "{error:#}"
    );
}

#[test]
fn a_pdf_view_draws_each_image_where_its_pages_draw_it_under_invisible_text() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let gray = Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>2,"Height"=>2,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        vec![0, 255, 255, 0],
    );
    let path = root.join("docs/scanned.pdf");
    image_pdf(&path, vec![gray], &[&[0], &[0]]);
    // The first page carries its OCR text, drawn invisibly over the image.
    let mut doc = Document::load(&path).unwrap();
    let font =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
    let first = doc.get_pages()[&1];
    let page = doc.get_dictionary_mut(first).unwrap();
    page.get_mut(b"Resources")
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Font", dictionary! {"F1"=>font});
    let contents = page.get(b"Contents").unwrap().as_reference().unwrap();
    let stream = doc
        .get_object_mut(contents)
        .unwrap()
        .as_stream_mut()
        .unwrap();
    let mut content = stream.content.clone();
    content.extend(b" BT 3 Tr /F1 12 Tf 72 700 Td (PUMP-03) Tj ET");
    stream.set_content(content);
    doc.save(&path).unwrap();
    store.import(Path::new("scanned.pdf")).unwrap();
    let reply = store
        .view("scanned.pdf", true, arp4_cli::documents::ViewFormat::Html)
        .unwrap();
    let html = fs::read_to_string(root.join(reply["view"].as_str().unwrap())).unwrap();
    // One copy of the image, used where each page draws it across the page.
    assert_eq!(
        html.matches(r#"<image id="pdf-image-001" href="data:image/png;base64,"#)
            .count(),
        1
    );
    assert_eq!(
        html.matches(r##"<use href="#pdf-image-001" transform="matrix(612.0000 0.0000 0.0000 792.0000 0.0000 0.0000)"/>"##).count(),
        2,
        "{html}"
    );
    // The OCR text is kept where it is, but not drawn over the image.
    assert!(html.contains("fill-opacity:0;"), "{html}");
    assert!(html.contains(">PUMP-03</text>"), "{html}");
}

#[test]
#[ignore = "requires Windows with Japanese OCR language data"]
fn native_pdf_import_ocr_reads_a_page_drawn_from_an_image() {
    // The label's PNG data, unfiltered by its PNG predictor, without alpha.
    let png = include_bytes!("support/excel_corpus/assets/label.png");
    let (mut at, mut idat) = (8, vec![]);
    let (width, height) = (
        u32::from_be_bytes(png[16..20].try_into().unwrap()),
        u32::from_be_bytes(png[20..24].try_into().unwrap()),
    );
    assert_eq!(&png[24..26], [8, 6], "8-bit RGBA");
    while at < png.len() {
        let length = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        if &png[at + 4..at + 8] == b"IDAT" {
            idat.extend_from_slice(&png[at + 8..at + 8 + length]);
        }
        at += 12 + length;
    }
    let rgba = Stream::new(
        dictionary! {"Filter"=>"FlateDecode","DecodeParms"=>dictionary! {
        "Predictor"=>15,"Colors"=>4,"BitsPerComponent"=>8,"Columns"=>i64::from(width)}},
        idat,
    )
    .decompressed_content()
    .unwrap();
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[r, g, b, _]| [*r, *g, *b])
        .collect();
    let mut image = Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>i64::from(width),
        "Height"=>i64::from(height),"ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8},
        rgb,
    );
    image.compress().unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    image_pdf(&root.join("docs/label.pdf"), vec![image], &[&[0]]);
    let imported = store.import(Path::new("label.pdf")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    assert_eq!(extraction["assets"][0]["ocr"]["status"], "available");
    let text = extraction["assets"][0]["ocr"]["text"].as_str().unwrap();
    assert!(text.contains("PUMP-03"), "{text}");
    assert!(text.contains("LABEL-ONLY-319"), "{text}");
}

#[test]
fn text_operations_and_nonstring_edits_are_rejected_during_check() {
    use arp4_cli::data;
    for extension in ["docx", "pptx", "pdf"] {
        let temp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(temp.path()).unwrap();
        let name = format!("order.{extension}");
        let store = Store::init(&root, "docs").unwrap();
        fs::copy(fixture(&name), root.join("docs").join(&name)).unwrap();
        let result = store.import(Path::new(&name)).unwrap();
        let proposal = Path::new(result["proposal"].as_str().unwrap());
        let mappings_path = proposal.join("mappings.yml");
        let mut mappings = data::read(&mappings_path, None).unwrap();
        let sheet = match extension {
            "docx" => "document",
            "pptx" => "slide-1",
            _ => "page-1",
        };
        // Word and PowerPoint take row operations (paragraphs and table rows)
        // but no columns.
        let kind = if extension == "pdf" {
            "insert_rows"
        } else {
            "insert_columns"
        };
        mappings["operations"] =
            json!([{"id":"insert-1","kind":kind,"sheet":sheet,"at":1,"count":1,"reason":"test"}]);
        data::write(&mappings_path, &mappings).unwrap();
        assert!(
            store
                .inspect(proposal, false)
                .err()
                .unwrap()
                .to_string()
                .contains("row operations apply to Excel, Word, PowerPoint and HTML documents")
        );
        mappings["operations"] = json!([]);
        data::write(&mappings_path, &mappings).unwrap();
        let page = proposal.join(format!("content/{sheet}.yml"));
        let mut content = document_fixture::read(&page, None).unwrap();
        content["blocks"]["table-1"]["rows"]["r1"]["A"] = json!(null);
        document_fixture::write(&page, &content).unwrap();
        assert!(
            store
                .inspect(proposal, false)
                .err()
                .unwrap()
                .to_string()
                .contains("text replacement must be a string")
        );
    }
}

#[test]
fn pdf_rejects_unencodable_text_and_line_breaks_before_output() {
    let source = Source::open(&fixture("order.pdf")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("result.pdf");
    for text in ["日本語", "line\nbreak", "tab\there"] {
        let change = json!({"sheet":"page-1","cell":"A1","before":"Synthetic order","after":text});
        assert!(
            source
                .patch(
                    &output,
                    &Edits {
                        operations: &[],
                        changes: &[change],
                        formulas: &[],
                        fonts: &[],
                        assets: &BTreeMap::new()
                    }
                )
                .is_err()
        );
        assert!(!output.exists());
    }
}

/// A PDF whose page tree gives its page a Helvetica font, drawing `text`
/// after a Q without its q.
fn inherited_font_pdf(text: &str) -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let content = format!("Q BT /F1 12 Tf 72 700 Td ({text}) Tj ET");
    let contents = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let page = doc.add_object(
        dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>contents,
        "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]},
    );
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1,
        "Resources"=>dictionary! {"Font"=>dictionary! {"F1"=>dictionary! {
            "Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"}}}}),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", catalog);
    let mut bytes = vec![];
    doc.save_to(&mut bytes).unwrap();
    bytes
}

#[test]
fn damaged_and_permission_only_pdfs_are_read_as_pdf_readers_read_them() {
    let temp = tempfile::tempdir().unwrap();
    let text_of = |name: &str, bytes: &[u8]| {
        let path = temp.path().join(name);
        fs::write(&path, bytes).unwrap();
        let source = Source::open(&path).unwrap();
        let cells: Vec<String> = source.sheets()[0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["value"].as_str().unwrap_or_default().to_owned())
            .collect();
        (cells, source.note())
    };
    // Fonts inherited from the page tree, after a stray Q.
    let pdf = inherited_font_pdf("inherited");
    let (cells, note) = text_of("whole.pdf", &pdf);
    assert_eq!(cells, ["inherited"]);
    assert!(!note.contains("たどれないため"), "{note}");
    // A table that is not where startxref says, with bytes before the
    // header that the offsets count.
    let at = pdf.windows(9).rposition(|w| w == b"startxref").unwrap();
    let mut moved = b"MIME-Version: 1.0\r\n\r\n".to_vec();
    moved.extend(&pdf[..at]);
    moved.extend(b"startxref\n17\n%%EOF\n");
    let (cells, note) = text_of("moved.pdf", &moved);
    assert_eq!(cells, ["inherited"]);
    assert!(
        note.contains("たどれないため、ファイルを先頭から読んで"),
        "{note}"
    );
    // Encrypted against editing only, its encryption dictionary written in
    // the trailer (as MuPDF writes it): it opens without a password.
    let (cells, _) = text_of(
        "restricted.pdf",
        include_bytes!("support/pdf/owner-only-trailer-encrypt.pdf"),
    );
    assert!(cells.iter().any(|c| c.contains("ENCTXT")), "{cells:?}");
}

#[test]
fn pdf_annotation_images_and_transparent_images_are_imported() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let mut doc = Document::with_version("1.5");
    let alpha = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>2,"Height"=>1,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        vec![255, 0],
    ));
    // Black everywhere, shown only where its soft mask is.
    let transparent = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>2,"Height"=>1,
        "ColorSpace"=>"DeviceRGB","BitsPerComponent"=>8,"SMask"=>alpha},
        vec![0; 6],
    ));
    let stamp_image = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>1,"Height"=>1,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        vec![9],
    ));
    let appearance = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),1.into(),1.into()],
        "Resources"=>dictionary! {"XObject"=>dictionary! {"Im0"=>stamp_image}}},
        b"/Im0 Do".to_vec(),
    ));
    let pages = doc.new_object_id();
    let contents = doc.add_object(Stream::new(
        dictionary! {},
        b"q 100 0 0 50 0 0 cm /Im0 Do Q".to_vec(),
    ));
    let page = doc.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Contents"=>contents,
        "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()],
        "Resources"=>dictionary! {"XObject"=>dictionary! {"Im0"=>transparent}},
        "Annots"=>vec![Object::Dictionary(dictionary! {"Type"=>"Annot","Subtype"=>"Stamp",
            "Rect"=>vec![300.into(),300.into(),400.into(),400.into()],"AP"=>dictionary! {"N"=>appearance}})]});
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", catalog);
    doc.save(root.join("docs/stamped.pdf")).unwrap();
    let imported = store.import(Path::new("stamped.pdf")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    let assets: Vec<_> = extraction["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["path"].as_str().unwrap().to_owned(), a["pages"].clone()))
        .collect();
    assert_eq!(
        assets,
        [
            ("image-001.png".to_owned(), json!([1])),
            ("image-002.png".to_owned(), json!([1]))
        ]
    );
    // The transparent image keeps its alpha: an RGBA PNG.
    let png = fs::read(proposal.join("assets/image-001.png")).unwrap();
    assert_eq!(png[25], 6);
    // The view draws the stamp where its annotation is.
    let reply = store
        .view("stamped.pdf", true, arp4_cli::documents::ViewFormat::Html)
        .unwrap();
    let html = fs::read_to_string(root.join(reply["view"].as_str().unwrap())).unwrap();
    assert!(
        html.contains(r#"transform="matrix(100.0000 0.0000 0.0000 100.0000 300.0000 392.0000)""#),
        "{html}"
    );
}

#[test]
#[ignore = "requires Windows OCR"]
fn native_pdf_import_ocr_reads_transparent_and_oversized_images() {
    // The label's gray, unfiltered by its PNG predictor.
    let png = include_bytes!("support/excel_corpus/assets/label.png");
    let (mut at, mut idat) = (8, vec![]);
    let (width, height) = (
        u32::from_be_bytes(png[16..20].try_into().unwrap()) as usize,
        u32::from_be_bytes(png[20..24].try_into().unwrap()) as usize,
    );
    while at < png.len() {
        let length = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
        if &png[at + 4..at + 8] == b"IDAT" {
            idat.extend_from_slice(&png[at + 8..at + 8 + length]);
        }
        at += 12 + length;
    }
    let rgba = Stream::new(
        dictionary! {"Filter"=>"FlateDecode","DecodeParms"=>dictionary! {
        "Predictor"=>15,"Colors"=>4,"BitsPerComponent"=>8,"Columns"=>width as i64}},
        idat,
    )
    .decompressed_content()
    .unwrap();
    let gray: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|[r, g, b, a]| {
            let luma = (u32::from(*r) * 299 + u32::from(*g) * 587 + u32::from(*b) * 114) / 1000;
            (255 - (255 - luma) * u32::from(*a) / 255) as u8
        })
        .collect();
    let image = |dict: lopdf::Dictionary, samples: Vec<u8>| {
        let mut stream = Stream::new(dict, samples);
        stream.compress().unwrap();
        stream
    };
    let mut doc_images = vec![];
    // Black samples whose soft mask holds the label: text only in the alpha.
    let alpha: Vec<u8> = gray.iter().map(|g| 255 - g).collect();
    doc_images.push(image(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>width as i64,"Height"=>height as i64,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        alpha,
    ));
    doc_images.push(image(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>width as i64,"Height"=>height as i64,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        vec![0; width * height],
    ));
    // The label at the top of a sheet taller than Windows OCR takes.
    let tall = 10_400;
    let mut sheet = vec![255u8; width * tall];
    sheet[..width * height].copy_from_slice(&gray);
    doc_images.push(image(
        dictionary! {"Type"=>"XObject","Subtype"=>"Image","Width"=>width as i64,"Height"=>tall as i64,
        "ColorSpace"=>"DeviceGray","BitsPerComponent"=>8},
        sheet,
    ));
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let path = root.join("docs/label.pdf");
    image_pdf(&path, doc_images, &[&[1], &[2]]);
    // The black image takes the first as its soft mask.
    let mut doc = Document::load(&path).unwrap();
    let ids: Vec<_> = doc
        .objects
        .iter()
        .filter(|(_, o)| {
            o.as_stream().is_ok_and(|s| {
                s.dict
                    .get(b"Subtype")
                    .and_then(Object::as_name)
                    .is_ok_and(|n| n == b"Image")
            })
        })
        .map(|(id, _)| *id)
        .collect();
    let (mask, black) = (ids[0], ids[1]);
    doc.get_object_mut(black)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set("SMask", mask);
    doc.save(&path).unwrap();
    let imported = store.import(Path::new("label.pdf")).unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    let assets = extraction["assets"].as_array().unwrap();
    assert_eq!(assets.len(), 2, "{assets:?}");
    for asset in assets {
        assert_eq!(asset["ocr"]["status"], "available", "{asset}");
        let text = asset["ocr"]["text"].as_str().unwrap();
        assert!(text.contains("PUMP-03"), "{}: {text}", asset["path"]);
    }
}

fn pdf_with_shared_content(path: &Path) {
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica","Encoding"=>"WinAnsiEncoding"});
    let resources = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let content = Content {
        operations: vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), 12.into()]),
            Operation::new("Td", vec![72.into(), 700.into()]),
            Operation::new("TL", vec![14.into()]),
            Operation::new("Tj", vec![Object::string_literal("same")]),
            Operation::new("q", vec![]),
            Operation::new(
                "TJ",
                vec![Object::Array(vec![
                    Object::string_literal("same"),
                    (-20).into(),
                    Object::string_literal("tail"),
                ])],
            ),
            Operation::new("Q", vec![]),
            Operation::new("'", vec![Object::string_literal("quote")]),
            Operation::new(
                "\"",
                vec![0.into(), 0.into(), Object::string_literal("double")],
            ),
            Operation::new("ET", vec![]),
        ],
    };
    let stream = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
    let mut children = vec![];
    for _ in 0..2 {
        let page = doc.add_object(dictionary!{"Type"=>"Page","Parent"=>pages,"Resources"=>resources,"Contents"=>stream,"MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]});
        children.push(Object::Reference(page));
    }
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! {"Type"=>"Pages","Kids"=>children,"Count"=>2}),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn pdf_targets_occurrences_preserves_spacing_operators_and_shared_pages() {
    let temp = tempfile::tempdir().unwrap();
    let original = temp.path().join("original.pdf");
    let output = temp.path().join("result.pdf");
    pdf_with_shared_content(&original);
    let source = Source::open(&original).unwrap();
    // The three strings of the first line are one text: the edit of its
    // second "same" is written to the string that shows it.
    let values: Vec<_> = source.sheets()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cell| cell["value"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(values, ["samesametail", "quote", "double"]);
    let changes = [
        json!({"sheet":"page-1","cell":"A1","before":"samesametail","after":"sameeditedtail"}),
        json!({"sheet":"page-1","cell":"A3","before":"double","after":""}),
    ];
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &changes,
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let doc = Document::load(&output).unwrap();
    let before = Document::load(&original).unwrap();
    let pages = doc.get_pages();
    let operations = doc
        .get_and_decode_page_content(pages[&1])
        .unwrap()
        .operations;
    assert_eq!(operations[4].operands[0].as_str().unwrap(), b"same");
    let array = operations[6].operands[0].as_array().unwrap();
    assert_eq!(array[0].as_str().unwrap(), b"edited");
    assert_eq!(array[1].as_i64().unwrap(), -20);
    assert_eq!(array[2].as_str().unwrap(), b"tail");
    assert_eq!(operations[9].operands[2].as_str().unwrap(), b"");
    assert_eq!(
        doc.get_page_content(pages[&2]),
        before.get_page_content(pages[&2])
    );
    assert!(doc.extract_text(&[2]).unwrap().contains("double"));
}

#[test]
fn signed_pdf_is_rejected_and_bad_xml_text_cannot_create_output() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("signed.pdf");
    pdf_with_shared_content(&path);
    let mut doc = Document::load(&path).unwrap();
    doc.add_object(
        dictionary! {"Type"=>"Sig","ByteRange"=>vec![0.into(),10.into(),20.into(),30.into()]},
    );
    doc.save(&path).unwrap();
    let source = Source::open(&path).unwrap();
    let output = temp.path().join("out.pdf");
    assert!(
        source
            .patch(
                &output,
                &Edits {
                    operations: &[],
                    changes: &[],
                    formulas: &[],
                    fonts: &[],
                    assets: &BTreeMap::new()
                }
            )
            .err()
            .unwrap()
            .to_string()
            .contains("signed PDF")
    );
    assert!(!output.exists());
    for (ext, sheet) in [("docx", "document"), ("pptx", "slide-1")] {
        let source = Source::open(&fixture(&format!("order.{ext}"))).unwrap();
        let output = temp.path().join(format!("out.{ext}"));
        let change = json!({"sheet":sheet,"cell":"A1","before":"Synthetic order","after":"invalid\u{0}text"});
        assert!(
            source
                .patch(
                    &output,
                    &Edits {
                        operations: &[],
                        changes: &[change],
                        formulas: &[],
                        fonts: &[],
                        assets: &BTreeMap::new()
                    }
                )
                .err()
                .unwrap()
                .to_string()
                .contains("invalid XML")
        );
        assert!(!output.exists());
    }
}

#[test]
fn japanese_pdf_yaml_edits_use_unicode_cmap_without_inserting_bom() {
    let temp = tempfile::tempdir().unwrap();
    let retained = std::env::var_os("ARP4_JAPANESE_ROUNDTRIP_OUTPUT").map(PathBuf::from);
    let root = retained.as_deref().unwrap_or(temp.path()).join("japanese");
    assert!(
        !root.exists(),
        "use a new ARP4_JAPANESE_ROUNDTRIP_OUTPUT directory"
    );
    fs::create_dir_all(&root).unwrap();
    let root = dunce::canonicalize(root).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    fs::copy(fixture("order-ja.pdf"), root.join("docs/original.pdf")).unwrap();
    let imported = store.import(Path::new("original.pdf")).unwrap();
    let id = imported["document_id"].as_str().unwrap();
    let proposal = Path::new(imported["proposal"].as_str().unwrap());
    let content = proposal.join("content/page-1.yml");
    let mut page = document_fixture::read(&content, None).unwrap();
    assert_eq!(page["blocks"]["table-1"]["rows"]["r1"]["A"], "原本の商品");
    page["blocks"]["table-1"]["rows"]["r1"]["A"] = json!("変更した商品");
    document_fixture::write(&content, &page).unwrap();
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "Synthetic automated Japanese PDF text edit.").unwrap();
    store.record(id, "test", "test", &prompt).unwrap();
    store.adopt(id).unwrap();
    assert_eq!(id, "original.pdf");
    store.review(id, "test").unwrap();
    let output = root.join(".arp/cache/export/japanese.pdf");
    store.export(id, Some(&output), false).unwrap();
    let source = Source::open(&output).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "変更した商品");
    assert_eq!(source.sheets()[0]["cells"][1]["value"], "保持する日本語");
    let doc = Document::load(&output).unwrap();
    let content = doc
        .get_and_decode_page_content(doc.get_pages()[&1])
        .unwrap();
    let text = content
        .operations
        .iter()
        .find(|o| o.operator == "Tj")
        .unwrap()
        .operands[0]
        .as_str()
        .unwrap();
    let expected: Vec<_> = "変更した商品"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    assert_eq!(text, expected);
}

#[test]
fn word_header_and_styled_runs_are_independently_editable() {
    let temp = tempfile::tempdir().unwrap();
    let source = Source::open(&fixture("order.docx")).unwrap();
    let mut changes = vec![];
    for sheet in source.sheets().iter() {
        for cell in sheet["cells"].as_array().unwrap() {
            // Word cells are paragraphs; the styled run is part of one.
            let value = cell["value"].as_str().unwrap();
            let replacement = match value {
                "Header original" => "更新したヘッダー".to_owned(),
                _ if value.contains("Styled original") => {
                    value.replace("Styled original", "  太字の更新  ")
                }
                _ => continue,
            };
            changes.push(json!({"sheet":sheet["name"],"cell":cell["address"],"before":cell["value"],"after":replacement}));
        }
    }
    assert_eq!(changes.len(), 2);
    let output = temp.path().join("result.docx");
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &changes,
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let result = Source::open(&output).unwrap();
    let sheets = result.sheets();
    for change in &changes {
        let sheet = sheets
            .iter()
            .find(|s| s["name"] == change["sheet"])
            .unwrap();
        let cell = sheet["cells"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["address"] == change["cell"])
            .unwrap();
        assert_eq!(cell["value"], change["after"]);
    }
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    let xml = roxmltree::Document::parse(&xml).unwrap();
    let text = xml
        .descendants()
        .find(|n| {
            n.is_element() && n.tag_name().name() == "t" && n.text() == Some("  太字の更新  ")
        })
        .unwrap();
    assert_eq!(
        text.attribute(("http://www.w3.org/XML/1998/namespace", "space")),
        Some("preserve")
    );
    assert!(
        text.parent()
            .unwrap()
            .descendants()
            .any(|n| n.is_element() && n.tag_name().name() == "b")
    );
}

#[test]
fn word_import_excludes_text_in_a_continued_vertical_merge_from_writeback() {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let cell = |properties: &str, text: &str| {
        format!("<w:tc><w:tcPr>{properties}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>")
    };
    // The continued cell keeps its own text, as documents merged outside Word may.
    let body = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:tbl><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl></w:body></w:document>"#,
        cell(r#"<w:vMerge w:val="restart"/>"#, "区分"),
        cell("", "受注"),
        cell("<w:vMerge/>", "残った文字"),
        cell("", "出荷")
    );
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    let mut zip = ZipWriter::new(fs::File::create(root.join("docs/merged.docx")).unwrap());
    for (name, content) in [
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", body.as_str()),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();

    let result = store.import(Path::new("merged.docx")).unwrap();
    let proposal = Path::new(result["proposal"].as_str().unwrap());
    // mappings.yml stores only exceptions; inspection derives the per-cell entries.
    let entries = store.inspect(proposal, false).unwrap().entries_json();
    let writeback = |cell: &str| {
        entries
            .iter()
            .find(|e| e["block"] == "table-1" && e["target"]["cell"] == cell)
            .unwrap()["writeback"]
            .clone()
    };
    assert_eq!(
        ["A1", "B1", "A2", "B2"].map(writeback),
        ["cell", "cell", "excluded", "cell"]
    );
    let content = document_fixture::read(&proposal.join("content/document.yml"), None).unwrap();
    assert_eq!(
        content["blocks"]["table-1"]["rows"]["r2"]["A"],
        "残った文字"
    );
}

/// The texts of the column headers of each table inferred from the document
/// `name` of the store, in the order of its tables.
fn inferred_headers(root: &Path, store: &Store, name: &str) -> Vec<Vec<String>> {
    let result = store.import(Path::new(name)).unwrap();
    let proposal = Path::new(result["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    let mut texts = BTreeMap::new();
    for sheet in &extraction.sheets {
        let view = arp4_cli::extraction::sheet_view(sheet).unwrap();
        for cell in view["cells"].as_array().unwrap() {
            texts.insert(
                (sheet["name"].to_string(), cell["address"].to_string()),
                cell["value"].as_str().unwrap_or("").to_owned(),
            );
        }
    }
    let structure = arp4_cli::document_structure::initialize(root, &extraction)
        .unwrap()
        .to_value();
    structure["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|element| element["kind"] == "table")
        .map(|element| {
            element["cells"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|cell| cell["role"] == "column_header")
                .map(|cell| {
                    texts[&(element["sheet"].to_string(), cell["address"].to_string())].clone()
                })
                .collect()
        })
        .collect()
}

/// A Word table and a ruled table of a PDF page that tell no header are read
/// from their cells: a first row of headings heads the columns, with the
/// second lines under it, and a first row whose label is merged down over
/// records, or that holds a number over numbers, is a record.
#[test]
fn word_and_pdf_tables_that_tell_no_header_are_read_from_their_cells() {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();

    // Word: cells merged down with vMerge; "+" starts a merge, "|" continues it.
    let table = |rows: &[&[&str]]| {
        let rows: String = rows
            .iter()
            .map(|row| {
                let cells: String = row
                    .iter()
                    .map(|text| {
                        let (merge, text) = match text.strip_prefix('+') {
                            Some(text) => (r#"<w:vMerge w:val="restart"/>"#, text),
                            None if *text == "|" => ("<w:vMerge/>", ""),
                            None => ("", *text),
                        };
                        format!(
                            "<w:tc><w:tcPr>{merge}</w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"
                        )
                    })
                    .collect();
                format!("<w:tr>{cells}</w:tr>")
            })
            .collect();
        format!("<w:tbl>{rows}</w:tbl><w:p><w:r><w:t>次の表</w:t></w:r></w:p>")
    };
    let body = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{}{}{}{}{}</w:body></w:document>"#,
        table(&[
            &["+果物", "りんご", "青森"],
            &["|", "みかん", "愛媛"],
            &["+野菜", "にんじん", "北海道"],
            &["|", "たまねぎ", "兵庫"],
        ]),
        table(&[
            &["分類", "品名", "産地"],
            &["+果物", "りんご", "青森"],
            &["|", "みかん", "愛媛"],
            &["+野菜", "にんじん", "北海道"],
            &["|", "たまねぎ", "兵庫"],
        ]),
        table(&[
            &["りんご", "120", "青森"],
            &["みかん", "80", "愛媛"],
            &["ぶどう", "300", "山梨"],
        ]),
        table(&[
            &["+品名", "売上", "+備考"],
            &["|", "（千円）", "|"],
            &["りんご", "120", "a"],
            &["みかん", "80", "b"],
        ]),
        table(&[
            &["項目", "必須", "型"],
            &["得意先", "必須", "CHAR(5)"],
            &["数量", "必須", "NUMBER(7)"],
        ]),
    );
    let mut zip = ZipWriter::new(fs::File::create(root.join("docs/tables.docx")).unwrap());
    for (name, content) in [
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        ),
        ("word/document.xml", body.as_str()),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    let none: Vec<String> = vec![];
    assert_eq!(
        inferred_headers(&root, &store, "tables.docx"),
        [
            none.clone(),
            vec!["分類".to_owned(), "品名".to_owned(), "産地".to_owned()],
            none.clone(),
            vec![
                "品名".to_owned(),
                "売上".to_owned(),
                "備考".to_owned(),
                "（千円）".to_owned()
            ],
            vec!["項目".to_owned(), "必須".to_owned(), "型".to_owned()],
        ]
    );

    // PDF: two ruled tables of three columns, their first column merged down
    // over two rows at a time where a ruling stops short of it; the second
    // has a row of headings over them.
    let mut page = String::from("0.5 w ");
    let mut ruled = |top: i32, rows: i32, merged_from: i32, texts: &[&[&str]]| {
        let bottom = top - rows * 20;
        page.push_str(&format!("100 {bottom} 300 {} re S ", rows * 20));
        for x in [200, 300] {
            page.push_str(&format!("{x} {bottom} m {x} {top} l S "));
        }
        for row in 1..rows {
            // The ruling under a row inside a merged pair starts at the second column.
            let inside = row > merged_from && (row - merged_from) % 2 == 1;
            let (left, y) = (if inside { 200 } else { 100 }, top - row * 20);
            page.push_str(&format!("{left} {y} m 400 {y} l S "));
        }
        for (row, texts) in texts.iter().enumerate() {
            for (column, text) in texts.iter().enumerate() {
                if !text.is_empty() {
                    page.push_str(&format!(
                        "BT /F1 10 Tf 1 0 0 1 {} {} Tm ({text}) Tj ET ",
                        105 + column * 100,
                        top - row as i32 * 20 - 14
                    ));
                }
            }
        }
    };
    ruled(
        700,
        4,
        0,
        &[
            &["Fruit", "Apple", "Aomori"],
            &["", "Orange", "Ehime"],
            &["Vegetable", "Carrot", "Hokkaido"],
            &["", "Onion", "Hyogo"],
        ],
    );
    ruled(
        500,
        5,
        1,
        &[
            &["Category", "Name", "Origin"],
            &["Fruit", "Apple", "Aomori"],
            &["", "Orange", "Ehime"],
            &["Vegetable", "Carrot", "Hokkaido"],
            &["", "Onion", "Hyogo"],
        ],
    );
    page.push_str("BT /F1 10 Tf 1 0 0 1 100 560 Tm (Next table) Tj ET");
    single_page_pdf(
        &root.join("docs/tables.pdf"),
        helvetica("Helvetica"),
        page.as_bytes(),
    );
    let source = Source::open(&root.join("docs/tables.pdf")).unwrap();
    assert_eq!(
        source.sheets()[0]["merges"],
        json!(["A1:A2", "A3:A4", "A7:A8", "A9:A10"])
    );
    assert_eq!(
        inferred_headers(&root, &store, "tables.pdf"),
        [
            none,
            vec![
                "Category".to_owned(),
                "Name".to_owned(),
                "Origin".to_owned()
            ],
        ]
    );
}

#[test]
fn repository_japanese_source_documents_can_be_imported() {
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/from-documents/資料");
    for name in ["検収仕様書.pdf", "受注登録機能仕様書.docx", "方式提案.pptx"] {
        let source = Source::open(&directory.join(name)).unwrap();
        assert!(
            source
                .sheets()
                .iter()
                .any(|s| !s["cells"].as_array().unwrap().is_empty()),
            "{name}"
        );
        assert!(
            source
                .sheets()
                .iter()
                .flat_map(|s| s["cells"].as_array().unwrap())
                .any(|c| c["value"]
                    .as_str()
                    .unwrap()
                    .contains(['受', '注', '管', '理'])),
            "{name}"
        );
    }
}

/// Windows file names ignore case, so an ID differing from a stored folder or file
/// only in case would open and, on adoption, replace the first document's directory.
#[test]
fn document_ids_differing_only_in_case_are_rejected() {
    // Renames only in letter case go through a temporary name on case-insensitive disks.
    fn rename(from: &Path, to: &Path) {
        let temporary = from.with_file_name("case-rename.tmp");
        fs::rename(from, &temporary).unwrap();
        fs::rename(&temporary, to).unwrap();
    }
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    fs::create_dir(root.join("docs/Spec")).unwrap();
    fs::write(root.join("docs/Spec/a.txt"), "first\n").unwrap();
    let imported = store.import(Path::new("Spec/a.txt")).unwrap();
    let id = imported["document_id"].as_str().unwrap();
    assert_eq!(id, "Spec/a.txt");
    let prompt = root.join("prompt.txt");
    fs::write(&prompt, "case test").unwrap();
    store.record(id, "test", "test", &prompt).unwrap();
    store.adopt(id).unwrap();
    let adopted = store.document(id).unwrap().join("document.yml");
    let before = fs::read(&adopted).unwrap();

    // The file renamed only in case is another ID, which would reuse the stored file.
    rename(&root.join("docs/Spec/a.txt"), &root.join("docs/Spec/A.txt"));
    assert_eq!(store.missing(None).unwrap(), vec!["Spec/a.txt"]);
    let error = store
        .import(Path::new("Spec/A.txt"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("only in letter case"), "{error}");
    assert!(error.contains("Spec/A.txt"), "{error}");
    rename(&root.join("docs/Spec/A.txt"), &root.join("docs/Spec/a.txt"));
    assert!(store.missing(None).unwrap().is_empty());

    // So is a file whose folder was renamed only in case.
    rename(&root.join("docs/Spec"), &root.join("docs/spec"));
    let error = store
        .import(Path::new("spec/a.txt"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("only in letter case"), "{error}");
    assert!(error.contains("spec/a.txt"), "{error}");
    assert!(store.document("spec/a.txt").is_err());
    assert!(store.ids("changes", None).unwrap().is_empty());
    assert_eq!(fs::read(&adopted).unwrap(), before);
    assert_eq!(store.ids("documents", None).unwrap(), vec!["Spec/a.txt"]);
}

/// One page drawn by `content` (raw content stream bytes) with font `F1`.
fn single_page_pdf(path: &Path, font: lopdf::Dictionary, content: &[u8]) {
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(font);
    let resources = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let stream = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let page = doc.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Resources"=>resources,"Contents"=>stream,"MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]});
    doc.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
        ),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

#[test]
fn pdf_strings_are_placed_where_the_text_state_moves_them() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("placed.pdf");
    let mut font = helvetica("Helvetica");
    font.set("FirstChar", 65);
    font.set("Widths", vec![500.into(), 600.into()]);
    single_page_pdf(
        &path,
        font,
        b"0.5 g 10 20 30 40 re f 1 0 0 RG 2 w 0 0 m 50 0 l S \
BT /F1 10 Tf 100 700 Td (AB) Tj (A) Tj [(B) -1000 (A)] TJ 14 TL T* (B) Tj ET",
    );
    let source = Source::open(&path).unwrap();
    let pages = source.pdf_pages().unwrap().unwrap();
    assert_eq!((pages[0].width, pages[0].height), (612.0, 792.0));
    // A filled rectangle and a stroked line, measured from the top left.
    let paths = &pages[0].paths;
    assert_eq!(paths.len(), 2);
    assert_eq!(
        paths[0].outline,
        "M10.00,772.00L40.00,772.00 40.00,732.00 10.00,732.00Z"
    );
    assert_eq!(
        (paths[0].fill.as_deref(), paths[0].stroke.as_deref()),
        (Some("808080"), None)
    );
    assert_eq!(paths[1].outline, "M0.00,792.00L50.00,792.00");
    assert_eq!(
        (
            paths[1].fill.as_deref(),
            paths[1].stroke.as_deref(),
            paths[1].width
        ),
        (None, Some("FF0000"), 2.0)
    );
    // Glyph widths move the text along its line, a TJ number back by
    // thousandths of the size, and T* to the next line by the leading.
    let round = |v: f64| (v * 100.0).round() / 100.0;
    let places: Vec<[f64; 3]> = pages[0]
        .places
        .iter()
        .map(|[x, y, width]| [round(*x), round(*y), round(*width)])
        .collect();
    assert_eq!(
        places,
        vec![
            [100.0, 92.0, 11.0],
            [111.0, 92.0, 5.0],
            [116.0, 92.0, 6.0],
            [132.0, 92.0, 5.0],
            [100.0, 106.0, 6.0]
        ]
    );
}

/// A page that draws a heading in two strings, a ruled table of two columns
/// and rows cell by cell out of order (one cell in two strings), and a line
/// of two strings a space apart.
const LAID_OUT_PAGE: &[u8] =
    b"0.5 w 100 600 300 60 re S 100 630 m 400 630 l S 250 600 m 250 660 l S \
BT /F1 10 Tf 1 0 0 1 255 640 Tm (Qty) Tj ET \
BT /F1 10 Tf 1 0 0 1 105 610 Tm [(Bo) -20 (lt)] TJ ET \
BT /F1 10 Tf 1 0 0 1 255 610 Tm (12) Tj ET \
BT /F1 10 Tf 1 0 0 1 105 640 Tm (Item) Tj ET \
BT /F1 14 Tf 1 0 0 1 100 700 Tm (O) Tj (rder) Tj ET \
BT /F1 10 Tf 1 0 0 1 100 560 Tm (Total) Tj 1 0 0 1 130 560 Tm (12) Tj ET";

/// The strings of a page are read as the lines and tables the page shows,
/// whatever order and pieces it draws them in, and an edit of a cell is
/// written to the strings it changes.
#[test]
fn pdf_text_is_read_as_lines_and_tables_and_edits_reach_their_strings() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("table.pdf");
    single_page_pdf(&path, helvetica("Helvetica"), LAID_OUT_PAGE);
    let read = |path: &Path| {
        let source = Source::open(path).unwrap();
        let sheet = source.sheets()[0].clone();
        let cells: Vec<(String, String)> = sheet["cells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|cell| {
                (
                    cell["address"].as_str().unwrap().to_owned(),
                    cell["value"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        (cells, sheet["tables"].clone(), sheet["merges"].clone())
    };
    let pairs = |cells: &[(&str, &str)]| -> Vec<(String, String)> {
        cells
            .iter()
            .map(|(a, t)| ((*a).to_owned(), (*t).to_owned()))
            .collect()
    };
    let (cells, tables, merges) = read(&path);
    assert_eq!(
        cells,
        pairs(&[
            ("A1", "Order"),
            ("A2", "Item"),
            ("B2", "Qty"),
            ("A3", "Bolt"),
            ("B3", "12"),
            ("A4", "Total 12"),
        ])
    );
    assert_eq!(
        tables,
        json!([{"name":"table-1","range":"A2:B3","totals_rows":0}])
    );
    assert_eq!(merges, json!([]));

    // An edit across two strings: the first takes the new characters. The
    // number after the space is a string of its own.
    let source = Source::open(&path).unwrap();
    let output = temp.path().join("edited.pdf");
    let changes = [
        json!({"sheet":"page-1","cell":"A3","before":"Bolt","after":"Nut"}),
        json!({"sheet":"page-1","cell":"A4","before":"Total 12","after":"Total 15"}),
    ];
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &changes,
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let doc = Document::load(&output).unwrap();
    let content = doc
        .get_and_decode_page_content(doc.get_pages()[&1])
        .unwrap();
    let array = content
        .operations
        .iter()
        .find(|o| o.operator == "TJ")
        .unwrap()
        .operands[0]
        .as_array()
        .unwrap();
    assert_eq!(array[0].as_str().unwrap(), b"Nu");
    assert_eq!(array[1].as_i64().unwrap(), -20);
    assert_eq!(array[2].as_str().unwrap(), b"t");
    let (cells, ..) = read(&output);
    assert_eq!(cells[3], ("A3".to_owned(), "Nut".to_owned()));
    assert_eq!(cells[5], ("A4".to_owned(), "Total 15".to_owned()));

    // The space is where the page places the number, not a character.
    let error = pdf_edit_cell(&path, "A4", "Total 12", "Total12").unwrap_err();
    assert!(error.contains("space or line break"), "{error}");
}

/// A tagged PDF: a heading, a paragraph of two lines, a table of a head
/// row and a body row that nothing rules, and a page number marked as an
/// artifact, drawn out of the order they are read in. Its structure tree
/// names the content of each element by the numbers the page marks it with.
fn tagged_pdf(path: &Path) {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let page = doc.new_object_id();
    let root = doc.new_object_id();
    let font = doc.add_object(helvetica("Helvetica"));
    let resources = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let content = b"/Artifact BMC BT /F1 10 Tf 1 0 0 1 280 40 Tm (1) Tj ET EMC \
/TD <</MCID 5>> BDC BT /F1 10 Tf 1 0 0 1 150 600 Tm (Pump) Tj ET EMC \
/P <</MCID 2>> BDC BT /F1 10 Tf 1 0 0 1 72 686 Tm (is one paragraph.) Tj ET EMC \
/H1 <</MCID 0>> BDC BT /F1 16 Tf 1 0 0 1 72 740 Tm (Parts) Tj ET EMC \
/TH <</MCID 3>> BDC BT /F1 10 Tf 1 0 0 1 72 630 Tm (Code) Tj ET EMC \
/P <</MCID 1>> BDC BT /F1 10 Tf 1 0 0 1 72 700 Tm (Text over two lines) Tj ET EMC \
/TH <</MCID 4>> BDC BT /F1 10 Tf 1 0 0 1 240 630 Tm (Name) Tj ET EMC \
/TD <</MCID 6>> BDC BT /F1 10 Tf 1 0 0 1 72 600 Tm (P-1) Tj ET EMC";
    let stream = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let element = |doc: &mut Document, kind: &str, kids: Vec<Object>| {
        Object::Reference(
            doc.add_object(dictionary! {"Type"=>"StructElem","S"=>kind,"Pg"=>page,"K"=>kids}),
        )
    };
    let heading = element(&mut doc, "H1", vec![0.into()]);
    let paragraph = element(&mut doc, "P", vec![1.into(), 2.into()]);
    let code = element(&mut doc, "TH", vec![3.into()]);
    let name = element(&mut doc, "TH", vec![4.into()]);
    let head_row = element(&mut doc, "TR", vec![code, name]);
    let head = element(&mut doc, "THead", vec![head_row]);
    // The cells of the body row in the order of their columns, though the
    // page draws the second first and nearer the first than the heading is.
    let first = element(&mut doc, "TD", vec![6.into()]);
    let second = element(&mut doc, "TD", vec![5.into()]);
    let body_row = element(&mut doc, "TR", vec![first, second]);
    let body = element(&mut doc, "TBody", vec![body_row]);
    let table = element(&mut doc, "Table", vec![head, body]);
    let document = element(&mut doc, "Document", vec![heading, paragraph, table]);
    doc.objects.insert(
        root,
        Object::Dictionary(dictionary! {"Type"=>"StructTreeRoot","K"=>vec![document]}),
    );
    doc.objects.insert(
        page,
        Object::Dictionary(
            dictionary! {"Type"=>"Page","Parent"=>pages,"Resources"=>resources,
            "Contents"=>stream,"MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]},
        ),
    );
    doc.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
        ),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages,
    "StructTreeRoot"=>root,"MarkInfo"=>dictionary! {"Marked"=>true}});
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

/// What a tagged PDF marks outside any paragraph (as Typst marks a line set
/// by itself: a span alone in the document, or in a section of it) is of no
/// unit of the tree: lines apart on the page are texts apart, not the one
/// text of the document or of the section.
#[test]
fn tagged_pdf_text_outside_any_unit_is_read_where_the_page_draws_it() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("loose.pdf");
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let page = doc.new_object_id();
    let root = doc.new_object_id();
    let font = doc.add_object(helvetica("Helvetica"));
    let resources = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let content = b"/Span <</MCID 0>> BDC BT /F1 16 Tf 1 0 0 1 72 740 Tm (Report) Tj ET EMC \
/P <</MCID 1>> BDC BT /F1 10 Tf 1 0 0 1 72 700 Tm (A paragraph.) Tj ET EMC \
/Span <</MCID 2>> BDC BT /F1 9 Tf 1 0 0 1 72 500 Tm (Source: survey) Tj ET EMC /Span <</MCID 3>> BDC BT /F1 9 Tf 1 0 0 1 72 400 Tm (Appendix) Tj ET EMC /P <</MCID 4>> BDC BT /F1 10 Tf 1 0 0 1 72 370 Tm (Another paragraph.) Tj ET EMC /Span <</MCID 5>> BDC BT /F1 9 Tf 1 0 0 1 72 200 Tm (As of May) Tj ET EMC";
    let stream = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let element = |doc: &mut Document, kind: &str, kids: Vec<Object>| {
        Object::Reference(
            doc.add_object(dictionary! {"Type"=>"StructElem","S"=>kind,"Pg"=>page,"K"=>kids}),
        )
    };
    let title = element(&mut doc, "Span", vec![0.into()]);
    let paragraph = element(&mut doc, "P", vec![1.into()]);
    let note = element(&mut doc, "Span", vec![2.into()]);
    let head = element(&mut doc, "Span", vec![3.into()]);
    let second = element(&mut doc, "P", vec![4.into()]);
    let date = element(&mut doc, "Span", vec![5.into()]);
    let section = element(&mut doc, "Sect", vec![head, second, date]);
    let document = element(&mut doc, "Document", vec![title, paragraph, note, section]);
    doc.objects.insert(
        root,
        Object::Dictionary(dictionary! {"Type"=>"StructTreeRoot","K"=>vec![document]}),
    );
    doc.objects.insert(
        page,
        Object::Dictionary(
            dictionary! {"Type"=>"Page","Parent"=>pages,"Resources"=>resources,
            "Contents"=>stream,"MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]},
        ),
    );
    doc.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
        ),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages,
    "StructTreeRoot"=>root,"MarkInfo"=>dictionary! {"Marked"=>true}});
    doc.trailer.set("Root", catalog);
    doc.save(&path).unwrap();
    let source = Source::open(&path).unwrap();
    let sheet = source.sheets()[0].clone();
    let values: Vec<&str> = sheet["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cell| cell["value"].as_str().unwrap())
        .collect();
    assert_eq!(
        values,
        [
            "Report",
            "A paragraph.",
            "Source: survey",
            "Appendix",
            "Another paragraph.",
            "As of May"
        ]
    );
}

/// A tagged PDF's paragraphs and tables are read as its structure tree
/// names them: the lines of a paragraph are one text, and a table's rows
/// and cells are those the tree gives, with its head as header rows, where
/// no ruling shows them. An edit of a paragraph reaches the string it
/// changes; the wrap between its lines is no character.
#[test]
fn tagged_pdf_paragraphs_and_tables_are_read_as_its_structure_names_them() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("tagged.pdf");
    tagged_pdf(&path);
    let source = Source::open(&path).unwrap();
    let sheet = source.sheets()[0].clone();
    let cells: Vec<(&str, &str)> = sheet["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cell| {
            (
                cell["address"].as_str().unwrap(),
                cell["value"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        cells,
        [
            ("A1", "Parts"),
            ("A2", "Text over two lines is one paragraph."),
            ("A3", "Code"),
            ("B3", "Name"),
            ("A4", "P-1"),
            ("B4", "Pump"),
            ("A5", "1"),
        ]
    );
    assert_eq!(
        sheet["tables"],
        json!([{"name":"table-1","range":"A3:B4","header_rows":1,"totals_rows":0}])
    );

    pdf_edit_cell(
        &path,
        "A2",
        "Text over two lines is one paragraph.",
        "Text over two lines is one sentence.",
    )
    .unwrap();
    let error = pdf_edit_cell(
        &path,
        "A2",
        "Text over two lines is one paragraph.",
        "Text over two linesis one paragraph.",
    )
    .unwrap_err();
    assert!(error.contains("space or line break"), "{error}");

    // Tags their writer marks as doubtful are not read: the page is read
    // by where it draws its strings alone.
    let mut doc = Document::load(&path).unwrap();
    let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(catalog)
        .unwrap()
        .set("MarkInfo", dictionary! {"Marked"=>true,"Suspects"=>true});
    let doubtful = temp.path().join("doubtful.pdf");
    doc.save(&doubtful).unwrap();
    let source = Source::open(&doubtful).unwrap();
    let sheet = &source.sheets()[0];
    // The table is the one its texts make where they stand, with no head
    // named: a heading stands over the values of its column though it is
    // set apart from where they start. The lines are one paragraph as the
    // first was wrapped.
    assert_eq!(
        sheet["tables"],
        json!([{"name":"table-1","range":"A3:B4","totals_rows":0}])
    );
    assert_eq!(
        sheet["cells"][1]["value"],
        "Text over two lines is one paragraph."
    );
    // An edit reaches the string it changes there too, and the space the
    // wrap stands for is no character of the page.
    pdf_edit_cell(
        &doubtful,
        "A2",
        "Text over two lines is one paragraph.",
        "Text over two lines is one sentence.",
    )
    .unwrap();
    let error = pdf_edit_cell(
        &doubtful,
        "A2",
        "Text over two lines is one paragraph.",
        "Text over two linesis one paragraph.",
    )
    .unwrap_err();
    assert!(error.contains("space or line break"), "{error}");
}

/// The view draws each string of a cell where the page draws it, under the
/// cell's address.
#[test]
fn a_pdf_view_draws_the_strings_of_a_cell_where_the_page_draws_them() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    single_page_pdf(
        &root.join("docs/table.pdf"),
        helvetica("Helvetica"),
        LAID_OUT_PAGE,
    );
    store.import(Path::new("table.pdf")).unwrap();
    let reply = store
        .view("table.pdf", true, arp4_cli::documents::ViewFormat::Html)
        .unwrap();
    let html = fs::read_to_string(root.join(reply["view"].as_str().unwrap())).unwrap();
    for string in [
        r#"<text data-a="A3" x="105.00" y="182.00" font-size="10.00""#,
        r#"<text data-a="A4" x="130.00" y="232.00" font-size="10.00""#,
        r#"<text data-a="A1" x="100.00" y="92.00" font-size="14.00""#,
    ] {
        assert!(html.contains(string), "{string}: {html}");
    }
    assert_eq!(html.matches(r#"<text data-a="A3""#).count(), 2, "{html}");
    assert!(
        html.contains(">Bo</text>") && html.contains(">lt</text>"),
        "{html}"
    );
}

fn helvetica(base: &str) -> lopdf::Dictionary {
    dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>base,"Encoding"=>"WinAnsiEncoding"}
}

fn pdf_edit(path: &Path, before: &str, after: &str) -> Result<(), String> {
    pdf_edit_cell(path, "A1", before, after)
}

fn pdf_edit_cell(path: &Path, cell: &str, before: &str, after: &str) -> Result<(), String> {
    let source = Source::open(path).unwrap();
    let output = path.with_extension("out.pdf");
    let change = json!({"sheet":"page-1","cell":cell,"before":before,"after":after});
    let result = source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[change],
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .map(|_| ())
        .map_err(|error| error.to_string());
    if result.is_err() {
        assert!(!output.exists());
    }
    let _ = fs::remove_file(&output);
    result
}

/// Inline images are copied into the rewritten page as they were written,
/// whether or not lopdf can read them (it reads no filtered ones), and a
/// string holding `BI` is not taken for one.
#[test]
fn pdf_pages_with_inline_images_are_rewritten_with_the_images_kept() {
    let temp = tempfile::tempdir().unwrap();
    let inline = temp.path().join("inline.pdf");
    let plain = b"BI /W 1 /H 1 /BPC 8 /CS /G ID \x80 EI".as_slice();
    let filtered = b"BI /W 2 /H 1 /BPC 8 /CS /RGB /F /AHx ID 00FF00 0000FF> EI".as_slice();
    let content = [
        b"q 1 0 0 1 0 0 cm ".as_slice(),
        plain,
        b" Q BT /F1 12 Tf (text) Tj (BI ID EI) Tj ET q ".as_slice(),
        filtered,
        b" Q".as_slice(),
    ]
    .concat();
    single_page_pdf(&inline, helvetica("Helvetica"), &content);
    let source = Source::open(&inline).unwrap();
    let output = temp.path().join("edited.pdf");
    let change =
        json!({"sheet":"page-1","cell":"A1","before":"textBI ID EI","after":"editBI ID EI"});
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[change],
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let doc = Document::load(&output).unwrap();
    let page = doc.get_pages()[&1];
    let written = doc.get_page_content(page);
    for image in [plain, filtered] {
        assert!(
            written.windows(image.len()).any(|w| w == image),
            "{}",
            String::from_utf8_lossy(&written)
        );
    }
    let reread = Source::open(&output).unwrap();
    assert_eq!(reread.sheets()[0]["cells"][0]["value"], "editBI ID EI");
}

/// Text after a token lopdf cannot read would be lost, so such pages are
/// reported and not rewritten.
#[test]
fn pdf_pages_with_unreadable_commands_are_not_rewritten() {
    let temp = tempfile::tempdir().unwrap();
    let broken = temp.path().join("broken.pdf");
    single_page_pdf(
        &broken,
        helvetica("Helvetica"),
        b"BT /F1 12 Tf (kept) Tj ) (lost) Tj ET",
    );
    let source = Source::open(&broken).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "kept");
    assert!(source.note().contains("1ページ"), "{}", source.note());
    let error = pdf_edit(&broken, "kept", "edit").unwrap_err();
    assert!(error.contains("cannot read to the end"), "{error}");
}

/// A replacement may only use codes the string's font maps one-to-one to
/// text and, for an embedded subset, glyphs the document already draws.
#[test]
fn pdf_replacements_keep_to_codes_and_glyphs_the_font_holds() {
    let temp = tempfile::tempdir().unwrap();
    let subset = temp.path().join("subset.pdf");
    single_page_pdf(
        &subset,
        helvetica("ABCDEF+Helvetica"),
        b"BT /F1 12 Tf (abc) Tj ET",
    );
    pdf_edit(&subset, "abc", "cab").unwrap();
    let error = pdf_edit(&subset, "abc", "abd").unwrap_err();
    assert!(error.contains("no known glyph for \"d\""), "{error}");
    // A full font (no subset prefix) may draw any encodable character.
    let full = temp.path().join("full.pdf");
    single_page_pdf(&full, helvetica("Helvetica"), b"BT /F1 12 Tf (abc) Tj ET");
    pdf_edit(&full, "abc", "abd").unwrap();

    // 0x81 has no character in WinAnsiEncoding and reads as a bullet, which
    // encodes as 0x95: rewriting the string would change the unedited glyph.
    let unmapped = temp.path().join("unmapped.pdf");
    single_page_pdf(
        &unmapped,
        helvetica("Helvetica"),
        b"BT /F1 12 Tf (a\x81b) Tj ET",
    );
    let source = Source::open(&unmapped).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "a\u{2022}b");
    let error = pdf_edit(&unmapped, "a\u{2022}b", "a\u{2022}c").unwrap_err();
    assert!(error.contains("one-to-one"), "{error}");
}

/// A PDF restricted only against editing opens without a password; lopdf
/// would save it with the restriction removed.
#[test]
fn pdf_encrypted_only_against_editing_is_read_but_not_rewritten() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("restricted.pdf");
    single_page_pdf(&path, helvetica("Helvetica"), b"BT /F1 12 Tf (abc) Tj ET");
    let mut doc = Document::load(&path).unwrap();
    let id = Object::string_literal("0123456789abcdef");
    doc.trailer.set("ID", vec![id.clone(), id]);
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner",
        user_password: "",
        key_length: 128,
        permissions: lopdf::Permissions::PRINTABLE,
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    doc.save(&path).unwrap();
    let source = Source::open(&path).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "abc");
    let error = pdf_edit(&path, "abc", "abd").unwrap_err();
    assert!(error.contains("encrypted PDF writeback"), "{error}");
}

/// A sensitivity label or IRM protects a PDF by embedding it encrypted in a
/// cover page (ISO 32000-2 unencrypted wrapper). The cover's notice is not
/// the document, so import refuses it, while a PDF with an ordinary
/// attachment is read as before.
#[test]
fn pdf_cover_page_wrapping_an_encrypted_document_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    // The notice drawn a character at a time, as protected PDFs' covers are.
    let notice: String = "PROTECTED"
        .chars()
        .map(|c| format!("({c}) Tj 7 0 Td "))
        .collect();
    let content = format!("BT /F1 12 Tf 72 720 Td {notice}ET");
    let wrapped = |name: &str, relationship: &str, ep: Option<lopdf::Dictionary>| {
        let path = root.join("docs").join(name);
        single_page_pdf(&path, helvetica("Helvetica"), content.as_bytes());
        let mut doc = Document::load(&path).unwrap();
        let payload = doc.add_object(Stream::new(
            dictionary! {"Type"=>"EmbeddedFile"},
            b"encrypted bytes".to_vec(),
        ));
        let mut specification = dictionary! {
            "Type"=>"Filespec",
            "F"=>Object::string_literal("payload.pdf"),
            "UF"=>Object::string_literal("payload.pdf"),
            "AFRelationship"=>Object::Name(relationship.as_bytes().to_vec()),
            "EF"=>dictionary! {"F"=>payload},
        };
        if let Some(ep) = ep {
            let ep = doc.add_object(ep);
            specification.set("EP", ep);
        }
        let specification = doc.add_object(specification);
        let catalog = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let catalog = doc.get_object_mut(catalog).unwrap().as_dict_mut().unwrap();
        catalog.set("AF", vec![Object::Reference(specification)]);
        catalog.set(
            "Names",
            dictionary! {"EmbeddedFiles"=>dictionary! {"Names"=>vec![
                Object::string_literal("payload.pdf"),
                Object::Reference(specification),
            ]}},
        );
        doc.save(&path).unwrap();
        Path::new(name).to_path_buf()
    };

    let attached = wrapped("attached.pdf", "Data", None);
    let imported = store.import(&attached).unwrap();
    assert!(imported["proposal"].is_string(), "{imported}");

    let labelled = wrapped(
        "labelled.pdf",
        "EncryptedPayload",
        Some(dictionary! {
            "Type"=>"EncryptedPayload",
            "Subtype"=>"MicrosoftIRMServices",
            "Version"=>Object::string_literal("2"),
        }),
    );
    let error = format!("{:#}", store.import(&labelled).unwrap_err());
    assert!(error.contains("MicrosoftIRMServices"), "{error}");
    assert!(error.contains("cover page"), "{error}");

    let unnamed = wrapped("unnamed.pdf", "EncryptedPayload", None);
    let error = format!("{:#}", store.import(&unnamed).unwrap_err());
    assert!(error.contains("(encrypted payload)"), "{error}");
}

/// A slide number or date is a field PowerPoint fills in again, so an edit
/// to its text would silently disappear.
#[test]
fn pptx_field_text_is_not_rewritten() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("field.pptx");
    pptx_with_slide(&path, |slide| {
        slide.replace(
            "<a:r><a:t>Synthetic order</a:t></a:r>",
            r#"<a:fld id="{B6F15528-21DE-4FAA-801E-634DDDAF4B2B}" type="slidenum"><a:t>Synthetic order</a:t></a:fld>"#,
        )
    });
    let source = Source::open(&path).unwrap();
    let output = temp.path().join("out.pptx");
    let change = json!({"sheet":"slide-1","cell":"A1","before":"Synthetic order","after":"edited"});
    let error = source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[change],
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("PowerPoint field text"), "{error}");
    assert!(!output.exists());
}

/// A ToUnicode CMap stream mapping `codes` (hex code, hex UTF-16 text) with
/// 1- or 2-byte codes.
fn to_unicode(doc: &mut Document, two_bytes: bool, codes: &[(&str, &str)]) -> lopdf::ObjectId {
    let range = if two_bytes {
        "<0000> <FFFF>"
    } else {
        "<00> <FF>"
    };
    let chars: String = codes
        .iter()
        .map(|(code, text)| format!("<{code}> <{text}>\n"))
        .collect();
    let cmap = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /T def 1 begincodespacerange {range} endcodespacerange {} beginbfchar\n{chars}endbfchar endcmap CMapName currentdict /CMap defineresource pop end end",
        codes.len()
    );
    doc.add_object(Stream::new(dictionary! {}, cmap.into_bytes()))
}

/// A one-page PDF whose font `F1` is built with the document at hand.
fn page_with_font(
    path: &Path,
    font: impl FnOnce(&mut Document) -> lopdf::Dictionary,
    content: &[u8],
) {
    page_with_fonts(path, |doc| vec![("F1", font(doc))], content);
}

/// A one-page PDF with the fonts, by resource name, built with the document
/// at hand.
fn page_with_fonts(
    path: &Path,
    fonts: impl FnOnce(&mut Document) -> Vec<(&'static str, lopdf::Dictionary)>,
    content: &[u8],
) {
    let mut doc = Document::with_version("1.5");
    let dictionaries = fonts(&mut doc);
    let pages = doc.new_object_id();
    let mut named = lopdf::Dictionary::new();
    for (name, dictionary) in dictionaries {
        named.set(name, doc.add_object(dictionary));
    }
    let resources = doc.add_object(dictionary! {"Font" => named});
    let stream = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let page = doc.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Resources"=>resources,"Contents"=>stream,"MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]});
    doc.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
        ),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

/// Text a Form XObject draws is read where the page draws it, as is the
/// text of the appearances of annotations (a comment, a filled field) but
/// not the mark of a check box; a form naming a font it lacks gives no text
/// without stopping the rest. Only the page's own text is rewritten.
#[test]
fn pdf_text_of_forms_and_annotations_is_read_but_only_page_text_is_rewritten() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("forms.pdf");
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(helvetica("Helvetica"));
    let dingbats =
        doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"ZapfDingbats"});
    let page_box = || vec![0.into(), 0.into(), 612.into(), 792.into()];
    let form = |doc: &mut Document,
                matrix: Option<Vec<Object>>,
                fonts: lopdf::Dictionary,
                content: &[u8]| {
        let mut dict = dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>page_box(),"Resources"=>dictionary! {"Font"=>fonts}};
        if let Some(matrix) = matrix {
            dict.set("Matrix", matrix);
        }
        doc.add_object(Stream::new(dict, content.to_vec()))
    };
    let stamped = form(
        &mut doc,
        Some(vec![
            1.into(),
            0.into(),
            0.into(),
            1.into(),
            0.into(),
            100.into(),
        ]),
        dictionary! {"F1"=>font},
        b"BT /F1 12 Tf 72 500 Td (stamped) Tj ET",
    );
    let broken = form(&mut doc, None, dictionary! {}, b"BT /F9 12 Tf (lost) Tj ET");
    let note = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(), 0.into(), 100.into(), 20.into()],"Resources"=>dictionary! {"Font"=>dictionary! {"F1"=>font}}},
        b"BT /F1 10 Tf 2 5 Td (comment) Tj ET".to_vec(),
    ));
    let check = form(
        &mut doc,
        None,
        dictionary! {"ZaDb"=>dingbats},
        b"BT /ZaDb 12 Tf (4) Tj ET",
    );
    let comment = doc.add_object(dictionary! {"Type"=>"Annot","Subtype"=>"FreeText","Rect"=>vec![300.into(), 600.into(), 400.into(), 620.into()],"AP"=>dictionary! {"N"=>note}});
    let box_field = doc.add_object(dictionary! {"Type"=>"Annot","Subtype"=>"Widget","FT"=>"Btn","Rect"=>vec![50.into(), 50.into(), 62.into(), 62.into()],"AS"=>"On","AP"=>dictionary! {"N"=>dictionary! {"On"=>check}}});
    // A text field's appearance naming a font of the form's default resources.
    let filled = doc.add_object(Stream::new(
        dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(), 0.into(), 100.into(), 20.into()]},
        b"/Tx BMC BT /Helv 10 Tf 2 5 Td (field) Tj ET EMC".to_vec(),
    ));
    let text_field = doc.add_object(dictionary! {"Type"=>"Annot","Subtype"=>"Widget","FT"=>"Tx","Rect"=>vec![300.into(), 500.into(), 400.into(), 520.into()],"AP"=>dictionary! {"N"=>filled}});
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! {"F1" => font},
        "XObject" => dictionary! {"Fm" => stamped, "Bad" => broken},
    });
    let stream = doc.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf 72 700 Td (page) Tj ET /Fm Do /Bad Do BT /F1 12 Tf 72 650 Td (after) Tj ET"
            .to_vec(),
    ));
    let page = doc.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Resources"=>resources,"Contents"=>stream,"MediaBox"=>page_box(),"Annots"=>vec![comment.into(), box_field.into(), text_field.into()]});
    doc.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
        ),
    );
    let catalog = doc.add_object(
        dictionary! {"Type"=>"Catalog","Pages"=>pages,"AcroForm"=>dictionary! {
            "Fields"=>vec![box_field.into(), text_field.into()],
            "DR"=>dictionary! {"Font"=>dictionary! {"Helv"=>font}},
        }},
    );
    doc.trailer.set("Root", catalog);
    doc.save(&path).unwrap();

    let source = Source::open(&path).unwrap();
    let values: Vec<_> = source.sheets()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cell| cell["value"].as_str().unwrap().to_owned())
        .collect();
    // Read down the page, whatever draws each text.
    assert_eq!(values, ["page", "after", "comment", "stamped", "field"]);
    // The form's text where its matrix moves it, the comment's in the
    // annotation's rectangle, measured from the top left, in the order the
    // page draws them.
    let places: Vec<[f64; 2]> = source.pdf_pages().unwrap().unwrap()[0]
        .places
        .iter()
        .map(|[x, y, _]| [*x, *y])
        .collect();
    assert_eq!(
        places,
        [
            [72.0, 92.0],
            [72.0, 192.0],
            [72.0, 142.0],
            [302.0, 187.0],
            [302.0, 287.0]
        ]
    );

    pdf_edit_cell(&path, "A2", "after", "edited").unwrap();
    let error = pdf_edit_cell(&path, "A4", "stamped", "edited").unwrap_err();
    assert!(error.contains("drawn by a Form XObject"), "{error}");
    let error = pdf_edit_cell(&path, "A3", "comment", "edited").unwrap_err();
    assert!(error.contains("drawn by an annotation"), "{error}");
}

/// The OCR layer of a scanned page is read but not rewritten: editing text
/// drawn invisibly would leave the page as it was.
#[test]
fn pdf_invisible_text_is_read_but_not_rewritten() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ocr.pdf");
    single_page_pdf(
        &path,
        helvetica("Helvetica"),
        b"BT /F1 12 Tf 3 Tr (scanned) Tj ET BT /F1 12 Tf 0 Tr (shown) Tj ET",
    );
    let source = Source::open(&path).unwrap();
    // Text laid invisibly where the page shows text is read apart from it.
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "scanned");
    assert_eq!(source.sheets()[0]["cells"][1]["value"], "shown");
    let error = pdf_edit(&path, "scanned", "edited").unwrap_err();
    assert!(error.contains("drawn invisibly"), "{error}");
    // Text render mode is part of the text state, restored by Q.
    let restored = temp.path().join("restored.pdf");
    single_page_pdf(
        &restored,
        helvetica("Helvetica"),
        b"BT /F1 12 Tf 0 Tr q 3 Tr Q (shown) Tj ET",
    );
    pdf_edit(&restored, "shown", "edited").unwrap();
}

/// A code missing from a ToUnicode map reads as one replacement character
/// without swallowing the characters after it, and a simple font's ToUnicode
/// map says what its codes mean even when the font also names an encoding.
#[test]
fn pdf_to_unicode_maps_are_read_code_by_code_and_preferred() {
    let temp = tempfile::tempdir().unwrap();
    let composite = temp.path().join("composite.pdf");
    page_with_font(
        &composite,
        |doc| {
            let map = to_unicode(doc, true, &[("0001", "0041"), ("0003", "0043")]);
            dictionary! {"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"Composite","Encoding"=>"Identity-H","ToUnicode"=>map}
        },
        b"BT /F1 12 Tf <000100020003> Tj ET",
    );
    let source = Source::open(&composite).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "A\u{fffd}C");

    let simple = temp.path().join("simple.pdf");
    page_with_font(
        &simple,
        |doc| {
            let map = to_unicode(doc, false, &[("41", "3042"), ("42", "3044")]);
            dictionary! {"Type"=>"Font","Subtype"=>"TrueType","BaseFont"=>"Mapped","Encoding"=>"WinAnsiEncoding","ToUnicode"=>map}
        },
        b"BT /F1 12 Tf (AB) Tj ET",
    );
    let source = Source::open(&simple).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "あい");
    pdf_edit(&simple, "あい", "いあ").unwrap();
}

/// A ToUnicode map naming characters by the digits of their code points, as
/// MuPDF writes those beyond the BMP, is read as PDF readers read it: one
/// character, and those after it for the codes of a range.
#[test]
fn pdf_to_unicode_maps_naming_code_points_are_read() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("points.pdf");
    page_with_font(
        &path,
        |doc| {
            let cmap = "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /T def \
1 begincodespacerange <0000> <FFFF> endcodespacerange 2 beginbfchar\n<0001> <1f110>\n<0002> <41>\nendbfchar \
3 beginbfrange\n<0003> <0004> <2000b>\n<0005> <0006> <3042>\n<0007> <0008> [<1f200> <0042>]\nendbfrange \
endcmap CMapName currentdict /CMap defineresource pop end end";
            let map = doc.add_object(Stream::new(dictionary! {}, cmap.as_bytes().to_vec()));
            dictionary! {"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"Composite","Encoding"=>"Identity-H","ToUnicode"=>map}
        },
        b"BT /F1 12 Tf <00010002000300040005000600070008> Tj ET",
    );
    let source = Source::open(&path).unwrap();
    assert_eq!(
        source.sheets()[0]["cells"][0]["value"],
        "\u{1f110}A\u{2000b}\u{2000c}あぃ\u{1f200}B"
    );
    assert!(!source.note().contains("Composite"), "{}", source.note());
}

/// A page stored on its side (/Rotate) is read as it is shown: its size,
/// its lines and its text turned, the text along level lines.
#[test]
fn a_turned_pdf_page_is_read_as_it_is_shown() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("turned.pdf");
    // Written up the stored page, which shows turned a quarter clockwise.
    single_page_pdf(
        &path,
        helvetica("Helvetica"),
        b"1 w 100 200 m 100 300 l S BT /F1 10 Tf 0 1 -1 0 120 200 Tm (Turned) Tj ET",
    );
    let turn = |degrees: i64| {
        let mut doc = Document::load(&path).unwrap();
        let page = doc.get_pages()[&1];
        doc.get_dictionary_mut(page).unwrap().set("Rotate", degrees);
        doc.save(&path).unwrap();
        let source = Source::open(&path).unwrap();
        let mut pages = source.pdf_pages().unwrap().unwrap();
        pages.remove(0)
    };
    let page = turn(90);
    assert_eq!((page.width, page.height), (792.0, 612.0));
    assert_eq!(page.paths[0].outline, "M200.00,100.00L300.00,100.00");
    let [x, y, _] = page.places[0];
    assert_eq!((x.round(), y.round()), (200.0, 120.0));
    assert!(page.turned.is_empty());
    // Turned the other way the same text runs right to left, upside down.
    let page = turn(270);
    assert_eq!((page.width, page.height), (792.0, 612.0));
    assert_eq!(page.paths[0].outline, "M592.00,512.00L492.00,512.00");
    assert_eq!(page.turned.len(), 1);
    let page = turn(0);
    assert_eq!((page.width, page.height), (612.0, 792.0));
    assert_eq!(page.paths[0].outline, "M100.00,592.00L100.00,492.00");
}

/// The lines a Form XObject paints are read where the page draws the form,
/// so that a table ruled in a form is read as a table.
#[test]
fn pdf_lines_of_forms_are_read_where_the_page_draws_them() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("form.pdf");
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(helvetica("Helvetica"));
    // A form that draws itself is read once.
    let form = doc.new_object_id();
    doc.objects.insert(
        form,
        Object::Stream(Stream::new(
            dictionary! {"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![0.into(),0.into(),100.into(),100.into()],
            "Matrix"=>vec![2.into(),0.into(),0.into(),2.into(),0.into(),0.into()],
            "Resources"=>dictionary!{"XObject"=>dictionary!{"X1"=>form}}},
            b"1 0 0 RG 0 0 m 50 0 l S /X1 Do".to_vec(),
        )),
    );
    let resources = doc.add_object(
        dictionary! {"Font" => dictionary! {"F1" => font}, "XObject" => dictionary! {"X1" => form}},
    );
    let stream = doc.add_object(Stream::new(
        dictionary! {},
        b"q 1 0 0 1 10 20 cm /X1 Do Q 0 0 m 5 0 l S".to_vec(),
    ));
    let page = doc.add_object(dictionary! {"Type"=>"Page","Parent"=>pages,"Resources"=>resources,"Contents"=>stream,"MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]});
    doc.objects.insert(
        pages,
        Object::Dictionary(
            dictionary! {"Type"=>"Pages","Kids"=>vec![Object::Reference(page)],"Count"=>1},
        ),
    );
    let catalog = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    doc.trailer.set("Root", catalog);
    doc.save(&path).unwrap();
    let source = Source::open(&path).unwrap();
    let pages = source.pdf_pages().unwrap().unwrap();
    let paths: Vec<_> = pages[0]
        .paths
        .iter()
        .map(|path| (path.outline.as_str(), path.stroke.as_deref()))
        .collect();
    assert_eq!(
        paths,
        [
            ("M10.00,772.00L110.00,772.00", Some("FF0000")),
            ("M0.00,792.00L5.00,792.00", Some("000000")),
        ]
    );
}

/// A character a ToUnicode map names for a glyph is read as the letters the
/// page shows: the ligature as an f and an i, a radical as the ideograph, a
/// bracket turned for a line written downwards as the bracket. What is
/// written back is written with the character the font knows where it does
/// not know the letters, and letters it knows no way are refused.
#[test]
fn pdf_characters_named_for_glyphs_are_read_as_letters_and_written_back() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("glyphs.pdf");
    // s, the ligature fi, x, a radical, a turned bracket: no f and no i.
    page_with_font(
        &path,
        |doc| {
            let map = to_unicode(
                doc,
                true,
                &[
                    ("0001", "0073"),
                    ("0002", "FB01"),
                    ("0003", "0078"),
                    ("0004", "2F8F"),
                    ("0005", "FE35"),
                ],
            );
            dictionary! {"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"Composite","Encoding"=>"Identity-H","ToUnicode"=>map}
        },
        b"BT /F1 12 Tf <00010002000300040005> Tj ET",
    );
    let source = Source::open(&path).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "sfix行（");

    let output = temp.path().join("glyphs.out.pdf");
    let change = json!({"sheet":"page-1","cell":"A1","before":"sfix行（","after":"x行fis（"});
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[change],
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let written = Source::open(&output).unwrap();
    assert_eq!(written.sheets()[0]["cells"][0]["value"], "x行fis（");
    // The codes of the radical and of the ligature, not of letters the
    // font has no glyph for.
    let doc = Document::load(&output).unwrap();
    let page = *doc.get_pages().values().next().unwrap();
    let content = String::from_utf8_lossy(&doc.get_page_content(page)).to_uppercase();
    assert!(content.contains("00030004000200010005"), "{content}");

    fs::remove_file(&output).unwrap();

    // An f alone has no glyph, nor a character that stands for it.
    let error = pdf_edit(&path, "sfix行（", "sfx行（").unwrap_err();
    assert!(!error.is_empty());
}

/// The half-width and proportional forms of the Unicode CMaps have Unicode
/// codes as the others do, so a composite font naming one needs no
/// ToUnicode map.
#[test]
fn pdf_half_width_unicode_cmaps_are_read_and_rewritten() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("half-width.pdf");
    let text: String = "日本語ABC"
        .encode_utf16()
        .map(|unit| format!("{unit:04X}"))
        .collect();
    single_page_pdf(
        &path,
        dictionary! {"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"Ryumin-Light","Encoding"=>"UniJIS-UCS2-HW-H"},
        format!("BT /F1 12 Tf <{text}> Tj ET").as_bytes(),
    );
    let source = Source::open(&path).unwrap();
    assert_eq!(source.sheets()[0]["cells"][0]["value"], "日本語ABC");
    pdf_edit(&path, "日本語ABC", "日本語XYZ").unwrap();
}

/// Text in a composite font whose codes no Unicode CMap or ToUnicode map
/// reads is left out of the page, and the note names the font, its CMap and
/// its object; the rest of the page is read and can be rewritten, keeping
/// that text as it is. A ToUnicode map of two-byte codes reads a font whose
/// CMap ARP does not know.
#[test]
fn pdf_text_in_unreadable_composite_fonts_is_left_out_and_named() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("cmap.pdf");
    page_with_fonts(
        &path,
        |doc| {
            let map = to_unicode(doc, true, &[("2422", "3042"), ("2424", "3044")]);
            vec![
                (
                    "F1",
                    dictionary! {"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"Ryumin-Light","Encoding"=>"90ms-RKSJ-H"},
                ),
                (
                    "F2",
                    dictionary! {"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"GothicBBB-Medium","Encoding"=>"H","ToUnicode"=>map},
                ),
                ("F3", helvetica("Helvetica")),
            ]
        },
        b"BT /F1 12 Tf <82A082A2> Tj /F2 12 Tf <24222424> Tj /F3 12 Tf (kept) Tj ET",
    );
    let source = Source::open(&path).unwrap();
    let cells = &source.sheets()[0]["cells"];
    assert_eq!(cells[0]["value"], "あいkept");
    assert_eq!(cells.as_array().unwrap().len(), 1);
    let note = source.note();
    assert!(
        note.contains(
            "1ページ（F1（BaseFont Ryumin-Light、Encoding 90ms-RKSJ-H、ToUnicodeなし、オブジェクト "
        ) && !note.contains("GothicBBB"),
        "{note}"
    );

    let output = path.with_extension("out.pdf");
    let change = json!({"sheet":"page-1","cell":"A1","before":"あいkept","after":"あいedit"});
    source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[change],
                formulas: &[],
                fonts: &[],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap();
    let doc = Document::load(&output).unwrap();
    let content = doc
        .get_and_decode_page_content(doc.get_pages()[&1])
        .unwrap();
    let shown: Vec<_> = content
        .operations
        .iter()
        .filter(|o| o.operator == "Tj")
        .map(|o| o.operands[0].as_str().unwrap().to_vec())
        .collect();
    assert_eq!(
        shown,
        [
            vec![0x82, 0xa0, 0x82, 0xa2],
            vec![0x24, 0x22, 0x24, 0x24],
            b"edit".to_vec()
        ]
    );
}

/// The order.pptx fixture with its first slide's XML changed by `edit`.
fn pptx_with_slide(path: &Path, edit: impl Fn(String) -> String) {
    use std::io::{Read, Write};
    let mut archive = zip::ZipArchive::new(fs::File::open(fixture("order.pptx")).unwrap()).unwrap();
    let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes).unwrap();
        if name == "ppt/slides/slide1.xml" {
            bytes = edit(String::from_utf8(bytes).unwrap()).into_bytes();
        }
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&bytes).unwrap();
    }
    writer.finish().unwrap();
}

/// A hidden slide is marked hidden, a table cell merged into its neighbor is
/// not shown, and an equation shape's picture fallback is not its text.
#[test]
fn pptx_hidden_slides_merged_cells_and_equation_fallbacks() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("shapes.pptx");
    pptx_with_slide(&path, |slide| {
        slide
            .replacen("<p:sld ", r#"<p:sld show="0" "#, 1)
            .replacen(
                "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Quantity</a:t>",
                r#"<a:tc hMerge="1"><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Quantity</a:t>"#,
                1,
            )
            .replacen(
                "<a:p><a:r><a:t>Synthetic order</a:t></a:r></a:p>",
                r#"<a:p><a:r><a:t>Synthetic order</a:t></a:r></a:p></p:txBody></p:sp><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" Requires="a14"><p:sp><p:nvSpPr><p:cNvPr id="9" name="Equation"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a14:m><m:oMathPara xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><m:oMath><m:r><m:t>x=1</m:t></m:r></m:oMath></m:oMathPara></a14:m></a:p></p:txBody></p:sp></mc:Choice><mc:Fallback><p:sp><p:nvSpPr><p:cNvPr id="9" name="Equation"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t> </a:t></a:r></a:p></p:txBody></p:sp></mc:Fallback></mc:AlternateContent><p:sp><p:nvSpPr><p:cNvPr id="10" name="After"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:p><a:r><a:t>after</a:t></a:r></a:p>"#,
                1,
            )
    });
    let source = Source::open(&path).unwrap();
    let slide = &source.sheets()[0];
    assert_eq!(slide["state"], "hidden");
    let values: Vec<_> = slide["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["value"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        values[..4],
        ["Synthetic order", "after", "Product", "Price"]
    );
}

/// PDF strings record the font they are drawn in: the font's name without a
/// subset prefix, the size the text and transformation matrices give the font
/// size, and the colour the render mode draws in. Fonts are read, not edited.
#[test]
fn pdf_strings_record_name_size_and_color_on_the_page() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fonts.pdf");
    single_page_pdf(
        &path,
        helvetica("ABCDEF+Helvetica"),
        b"q 0.5 0 0 0.5 0 0 cm BT /F1 24 Tf 1 0 0 1 72 700 Tm 1 0 0 rg (Red) Tj ET Q \
          BT /F1 12 Tf 2 0 0 2 72 600 Tm 0.2 0.4 0.6 0 k (Cmyk) Tj ET \
          BT /F1 10 Tf 72 500 Td 1 Tr 0 0 1 RG 0.5 g (Outline) Tj 0 Tr 0 -20 Td (Gray) Tj ET \
          /Pattern cs /P1 scn BT /F1 9 Tf 72 400 Td (Pattern) Tj ET \
          BT /F1 10 Tf 72 300 Td 1 0 0 rg (Mix) Tj /F1 8 Tf 0 0 1 rg (ed) Tj ET",
    );
    let source = Source::open(&path).unwrap();
    let fonts: Vec<_> = source.sheets()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|cell| (cell["value"].clone(), cell["font"].clone()))
        .collect();
    let font = |size: serde_json::Value, color: serde_json::Value| json!({"latin":"Helvetica","east_asian":"Helvetica","size":size,"color":color});
    assert_eq!(
        fonts,
        vec![
            (json!("Cmyk"), font(json!(24), json!("CC9966"))),
            (json!("Outline"), font(json!(10), json!("0000FF"))),
            (json!("Gray"), font(json!(10), json!("808080"))),
            // A pattern or other non-device colour is not resolved.
            (json!("Pattern"), font(json!(9), serde_json::Value::Null)),
            (json!("Red"), font(json!(12), json!("FF0000"))),
            // Strings of one text in different fonts: what they differ in
            // is mixed, with the value each shows on its characters.
            (
                json!("Mixed"),
                json!({"latin":"Helvetica","east_asian":"Helvetica","size":"mixed","color":"mixed","runs":[
                    {"size":10,"color":"FF0000","start":0,"end":3},
                    {"size":8,"color":"0000FF","start":3,"end":5},
                ]})
            ),
        ]
    );
    let error = source
        .patch(
            &temp.path().join("refused.pdf"),
            &Edits {
                operations: &[],
                changes: &[],
                formulas: &[],
                fonts: &[json!({"sheet":"page-1","cell":"A1","after":{"size":10}})],
                assets: &BTreeMap::new(),
            },
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("font edits"), "{error:#}");
}

#[test]
fn word_tables_spanning_or_nested_beyond_what_documents_hold_are_rejected() {
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    let paragraph = "<w:p><w:r><w:t>x</w:t></w:r></w:p>";
    let nested = format!(
        "{}{paragraph}{}",
        "<w:tbl><w:tr><w:tc>".repeat(40),
        "</w:tc></w:tr></w:tbl>".repeat(40)
    );
    for (table, message) in [
        (
            format!(
                r#"<w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="300000000"/></w:tcPr>{paragraph}</w:tc></w:tr></w:tbl>"#
            ),
            "invalid Word table grid value",
        ),
        (
            format!(
                r#"<w:tbl><w:tr><w:trPr><w:gridBefore w:val="300000000"/></w:trPr><w:tc>{paragraph}</w:tc></w:tr></w:tbl>"#
            ),
            "invalid Word table grid value",
        ),
        // Tables one within another deeper than documents nest them.
        (nested, "Word tables are nested deeper than 32"),
    ] {
        let document = format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{table}</w:body></w:document>"#
        );
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, content) in [
            (
                "_rels/.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
            ),
            ("word/document.xml", document.as_str()),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("table.docx");
        fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();
        let error = Source::open(&path).err().unwrap();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
}
