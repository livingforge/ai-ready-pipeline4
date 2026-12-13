//! A new Word document of a document's content: its pages as headed
//! sections, text as paragraphs, tables as Word tables with the value of a
//! category merged down the records it heads, and the pictures kept as
//! PNG, JPEG or GIF in their places.
use super::package::{self, Package, escape};
use super::{Block, Diagram, Document, Line, Losses, Picture, Table, plain};
use anyhow::Result;
use std::fmt::Write as _;
use std::path::Path;

const NAMESPACES: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;

/// The width between the margins of the paper, in twentieths of a point:
/// A4 upright with margins of 25 mm.
const TEXT_WIDTH: u32 = 9070;
/// English Metric Units in a twentieth of a point.
const EMU: u64 = 635;

/// What the body of the document collects as it is written.
struct Body<'a> {
    xml: String,
    records: &'a Path,
    /// The images held, each its part name under `word/` and its bytes.
    media: Vec<(String, Vec<u8>)>,
    /// The extensions and content types of the images held.
    kinds: Vec<(&'static str, &'static str)>,
    losses: &'a mut Losses,
}

/// The Word document of `document`, its images read from `records`.
pub(super) fn write(document: &Document, records: &Path, losses: &mut Losses) -> Result<Vec<u8>> {
    let mut body = Body {
        xml: String::new(),
        records,
        media: vec![],
        kinds: vec![],
        losses,
    };
    let name = document
        .source
        .rsplit('/')
        .next()
        .unwrap_or(&document.source);
    body.paragraph(name, Some("Title"), "");
    for page in &document.pages {
        if document.pages.len() > 1 || page.hidden {
            let hidden = if page.hidden { "（非表示）" } else { "" };
            body.paragraph(&format!("{}{hidden}", page.label), Some("Heading1"), "");
        }
        for block in &page.blocks {
            body.block(block);
        }
    }
    let Body {
        xml, media, kinds, ..
    } = body;
    let mut package = Package::default();
    let mut types = String::from(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>"#,
    );
    for (extension, content_type) in &kinds {
        let _ = write!(
            types,
            r#"<Default Extension="{extension}" ContentType="{content_type}"/>"#
        );
    }
    types.push_str(r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#);
    package.xml("[Content_Types].xml", &types);
    package.relationships(
        "_rels/.rels",
        &[("rId1".into(), "officeDocument", "word/document.xml".into())],
    );
    package.xml(
        "word/document.xml",
        &format!(
            r#"<w:document {NAMESPACES}><w:body>{xml}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1418" w:right="1418" w:bottom="1418" w:left="1418" w:header="851" w:footer="992" w:gutter="0"/></w:sectPr></w:body></w:document>"#
        ),
    );
    package.xml("word/styles.xml", STYLES);
    let mut relationships = vec![("rId1".to_owned(), "styles", "styles.xml".to_owned())];
    for (n, (name, _)) in media.iter().enumerate() {
        relationships.push((format!("rImage{}", n + 1), "image", name.clone()));
    }
    package.relationships("word/_rels/document.xml.rels", &relationships);
    for (name, bytes) in media {
        package.part(&format!("word/{name}"), bytes);
    }
    package.finish()
}

/// The runs of `text`: a line break in it a break of the line.
fn runs(text: &str, properties: &str) -> String {
    let mut xml = String::new();
    for (n, line) in text.trim_end_matches('\n').split('\n').enumerate() {
        let _ = write!(xml, "<w:r>{properties}");
        if n > 0 {
            xml.push_str("<w:br/>");
        }
        let _ = write!(
            xml,
            r#"<w:t xml:space="preserve">{}</w:t></w:r>"#,
            escape(line.trim_end_matches('\r'))
        );
    }
    xml
}

/// A paragraph of `text` in the style `style`, with the paragraph
/// properties `properties` after it.
fn paragraph(text: &str, style: Option<&str>, properties: &str, run: &str) -> String {
    let style = style
        .map(|style| format!(r#"<w:pStyle w:val="{style}"/>"#))
        .unwrap_or_default();
    let properties = if style.is_empty() && properties.is_empty() {
        String::new()
    } else {
        format!("<w:pPr>{style}{properties}</w:pPr>")
    };
    format!("<w:p>{properties}{}</w:p>", runs(text, run))
}

const BOLD: &str = "<w:rPr><w:b/></w:rPr>";
const CODE: &str =
    r#"<w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/></w:rPr>"#;

impl Body<'_> {
    fn paragraph(&mut self, text: &str, style: Option<&str>, run: &str) {
        self.xml.push_str(&paragraph(text, style, "", run));
    }

    /// A paragraph `depth` steps in from the margin.
    fn indented(&mut self, text: &str, depth: usize) {
        let properties = format!(r#"<w:ind w:left="{}"/>"#, 420 * depth);
        self.xml.push_str(&paragraph(text, None, &properties, ""));
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::Text(text) => {
                if !text.trim().is_empty() {
                    self.paragraph(text, None, "");
                }
            }
            Block::Formula(formula) => {
                self.losses.add(
                    "formula_as_text",
                    "a formula is written as its text: the cells it names are not where the original has them",
                );
                self.paragraph(formula, None, CODE);
            }
            Block::Table(table) => self.table(table),
            Block::Picture(picture) => self.picture(picture),
            Block::Diagram(diagram) => self.diagram(diagram),
            Block::Checkbox(checkbox) => {
                let mark = match checkbox.checked {
                    Some(true) => "☑",
                    Some(false) => "☐",
                    None => "▣",
                };
                self.paragraph(&format!("{mark} {}", checkbox.text), None, "");
            }
            Block::Object("drawing") => self
                .losses
                .add("drawing_left_out", "a drawing holding no text is left out"),
            Block::Object(_) => self.losses.add(
                "object_left_out",
                "a chart or a picture the content reads nothing of is left out",
            ),
            Block::Blank => {}
        }
    }

    fn table(&mut self, table: &Table) {
        if let Some(title) = &table.title {
            self.xml
                .push_str(&paragraph(title, None, "<w:keepNext/>", BOLD));
        }
        if !table.columns.is_empty() {
            let texts: Vec<Vec<(String, bool)>> = table
                .rows
                .iter()
                .map(|row| {
                    let mut under = row.depth;
                    row.cells
                        .iter()
                        .map(|cell| {
                            let mut text = plain(&cell.value);
                            if cell.formula() {
                                self.losses.add(
                                    "formula_as_text",
                                    "a formula is written as its text: the cells it names are not where the original has them",
                                );
                            }
                            // A record under another is told by a mark
                            // before its first value.
                            if under > 0 && !text.is_empty() && !cell.repeated {
                                text = format!("{}└ {text}", "　".repeat(under - 1));
                                under = 0;
                            }
                            (text, cell.repeated)
                        })
                        .collect()
                })
                .collect();
            let headers = table.headed();
            self.grid(headers.as_deref(), &texts);
        }
        for note in &table.notes {
            self.paragraph(note, Some("Note"), "");
        }
    }

    /// A table of the rows `rows` under `headers`: each cell its text and
    /// whether it repeats the cell over it, which it is then merged with.
    fn grid(&mut self, headers: Option<&[String]>, rows: &[Vec<(String, bool)>]) {
        let width = headers
            .map(<[String]>::len)
            .or(rows.iter().map(Vec::len).max())
            .unwrap_or(0);
        if width == 0 {
            return;
        }
        // Each column as wide as its longest line asks, the paper shared
        // among them when they ask for more than it has.
        let mut asked = vec![2.0f64; width];
        let mut measure = |at: usize, text: &str| {
            let longest = text.lines().map(package::ems).fold(0.0, f64::max);
            asked[at] = asked[at].max(longest.min(30.0) + 1.5);
        };
        for (at, header) in headers.into_iter().flatten().enumerate() {
            measure(at, header);
        }
        for row in rows {
            for (at, (text, _)) in row.iter().enumerate().take(width) {
                measure(at, text);
            }
        }
        // An em of the text of a table is 10.5 points.
        let wanted: f64 = asked.iter().map(|ems| ems * 210.0).sum();
        let scale = (f64::from(TEXT_WIDTH) / wanted).min(1.0);
        let widths: Vec<u32> = asked
            .iter()
            .map(|ems| (ems * 210.0 * scale).round() as u32)
            .collect();
        let xml = &mut self.xml;
        xml.push_str(r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid>"#);
        for width in &widths {
            let _ = write!(xml, r#"<w:gridCol w:w="{width}"/>"#);
        }
        xml.push_str("</w:tblGrid>");
        if let Some(headers) = headers {
            xml.push_str("<w:tr><w:trPr><w:cantSplit/><w:tblHeader/></w:trPr>");
            for (at, header) in headers.iter().enumerate() {
                let _ = write!(
                    xml,
                    r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/><w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/></w:tcPr>{}</w:tc>"#,
                    widths[at],
                    paragraph(header, None, "", BOLD)
                );
            }
            xml.push_str("</w:tr>");
        }
        for (n, row) in rows.iter().enumerate() {
            xml.push_str("<w:tr>");
            for (at, width) in widths.iter().enumerate() {
                let (text, repeated) = row.get(at).map_or(("", false), |(t, r)| (t.as_str(), *r));
                let below = rows
                    .get(n + 1)
                    .and_then(|next| next.get(at))
                    .is_some_and(|(_, repeated)| *repeated);
                let merge = if repeated {
                    "<w:vMerge/>"
                } else if below {
                    r#"<w:vMerge w:val="restart"/>"#
                } else {
                    ""
                };
                let _ = write!(
                    xml,
                    r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>{merge}</w:tcPr>{}</w:tc>"#,
                    width,
                    paragraph(if repeated { "" } else { text }, None, "", "")
                );
            }
            xml.push_str("</w:tr>");
        }
        // A table is followed by a paragraph, which parts it from the next.
        xml.push_str("</w:tbl><w:p/>");
    }

    fn picture(&mut self, picture: &Picture) {
        if let Some(asset) = &picture.asset {
            match package::asset(self.records, asset) {
                Some((bytes, image)) => {
                    let n = self.media.len() + 1;
                    let name = format!("media/image{n}.{}", image.extension);
                    // Shown at 96 pixels an inch, no wider than the text
                    // and no taller than half the paper.
                    let mut cx = u64::from(image.width) * 9525;
                    let mut cy = u64::from(image.height) * 9525;
                    let most = (u64::from(TEXT_WIDTH) * EMU, 7_200_000u64);
                    let scale = (most.0 as f64 / cx as f64)
                        .min(most.1 as f64 / cy as f64)
                        .min(1.0);
                    cx = ((cx as f64 * scale) as u64).max(1);
                    cy = ((cy as f64 * scale) as u64).max(1);
                    let _ = write!(
                        self.xml,
                        r#"<w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{n}" name="{}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{n}" name="{}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImage{n}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#,
                        escape(asset),
                        escape(asset)
                    );
                    if !self.kinds.iter().any(|(e, _)| *e == image.extension) {
                        self.kinds.push((image.extension, image.content_type));
                    }
                    self.media.push((name, bytes));
                }
                None => self.losses.add(
                    "picture_left_out",
                    "a picture that is no PNG, JPEG or GIF, or whose file is not kept, is left out; what is read of it is written",
                ),
            }
        }
        if let Some(description) = &picture.description {
            self.paragraph(description, None, "");
        }
        if picture.tables.is_empty() {
            let rows = super::picture_rows(&picture.text);
            // Lines parted by tabs are the rows of a table.
            if rows.len() > 1 && rows.iter().all(|row| row.len() > 1) {
                let rows: Vec<Vec<(String, bool)>> = rows
                    .iter()
                    .map(|row| row.iter().map(|cell| ((*cell).to_owned(), false)).collect())
                    .collect();
                self.grid(None, &rows);
            } else if !picture.text.trim().is_empty() {
                self.paragraph(&picture.text.replace('\t', "　"), None, "");
            }
        } else if !picture.text.trim().is_empty() {
            self.paragraph(&picture.text.replace('\t', "　"), None, "");
        }
        for table in &picture.tables {
            let rows: Vec<Vec<(String, bool)>> = table
                .iter()
                .map(|row| row.iter().map(|cell| (cell.clone(), false)).collect())
                .collect();
            self.grid(None, &rows);
        }
        if let Some(chart) = &picture.chart {
            let mut headers = vec!["系列".to_owned()];
            headers.extend(chart.categories.iter().cloned());
            let rows: Vec<Vec<(String, bool)>> = chart
                .series
                .iter()
                .map(|(name, values)| {
                    let mut row = vec![(name.clone(), false)];
                    row.extend(
                        (0..chart.categories.len())
                            .map(|i| (values.get(i).map(plain).unwrap_or_default(), false)),
                    );
                    row
                })
                .collect();
            self.grid(Some(&headers), &rows);
        }
        self.lines(&picture.lines);
        for node in &picture.nodes {
            self.indented(&format!("・{node}"), 1);
        }
        for (around, shapes) in &picture.contains {
            self.indented(&format!("・{around}"), 1);
            for shape in shapes {
                self.indented(&format!("・{shape}"), 2);
            }
        }
        for (label, list) in [("印", &picture.marks), ("取り消し線", &picture.struck)] {
            if !list.is_empty() {
                self.paragraph(&format!("{label}:"), None, "");
                for entry in list {
                    self.indented(&format!("・{entry}"), 1);
                }
            }
        }
    }

    fn lines(&mut self, lines: &[Line]) {
        for line in lines {
            let text = match &line.text {
                Some(on) => format!("・{}: {}", line.line, on.replace('\n', " ")),
                None => format!("・{}", line.line),
            };
            self.indented(&text, 1);
        }
    }

    fn diagram(&mut self, diagram: &Diagram) {
        self.losses.add(
            "diagram_as_text",
            "the shapes of a diagram are written as a list of their texts and the lines joining them, not drawn",
        );
        self.xml
            .push_str(&paragraph("図形のまとまり", None, "<w:keepNext/>", BOLD));
        fn under(body: &mut Body<'_>, diagram: &Diagram, around: Option<&str>, depth: usize) {
            let known = |key: &str| diagram.shapes.iter().any(|shape| shape.key == key);
            for shape in &diagram.shapes {
                let inside = shape.inside.as_deref().filter(|key| known(key));
                if inside != around || depth > diagram.shapes.len() {
                    continue;
                }
                let text = shape.text.trim().replace('\n', " ");
                let label = if text.is_empty() {
                    format!("・（{} {}）", shape.kind, shape.key)
                } else {
                    format!("・{text}（{}）", shape.kind)
                };
                body.indented(&label, depth + 1);
                under(body, diagram, Some(&shape.key), depth + 1);
            }
        }
        under(self, diagram, None, 0);
        if !diagram.lines.is_empty() {
            self.paragraph("つながり:", None, "");
            self.lines(&diagram.lines);
        }
    }
}

const STYLES: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Yu Gothic" w:eastAsia="游ゴシック" w:hAnsi="Yu Gothic" w:cs="Times New Roman"/><w:kern w:val="2"/><w:sz w:val="21"/><w:szCs w:val="22"/><w:lang w:val="en-US" w:eastAsia="ja-JP" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:spacing w:before="240" w:after="240"/><w:jc w:val="center"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="360" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Note"><w:name w:val="Note"/><w:basedOn w:val="Normal"/><w:qFormat/><w:rPr><w:sz w:val="18"/><w:szCs w:val="18"/></w:rPr></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0"/></w:pPr><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style></w:styles>"#;
