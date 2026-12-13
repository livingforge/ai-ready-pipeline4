//! The pictures, charts and odd parts of Word, PowerPoint and Excel
//! packages, as Office and other writers save them: each imports, and its
//! pictures are kept as assets.

use arp4_cli::{
    document_source::{Edits, Source},
    documents::Store,
    extraction::Extraction,
};
use serde_json::Value;
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const LABEL: &[u8] = include_bytes!("support/excel_corpus/assets/label.png");

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/document-roundtrip/fixtures")
        .join(name)
}

/// The fixture `name` with each part `edit` changes, then `added` parts
/// added (or replacing those of their names).
fn package_with(
    name: &str,
    edit: impl Fn(&str, String) -> String,
    added: &[(&str, Vec<u8>)],
) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(fs::File::open(fixture(name)).unwrap()).unwrap();
    let mut parts = std::collections::BTreeMap::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = vec![];
        entry.read_to_end(&mut bytes).unwrap();
        if name.ends_with(".xml") || name.ends_with(".rels") {
            bytes = edit(&name, String::from_utf8(bytes).unwrap()).into_bytes();
        }
        parts.insert(name, bytes);
    }
    for (name, bytes) in added {
        parts.insert((*name).to_owned(), bytes.clone());
    }
    let mut out = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, bytes) in parts {
        out.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(&bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// Imports `bytes` as `docs/<name>` of a new project, giving the store and
/// the extraction of its proposal.
fn imported(name: &str, bytes: &[u8]) -> (tempfile::TempDir, Store, Extraction) {
    let temp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(temp.path()).unwrap();
    let store = Store::init(&root, "docs").unwrap();
    fs::write(root.join("docs").join(name), bytes).unwrap();
    let result = store.import(Path::new(name)).unwrap();
    let proposal = Path::new(result["proposal"].as_str().unwrap());
    let extraction = arp4_cli::extraction::read(&proposal.join("extraction.json")).unwrap();
    (temp, store, extraction)
}

/// A slide picture, written in `p:pic`.
fn slide_picture(id: u32, embed: &str) -> String {
    format!(
        r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="{embed}"/></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm></p:spPr></p:pic>"#
    )
}

/// A slide with a chart, and a picture PowerPoint wrote twice in
/// `mc:AlternateContent` (the second for readers without the first's
/// features), imports with the chart's XML and one picture; so does the same
/// presentation saved with macros.
#[test]
fn slides_with_charts_and_pictures_in_alternate_content_import() {
    let picture = slide_picture(21, "rIdPic");
    let objects = format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="20" name="Chart"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rIdChart"/></a:graphicData></a:graphic></p:graphicFrame><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" Requires="a14">{picture}</mc:Choice><mc:Fallback>{picture}</mc:Fallback></mc:AlternateContent></p:spTree>"#
    );
    let presentation = package_with(
        "order.pptx",
        |name, text| match name {
            "ppt/slides/slide1.xml" => text.replace("</p:spTree>", &objects),
            "ppt/slides/_rels/slide1.xml.rels" => text.replace(
                "</Relationships>",
                &format!(
                    r#"<Relationship Id="rIdChart" Type="{REL}/chart" Target="../charts/chart1.xml"/><Relationship Id="rIdPic" Type="{REL}/image" Target="../media/image1.png"/></Relationships>"#
                ),
            ),
            "[Content_Types].xml" => text.replace(
                "<Default Extension=\"bin\"",
                "<Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"bin\"",
            ),
            _ => text,
        },
        &[
            ("ppt/media/image1.png", LABEL.to_vec()),
            ("ppt/vbaProject.bin", b"macros".to_vec()),
            (
                "ppt/charts/chart1.xml",
                br#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart><c:plotArea><c:barChart><c:ser><c:val><c:numRef><c:f>Sheet1!$B$2:$B$3</c:f></c:numRef></c:val></c:ser></c:barChart></c:plotArea></c:chart></c:chartSpace>"#.to_vec(),
            ),
        ],
    );
    for name in ["charted.pptx", "charted.pptm"] {
        let (_temp, _store, extraction) = imported(name, &presentation);
        let charts: Vec<_> = extraction["chart_parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chart| chart["part"].clone())
            .collect();
        assert_eq!(charts, ["ppt/charts/chart1.xml"], "{name}");
        assert_eq!(extraction["assets"].as_array().unwrap().len(), 1, "{name}");
        let pictures = extraction.sheets[0]["drawings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["kind"] == "picture")
            .count();
        assert_eq!(pictures, 1, "{name}");
    }
    // Text edited in the macro-enabled one is written with its macros kept.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("charted.pptm");
    fs::write(&path, &presentation).unwrap();
    let output = temp.path().join("out.pptm");
    let change = serde_json::json!({"sheet":"slide-1","cell":"A1","before":"Synthetic order","after":"edited"});
    Source::open(&path)
        .unwrap()
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[change],
                formulas: &[],
                fonts: &[],
                assets: &std::collections::BTreeMap::new(),
            },
        )
        .unwrap();
    let mut written = zip::ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
    let mut macros = vec![];
    written
        .by_name("ppt/vbaProject.bin")
        .unwrap()
        .read_to_end(&mut macros)
        .unwrap();
    assert_eq!(macros, b"macros");
    assert_eq!(
        Source::open(&output).unwrap().sheets()[0]["cells"][0]["value"],
        "edited"
    );
}

/// A sheet's pictures whose image part is missing, or whose embedding names
/// a file outside the package, as a damaged file has, are pictures without
/// an image: the rest of the workbook imports.
#[test]
fn workbook_pictures_without_their_image_parts_import() {
    let picture = |id: u32, embed: &str| {
        format!(
            r#"<xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{id}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="914400" cy="457200"/><xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="Picture {id}"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="{embed}"/></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:oneCellAnchor>"#
        )
    };
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}">{}{}</xdr:wsDr>"#,
        picture(1, "rIdMissing"),
        picture(2, "rIdOutside")
    );
    let book = package_with(
        "order.xlsx",
        |name, text| match name {
            "xl/worksheets/sheet1.xml" => text.replace(
                "</worksheet>",
                &format!(r#"<drawing xmlns:r="{REL}" r:id="rIdDrawing"/></worksheet>"#),
            ),
            _ => text,
        },
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdDrawing" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#).into_bytes(),
            ),
            ("xl/drawings/drawing1.xml", drawing.into_bytes()),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdMissing" Type="{REL}/image" Target="../media/missing.png"/><Relationship Id="rIdOutside" Type="{REL}/image" Target="file:///C:/nowhere/picture.png" TargetMode="External"/></Relationships>"#).into_bytes(),
            ),
        ],
    );
    let (_temp, _store, extraction) = imported("damaged.xlsx", &book);
    assert!(extraction["assets"].as_array().unwrap().is_empty());
    let pictures: Vec<_> = extraction.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "picture")
        .map(|d| d["image"].clone())
        .collect();
    assert_eq!(pictures, [Value::Null, Value::Null]);
}

/// A slide picture of an SVG written with no PNG beside it, as PowerPoint
/// 365 writes one, keeps the SVG as its image.
#[test]
fn a_slide_svg_picture_without_a_png_is_kept() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
    let picture = r#"<p:pic><p:nvPicPr><p:cNvPr id="21" name="Icon"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip><a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rIdSvg"/></a:ext></a:extLst></a:blip></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm></p:spPr></p:pic></p:spTree>"#;
    let presentation = package_with(
        "order.pptx",
        |name, text| {
            match name {
            "ppt/slides/slide1.xml" => text.replace("</p:spTree>", picture),
            "ppt/slides/_rels/slide1.xml.rels" => text.replace(
                "</Relationships>",
                &format!(
                    r#"<Relationship Id="rIdSvg" Type="{REL}/image" Target="../media/image1.svg"/></Relationships>"#
                ),
            ),
            _ => text,
        }
        },
        &[("ppt/media/image1.svg", svg.to_vec())],
    );
    let (_temp, _store, extraction) = imported("icon.pptx", &presentation);
    let pictures: Vec<_> = extraction.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "picture")
        .map(|d| d["image"]["part"].clone())
        .collect();
    assert_eq!(pictures, ["ppt/media/image1.svg"]);
    assert_eq!(extraction["assets"].as_array().unwrap().len(), 1);
}

/// A picture placed in a cell (Excel's Place in Cell), whose value is a rich
/// value outside the cell, is a picture over the cell with its image saved;
/// the cell is no longer named as one whose value is not read.
#[test]
fn a_picture_placed_in_a_cell_is_a_picture_over_the_cell() {
    const RD: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata";
    let book = package_with(
        "order.xlsx",
        |name, text| match name {
            "xl/worksheets/sheet1.xml" => {
                let replaced = text.replacen(
                    "</row>",
                    r#"<c r="H1" t="e" vm="1"><v>#VALUE!</v></c></row>"#,
                    1,
                );
                assert_ne!(replaced, text);
                replaced
            }
            "xl/_rels/workbook.xml.rels" => text.replace(
                "</Relationships>",
                &format!(
                    r#"<Relationship Id="rIdM" Type="{REL}/sheetMetadata" Target="metadata.xml"/><Relationship Id="rIdV" Type="http://schemas.microsoft.com/office/2017/06/relationships/rdRichValue" Target="richData/rdrichvalue.xml"/><Relationship Id="rIdS" Type="http://schemas.microsoft.com/office/2017/06/relationships/rdRichValueStructure" Target="richData/rdrichvaluestructure.xml"/><Relationship Id="rIdR" Type="http://schemas.microsoft.com/office/2022/10/relationships/richValueRel" Target="richData/richValueRel.xml"/></Relationships>"#
                ),
            ),
            _ => text,
        },
        &[
            (
                "xl/metadata.xml",
                format!(r#"<metadata xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:xlrd="{RD}"><metadataTypes count="1"><metadataType name="XLRICHVALUE" minSupportedVersion="120000"/></metadataTypes><futureMetadata name="XLRICHVALUE" count="1"><bk><extLst><ext uri="{{3e2802c4-a4d2-4d8b-9148-e3be6c30e623}}"><xlrd:rvb i="0"/></ext></extLst></bk></futureMetadata><valueMetadata count="1"><bk><rc t="1" v="0"/></bk></valueMetadata></metadata>"#).into_bytes(),
            ),
            (
                "xl/richData/rdrichvalue.xml",
                format!(r#"<rvData xmlns="{RD}" count="1"><rv s="0"><v>0</v><v>5</v></rv></rvData>"#).into_bytes(),
            ),
            (
                "xl/richData/rdrichvaluestructure.xml",
                format!(r#"<rvStructures xmlns="{RD}" count="1"><s t="_localImage"><k n="_rvRel:LocalImageIdentifier" t="i"/><k n="CalcOrigin" t="i"/></s></rvStructures>"#).into_bytes(),
            ),
            (
                "xl/richData/richValueRel.xml",
                format!(r#"<richValueRels xmlns="http://schemas.microsoft.com/office/spreadsheetml/2022/richvaluerel" xmlns:r="{REL}"><rel r:id="rId1"/></richValueRels>"#).into_bytes(),
            ),
            (
                "xl/richData/_rels/richValueRel.xml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/image" Target="../media/image1.png"/></Relationships>"#).into_bytes(),
            ),
            ("xl/media/image1.png", LABEL.to_vec()),
        ],
    );
    let (_temp, _store, extraction) = imported("placed.xlsx", &book);
    let pictures: Vec<_> = extraction.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"] == "picture")
        .map(|d| (d["anchor"].clone(), d["image"]["asset"].clone()))
        .collect();
    assert_eq!(
        pictures,
        [(
            serde_json::json!({"kind":"twoCellAnchor","from":{"col":7,"row":0},"to":{"col":8,"row":1}}),
            serde_json::json!("image-001.png")
        )]
    );
    assert_eq!(extraction["assets"].as_array().unwrap().len(), 1);
    let note = extraction["findings"][0]["message"].as_str().unwrap();
    assert!(!note.contains("H1"), "{note}");
}

/// A one-pixel gray PNG of `gray`: images told apart by their bytes.
fn png(gray: u8) -> Vec<u8> {
    use flate2::{Compression, Crc, write::ZlibEncoder};
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(data);
        let mut crc = Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend(crc.sum().to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]);
    let mut encoder = ZlibEncoder::new(vec![], Compression::default());
    encoder.write_all(&[0, gray]).unwrap();
    chunk(&mut out, b"IDAT", &encoder.finish().unwrap());
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The pictures a slide shows apart from its pictures (its background, a
/// shape it fills with a picture, those of the layout and master it uses)
/// are kept: the shape's as the shape's image, the others as assets of no
/// object.
#[test]
fn slide_backgrounds_fills_layouts_and_masters_keep_their_pictures() {
    let picture = |id: u32, embed: &str| slide_picture(id, embed);
    let fill = r#"<p:sp><p:nvSpPr><p:cNvPr id="30" name="Filled"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:blipFill><a:blip r:embed="rIdFill"/><a:stretch><a:fillRect/></a:stretch></a:blipFill></p:spPr></p:sp></p:spTree>"#;
    let background = r#"<p:cSld><p:bg><p:bgPr><a:blipFill><a:blip r:embed="rIdBack"/><a:stretch><a:fillRect/></a:stretch></a:blipFill><a:effectLst/></p:bgPr></p:bg>"#;
    let image_rel = |id: &str, target: &str| {
        format!(
            r#"<Relationship Id="{id}" Type="{REL}/image" Target="../media/{target}"/></Relationships>"#
        )
    };
    let layout_picture = picture(40, "rIdLogo") + "</p:spTree>";
    let master_picture = picture(50, "rIdMark") + "</p:spTree>";
    let presentation = package_with(
        "order.pptx",
        |name, text| match name {
            "ppt/slides/slide1.xml" => text
                .replacen("<p:cSld>", background, 1)
                .replace("</p:spTree>", fill),
            "ppt/slides/_rels/slide1.xml.rels" => text.replace(
                "</Relationships>",
                &(image_rel("rIdBack", "back.png").replace("</Relationships>", "")
                    + &image_rel("rIdFill", "fill.png")),
            ),
            "ppt/slideLayouts/slideLayout6.xml" => text.replace("</p:spTree>", &layout_picture),
            "ppt/slideLayouts/_rels/slideLayout6.xml.rels" => {
                text.replace("</Relationships>", &image_rel("rIdLogo", "logo.png"))
            }
            "ppt/slideMasters/slideMaster1.xml" => text.replacen("</p:spTree>", &master_picture, 1),
            "ppt/slideMasters/_rels/slideMaster1.xml.rels" => {
                text.replace("</Relationships>", &image_rel("rIdMark", "mark.png"))
            }
            _ => text,
        },
        &[
            ("ppt/media/back.png", png(10)),
            ("ppt/media/fill.png", png(20)),
            ("ppt/media/logo.png", png(30)),
            ("ppt/media/mark.png", png(40)),
            // A picture of a layout no slide uses is not shown.
            ("ppt/media/unused.png", png(50)),
        ],
    );
    let (_temp, _store, extraction) = imported("framed.pptx", &presentation);
    assert_eq!(extraction["assets"].as_array().unwrap().len(), 4);
    let filled: Vec<_> = extraction.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["name"] == "Filled")
        .map(|d| (d["kind"].clone(), d["image"]["part"].clone()))
        .collect();
    assert_eq!(
        filled,
        [(
            serde_json::json!("shape"),
            serde_json::json!("ppt/media/fill.png")
        )]
    );
}

/// The pictures a sheet shows apart from its drawings (its background, the
/// picture of its printed header) are assets of no object, named after its
/// drawings' pictures; a shape filled with a picture has it as its image.
#[test]
fn sheet_backgrounds_headers_charts_and_fills_keep_their_pictures() {
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}"><xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="914400" cy="457200"/><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="2" name="Filled"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:blipFill><a:blip r:embed="rIdFill"/><a:stretch><a:fillRect/></a:stretch></a:blipFill></xdr:spPr></xdr:sp><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#
    );
    let vml = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office"><v:shape id="CH" o:spid="_x0000_s1025" type="#_x0000_t75" style="width:100pt;height:20pt"><v:imagedata o:relid="rIdHead" o:title="logo"/></v:shape></xml>"##;
    let book = package_with(
        "order.xlsx",
        |name, text| match name {
            "xl/worksheets/sheet1.xml" => text.replace(
                "</worksheet>",
                &format!(r#"<drawing xmlns:r="{REL}" r:id="rIdDrawing"/><legacyDrawingHF xmlns:r="{REL}" r:id="rIdHF"/><picture xmlns:r="{REL}" r:id="rIdBack"/></worksheet>"#),
            ),
            _ => text,
        },
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdDrawing" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/><Relationship Id="rIdHF" Type="{REL}/vmlDrawing" Target="../drawings/vmlDrawingHF1.vml"/><Relationship Id="rIdBack" Type="{REL}/image" Target="../media/back.png"/></Relationships>"#).into_bytes(),
            ),
            ("xl/drawings/drawing1.xml", drawing.into_bytes()),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdFill" Type="{REL}/image" Target="../media/fill.png"/></Relationships>"#).into_bytes(),
            ),
            ("xl/drawings/vmlDrawingHF1.vml", vml.as_bytes().to_vec()),
            (
                "xl/drawings/_rels/vmlDrawingHF1.vml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdHead" Type="{REL}/image" Target="../media/head.png"/></Relationships>"#).into_bytes(),
            ),
            ("xl/media/back.png", png(10)),
            ("xl/media/fill.png", png(20)),
            ("xl/media/head.png", png(30)),
        ],
    );
    let (_temp, _store, extraction) = imported("framed.xlsx", &book);
    let assets: Vec<_> = extraction["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(assets, ["image-001.png", "image-002.png", "image-003.png"]);
    let filled: Vec<_> = extraction.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["kind"].clone(), d["image"]["asset"].clone()))
        .collect();
    assert_eq!(
        filled,
        [(
            serde_json::json!("shape"),
            serde_json::json!("image-001.png")
        )]
    );
}

/// A Word image its document names outside the media folder is kept; an
/// SVG picture kept with the PNG Word draws of it is one picture, the PNG, as
/// is a copy of a picture kept twice.
#[test]
fn word_images_outside_the_media_folder_and_svg_pictures_are_kept_once() {
    let drawing = r#"<w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="Icon"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="1" name="Icon"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdPng"><a:extLst><a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rIdSvg"/></a:ext></a:extLst></a:blip></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
    let document = package_with(
        "order.docx",
        |name, text| {
            match name {
            "word/document.xml" => {
                let replaced = text.replacen("</w:p>", drawing, 1);
                assert_ne!(replaced, text);
                if replaced.contains("xmlns:r=") {
                    replaced
                } else {
                    replaced.replacen("<w:document ", &format!(r#"<w:document xmlns:r="{REL}" "#), 1)
                }
            }
            "word/_rels/document.xml.rels" => text.replace(
                "</Relationships>",
                &format!(r#"<Relationship Id="rIdPng" Type="{REL}/image" Target="media/image1.png"/><Relationship Id="rIdSvg" Type="{REL}/image" Target="media/image2.svg"/><Relationship Id="rIdPhoto" Type="{REL}/image" Target="pictures/photo.png"/></Relationships>"#),
            ),
            _ => text,
        }
        },
        &[
            ("word/media/image1.png", png(10)),
            ("word/media/image2.svg", svg.to_vec()),
            // A copy Word keeps for older readers is the same picture.
            ("word/media/image3.png", png(10)),
            ("word/pictures/photo.png", png(20)),
        ],
    );
    let (_temp, _store, extraction) = imported("pictured.docx", &document);
    let assets: Vec<_> = extraction["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["path"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(assets, ["image-001.png", "image-002.png"]);
}

/// A metafile picture (an EMF as large as a picture or as a cell, a WMF), as
/// Office keeps a picture pasted from Excel, PowerPoint or Visio, is drawn by
/// Windows and read by OCR; an SVG picture by its text.
#[test]
#[ignore = "requires Windows OCR"]
fn native_ocr_reads_metafile_and_svg_pictures() {
    let pictures: [(&str, &[u8]); 4] = [
        ("image-001.emf", include_bytes!("support/office/label.emf")),
        ("image-002.wmf", include_bytes!("support/office/label.wmf")),
        (
            "image-003.emf",
            include_bytes!("support/office/small-label.emf"),
        ),
        (
            "image-004.svg",
            br#"<svg xmlns="http://www.w3.org/2000/svg"><text>PUMP-03</text></svg>"#,
        ),
    ];
    for (name, bytes) in pictures {
        let result = arp4_cli::ocr::recognize(name, bytes);
        assert_eq!(result["status"], "available", "{name}: {result}");
        // OCR may read a letter of small text in the other case.
        assert!(
            result["text"]
                .as_str()
                .unwrap()
                .to_uppercase()
                .contains("PUMP-03"),
            "{name}: {result}"
        );
    }
}

/// A picture of a ruled table, drawn by Windows from a metafile made here:
/// a heading over three columns and rows. Its words are read as the cells
/// of the table the picture rules, each with where it stands.
#[test]
#[ignore = "requires Windows OCR"]
#[cfg(windows)]
fn native_ocr_reads_a_ruled_table_as_rows_and_columns() {
    use windows::{
        Win32::{
            Foundation::RECT,
            Graphics::Gdi::{
                CloseEnhMetaFile, CreateEnhMetaFileW, CreateFontIndirectW, DeleteEnhMetaFile,
                DeleteObject, GetEnhMetaFileBits, HGDIOBJ, LOGFONTW, LineTo, MoveToEx,
                SelectObject, TextOutW,
            },
        },
        core::PCWSTR,
    };
    let (columns, rows) = ([20, 200, 380, 560], [60, 110, 160, 210]);
    let words = [
        ["CODE", "NAME", "COUNT"],
        ["PUMP-03", "VALVE", "120"],
        ["TANK-07", "FILTER", "300"],
    ];
    let bytes = unsafe {
        // The frame in hundredths of a millimeter: 160 by 60 mm.
        let frame = RECT {
            left: 0,
            top: 0,
            right: 16000,
            bottom: 6000,
        };
        let dc = CreateEnhMetaFileW(None, PCWSTR::null(), Some(&frame), PCWSTR::null());
        let mut face = LOGFONTW {
            lfHeight: -26,
            lfWeight: 400,
            ..Default::default()
        };
        for (to, from) in face.lfFaceName.iter_mut().zip("Arial".encode_utf16()) {
            *to = from;
        }
        let font = CreateFontIndirectW(&face);
        let previous = SelectObject(dc, HGDIOBJ::from(font));
        let text = |x: i32, y: i32, text: &str| {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let _ = TextOutW(dc, x, y, &wide);
        };
        text(20, 12, "PARTS LIST");
        for y in rows {
            let _ = MoveToEx(dc, columns[0], y, None);
            let _ = LineTo(dc, columns[3], y);
        }
        for x in columns {
            let _ = MoveToEx(dc, x, rows[0], None);
            let _ = LineTo(dc, x, rows[3]);
        }
        for (row, cells) in words.iter().enumerate() {
            for (column, word) in cells.iter().enumerate() {
                text(columns[column] + 14, rows[row] + 10, word);
            }
        }
        SelectObject(dc, previous);
        let _ = DeleteObject(HGDIOBJ::from(font));
        let metafile = CloseEnhMetaFile(dc);
        let mut bytes = vec![0u8; GetEnhMetaFileBits(metafile, None) as usize];
        GetEnhMetaFileBits(metafile, Some(&mut bytes));
        let _ = DeleteEnhMetaFile(Some(metafile));
        bytes
    };
    let result = arp4_cli::ocr::recognize("image-001.emf", &bytes);
    assert_eq!(result["status"], "available", "{result}");
    let layout = &result["layout"];
    assert_eq!(
        layout["tables"],
        serde_json::json!([{"name":"table-1","range":"A2:C4","totals_rows":0}]),
        "{result}"
    );
    // The words in the order they are read, a row a line and its cells a
    // tab apart. OCR may misread a letter of a word; these it reads.
    let lines: Vec<Vec<&str>> = result["text"]
        .as_str()
        .unwrap()
        .lines()
        .map(|line| line.split('\t').collect())
        .collect();
    assert_eq!(lines.len(), 4, "{result}");
    assert_eq!(lines[0].len(), 1, "{result}");
    assert_eq!(lines[1], ["CODE", "NAME", "COUNT"], "{result}");
    assert_eq!(lines[2], ["PUMP-03", "VALVE", "120"], "{result}");
    assert_eq!(lines[3][1..], ["FILTER", "300"], "{result}");
    let cells = layout["cells"].as_array().unwrap();
    let addresses: Vec<&str> = cells
        .iter()
        .map(|cell| cell["address"].as_str().unwrap())
        .collect();
    assert_eq!(
        addresses,
        ["A1", "A2", "B2", "C2", "A3", "B3", "C3", "A4", "B4", "C4"],
        "{result}"
    );
    let valve = cells.iter().find(|cell| cell["address"] == "B3").unwrap();
    assert_eq!(valve["text"], "VALVE");
    // Where each word stands in the picture as it was read: right of the
    // word before it on its row, and under the one above it.
    let place = |address: &str| -> Vec<i64> {
        let cell = cells
            .iter()
            .find(|cell| cell["address"] == address)
            .unwrap();
        cell["box"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_i64().unwrap())
            .collect()
    };
    let (code, valve, above) = (place("A3"), place("B3"), place("B2"));
    assert!(valve[0] > code[0] + code[2], "{result}");
    assert!(valve[1] > above[1] + above[3], "{result}");
    let size = layout["size"].as_array().unwrap();
    assert!(valve[0] + valve[2] < size[0].as_i64().unwrap(), "{result}");
}

/// A picture linked to a file outside the document, not kept in it, is
/// named in the extraction's note: a slide's by its slide and name, a Word
/// document's by the file it links to.
#[test]
fn pictures_linked_outside_the_document_are_named() {
    let linked = r#"<p:pic><p:nvPicPr><p:cNvPr id="21" name="Linked"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:link="rIdLink"/></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm></p:spPr></p:pic></p:spTree>"#;
    let external = |id: &str| {
        format!(
            r#"<Relationship Id="{id}" Type="{REL}/image" Target="file:///C:/shared/plan%20view.png" TargetMode="External"/></Relationships>"#
        )
    };
    let presentation = package_with(
        "order.pptx",
        |name, text| match name {
            "ppt/slides/slide1.xml" => text.replace("</p:spTree>", linked),
            "ppt/slides/_rels/slide1.xml.rels" => {
                text.replace("</Relationships>", &external("rIdLink"))
            }
            _ => text,
        },
        &[],
    );
    let (_temp, _store, extraction) = imported("linked.pptx", &presentation);
    let note = extraction["findings"][0]["message"].as_str().unwrap();
    assert!(note.contains("slide-1の「Linked」"), "{note}");

    let drawing = r#"<w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="Plan"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="1" name="Plan"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:link="rIdLink"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let document = package_with(
        "order.docx",
        |name, text| match name {
            "word/document.xml" => {
                let replaced = text.replacen("</w:p>", drawing, 1);
                if replaced.contains("xmlns:r=") {
                    replaced
                } else {
                    replaced.replacen(
                        "<w:document ",
                        &format!(r#"<w:document xmlns:r="{REL}" "#),
                        1,
                    )
                }
            }
            "word/_rels/document.xml.rels" => {
                text.replace("</Relationships>", &external("rIdLink"))
            }
            _ => text,
        },
        &[],
    );
    let (_temp, _store, extraction) = imported("linked.docx", &document);
    let note = extraction["findings"][0]["message"].as_str().unwrap();
    assert!(note.contains("plan view.png"), "{note}");
}

const DIAGRAM_DATA: &str = r#"<dgm:dataModel xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><dgm:ptLst><dgm:pt modelId="0" type="doc"><dgm:t><a:p><a:r><a:t>the document</a:t></a:r></a:p></dgm:t></dgm:pt><dgm:pt modelId="1"><dgm:t><a:bodyPr/><a:p><a:r><a:t>STEP-A</a:t></a:r></a:p></dgm:t></dgm:pt><dgm:pt modelId="2" type="parTrans"><dgm:t><a:p><a:r><a:t>link</a:t></a:r></a:p></dgm:t></dgm:pt><dgm:pt modelId="3"><dgm:t><a:p><a:r><a:t>STEP-B</a:t></a:r></a:p></dgm:t></dgm:pt></dgm:ptLst></dgm:dataModel>"#;
const CHART_TITLED: &str = r#"<c:chartSpace xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><c:chart><c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>TITLE-C</a:t></a:r></a:p></c:rich></c:tx></c:title><c:plotArea><c:barChart/></c:plotArea></c:chart></c:chartSpace>"#;

/// The text of a SmartArt graphic (its nodes) and the title of a chart are
/// read: in a Word paragraph, as text Word draws, which is not edited; on a
/// slide and a sheet, as the text of the object.
#[test]
fn smartart_text_and_chart_titles_are_read() {
    let graphics = r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="914400" cy="457200"/><wp:docPr id="7" name="Steps"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:relIds xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" r:dm="rIdDm" r:lo="rIdLo" r:qs="rIdQs" r:cs="rIdCs"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:p><w:r><w:t>Before the chart.</w:t></w:r><w:r><w:drawing><wp:inline xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="914400" cy="457200"/><wp:docPr id="8" name="Chart"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rIdChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body>"#;
    let document = package_with(
        "order.docx",
        |name, text| {
            match name {
            "word/document.xml" => {
                let replaced = text.replacen("</w:body>", graphics, 1);
                let replaced = if replaced.contains("<w:sectPr") {
                    // Kept before the section properties, which end the body.
                    let at = replaced.rfind("<w:sectPr").unwrap();
                    let end = replaced.find(graphics).unwrap();
                    let moved = &replaced[end..end + graphics.len() - "</w:body>".len()];
                    format!("{}{}{}</w:body>{}", &replaced[..at], moved, &replaced[at..end], &replaced[end + graphics.len()..])
                } else {
                    replaced
                };
                if replaced.contains("xmlns:r=") {
                    replaced
                } else {
                    replaced.replacen("<w:document ", &format!(r#"<w:document xmlns:r="{REL}" "#), 1)
                }
            }
            "word/_rels/document.xml.rels" => text.replace(
                "</Relationships>",
                &format!(r#"<Relationship Id="rIdDm" Type="{REL}/diagramData" Target="diagrams/data1.xml"/><Relationship Id="rIdChart" Type="{REL}/chart" Target="charts/chart1.xml"/></Relationships>"#),
            ),
            _ => text,
        }
        },
        &[
            ("word/diagrams/data1.xml", DIAGRAM_DATA.as_bytes().to_vec()),
            ("word/charts/chart1.xml", CHART_TITLED.as_bytes().to_vec()),
        ],
    );
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("graphics.docx");
    fs::write(&path, &document).unwrap();
    let source = Source::open(&path).unwrap();
    let cells: Vec<(String, String)> = source.sheets()[0]["cells"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["address"].as_str().unwrap().to_owned(),
                c["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let (steps, _) = cells
        .iter()
        .find(|(_, v)| v == "STEP-A\nSTEP-B")
        .expect("SmartArt text");
    assert!(
        cells.iter().any(|(_, v)| v == "Before the chart.\nTITLE-C"),
        "{cells:?}"
    );
    let output = temp.path().join("out.docx");
    let change = serde_json::json!({"sheet":"document","cell":steps,"before":"STEP-A\nSTEP-B","after":"STEP-X\nSTEP-B"});
    let error = source
        .patch(
            &output,
            &Edits {
                operations: &[],
                changes: &[change],
                formulas: &[],
                fonts: &[],
                assets: &std::collections::BTreeMap::new(),
            },
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("draws itself"), "{error}");

    // On a slide, the text of the objects.
    let frames = r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="20" name="Steps"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/diagram"><dgm:relIds xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram" r:dm="rIdDm" r:lo="rIdLo" r:qs="rIdQs" r:cs="rIdCs"/></a:graphicData></a:graphic></p:graphicFrame><p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="21" name="Chart"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rIdChart"/></a:graphicData></a:graphic></p:graphicFrame></p:spTree>"#;
    let presentation = package_with(
        "order.pptx",
        |name, text| {
            match name {
            "ppt/slides/slide1.xml" => text.replace("</p:spTree>", frames),
            "ppt/slides/_rels/slide1.xml.rels" => text.replace(
                "</Relationships>",
                &format!(r#"<Relationship Id="rIdDm" Type="{REL}/diagramData" Target="../diagrams/data1.xml"/><Relationship Id="rIdChart" Type="{REL}/chart" Target="../charts/chart1.xml"/></Relationships>"#),
            ),
            _ => text,
        }
        },
        &[
            ("ppt/diagrams/data1.xml", DIAGRAM_DATA.as_bytes().to_vec()),
            ("ppt/charts/chart1.xml", CHART_TITLED.as_bytes().to_vec()),
        ],
    );
    let (_temp, _store, extraction) = imported("graphics.pptx", &presentation);
    let texts: Vec<_> = extraction.sheets[0]["drawings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["name"] == "Steps" || d["name"] == "Chart")
        .map(|d| d["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts, ["STEP-A\nSTEP-B", "TITLE-C"]);

    // On a sheet, a chart's title is its frame's text, which is not edited.
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}"><xdr:oneCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="914400" cy="457200"/><xdr:graphicFrame><xdr:nvGraphicFramePr><xdr:cNvPr id="2" name="Chart"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rIdChart"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:oneCellAnchor></xdr:wsDr>"#
    );
    let book = package_with(
        "order.xlsx",
        |name, text| match name {
            "xl/worksheets/sheet1.xml" => text.replace(
                "</worksheet>",
                &format!(r#"<drawing xmlns:r="{REL}" r:id="rIdDrawing"/></worksheet>"#),
            ),
            _ => text,
        },
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdDrawing" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#).into_bytes(),
            ),
            ("xl/drawings/drawing1.xml", drawing.into_bytes()),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="rIdChart" Type="{REL}/chart" Target="../charts/chart1.xml"/></Relationships>"#).into_bytes(),
            ),
            ("xl/charts/chart1.xml", CHART_TITLED.as_bytes().to_vec()),
        ],
    );
    let (_temp, store, extraction) = imported("graphics.xlsx", &book);
    let chart = &extraction.sheets[0]["drawings"][0];
    assert_eq!(chart["text"], "TITLE-C");
    assert!(chart["font"].is_null());
    // The body holds no editable text of the chart.
    let content = store.root.join(".arp/changes/graphics.xlsx/content");
    let bodies: Vec<String> = fs::read_dir(&content)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(!bodies.is_empty());
    let body = bodies.join(
        "
",
    );
    assert!(!body.contains("TITLE-C"), "{body}");
}
