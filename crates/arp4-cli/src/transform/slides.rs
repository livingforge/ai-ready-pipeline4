//! A new PowerPoint presentation of a document's content: a title slide,
//! then the slides of each page, titled by it. The elements of a page are
//! set one under another and carried to a following slide where a slide is
//! full, a table continued under its headings. How tall a text stands is
//! estimated from its characters, as no slide is laid out here.
use super::package::{self, Package, escape};
use super::{Block, Diagram, Document, Line, Losses, Picture, Table, plain};
use anyhow::Result;
use std::fmt::Write as _;
use std::path::Path;

const NAMESPACES: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;

/// English Metric Units in a point.
const POINT: i64 = 12700;
/// The slide, 16:9, and the area under its title the elements are set in.
const SLIDE: (i64, i64) = (12_192_000, 6_858_000);
const LEFT: i64 = 457_200;
const WIDTH: i64 = SLIDE.0 - 2 * LEFT;
const TOP: i64 = 1_150_000;
const BOTTOM: i64 = 6_500_000;
/// The space between two elements.
const GAP: i64 = 8 * POINT;
/// The sizes of the text of a paragraph and of a table, in points.
const TEXT: f64 = 14.0;
const TABLE: f64 = 11.0;
/// The margins of a table cell: left and right, top and bottom.
const CELL_MARGIN: (i64, i64) = (91_440, 45_720);

/// A paragraph of a text box.
struct Paragraph {
    text: String,
    size: f64,
    bold: bool,
    code: bool,
    /// How many steps in from the left it stands.
    depth: usize,
}

impl Paragraph {
    fn new(text: &str) -> Self {
        Self {
            text: text.trim_end().to_owned(),
            size: TEXT,
            bold: false,
            code: false,
            depth: 0,
        }
    }

    fn indent(&self) -> i64 {
        self.depth as i64 * 24 * POINT
    }

    /// How tall it stands in a box as wide as the area.
    fn height(&self) -> i64 {
        let lines = lines(&self.text, self.size, WIDTH - self.indent());
        (lines as f64 * self.size * 1.2 * POINT as f64) as i64 + 4 * POINT
    }

    fn xml(&self) -> String {
        let mut xml = format!(
            r#"<a:p><a:pPr marL="{}" indent="0"><a:spcAft><a:spcPts val="400"/></a:spcAft></a:pPr>"#,
            self.indent()
        );
        xml.push_str(&runs(&self.text, self.size, self.bold, self.code));
        xml.push_str("</a:p>");
        xml
    }
}

/// How many lines `text` of `size` points takes in a width of `width`: a
/// line of it is broken where the width is full.
fn lines(text: &str, size: f64, width: i64) -> usize {
    let room = (width as f64 / POINT as f64 / size).max(1.0);
    text.split('\n')
        .map(|line| (package::ems(line) / room).ceil().max(1.0) as usize)
        .sum::<usize>()
        .max(1)
}

/// The runs of `text`, a line break in it a break of the line.
fn runs(text: &str, size: f64, bold: bool, code: bool) -> String {
    let properties = format!(
        r#"lang="ja-JP" sz="{}"{}"#,
        (size * 100.0) as i64,
        if bold { r#" b="1""# } else { "" }
    );
    let font = if code {
        r#"<a:latin typeface="Consolas"/>"#
    } else {
        ""
    };
    let mut xml = String::new();
    if text.is_empty() {
        let _ = write!(xml, "<a:endParaRPr {properties}/>");
        return xml;
    }
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            let _ = write!(xml, "<a:br><a:rPr {properties}/></a:br>");
        }
        let _ = write!(
            xml,
            "<a:r><a:rPr {properties}>{font}</a:rPr><a:t>{}</a:t></a:r>",
            escape(line.trim_end_matches('\r'))
        );
    }
    xml
}

/// A table set on slides: the widths of its columns, its headings and
/// its rows, each cell its text and whether it repeats the cell over it.
struct Grid {
    widths: Vec<i64>,
    headers: Option<Vec<String>>,
    rows: Vec<Vec<(String, bool)>>,
}

impl Grid {
    fn new(headers: Option<Vec<String>>, rows: Vec<Vec<(String, bool)>>) -> Option<Self> {
        let width = headers
            .as_ref()
            .map(Vec::len)
            .or(rows.iter().map(Vec::len).max())
            .filter(|width| *width > 0)?;
        // Each column as wide as its longest line asks, the area shared
        // among them when they ask for more than it has.
        let mut asked = vec![2.0f64; width];
        let all = headers
            .iter()
            .flatten()
            .enumerate()
            .map(|(at, text)| (at, text.as_str()))
            .chain(
                rows.iter()
                    .flat_map(|row| row.iter().enumerate().take(width))
                    .map(|(at, (text, _))| (at, text.as_str())),
            );
        for (at, text) in all {
            let longest = text.lines().map(package::ems).fold(0.0, f64::max);
            asked[at] = asked[at].max(longest.min(24.0) + 2.0);
        }
        let em = TABLE * POINT as f64;
        let wanted: f64 = asked.iter().map(|ems| ems * em).sum();
        let scale = (WIDTH as f64 / wanted).min(1.0);
        Some(Self {
            widths: asked.iter().map(|ems| (ems * em * scale) as i64).collect(),
            headers,
            rows,
        })
    }

    /// How tall a row of the texts `texts` stands.
    fn height<'a>(&self, texts: impl Iterator<Item = &'a str>) -> i64 {
        let most = texts
            .zip(&self.widths)
            .map(|(text, width)| lines(text, TABLE, width - 2 * CELL_MARGIN.0))
            .max()
            .unwrap_or(1);
        (most as f64 * TABLE * 1.2 * POINT as f64) as i64 + 2 * CELL_MARGIN.1
    }

    fn header_height(&self) -> i64 {
        self.headers
            .as_ref()
            .map_or(0, |headers| self.height(headers.iter().map(String::as_str)))
    }

    fn row_height(&self, row: usize) -> i64 {
        self.height(self.rows[row].iter().map(|(text, _)| text.as_str()))
    }

    /// The XML of the rows `rows` under the headings, as a table at `top`.
    fn xml(&self, rows: std::ops::Range<usize>, id: usize, top: i64) -> String {
        const LINES: &str = r#"<a:lnL w="6350"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:lnL><a:lnR w="6350"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:lnR><a:lnT w="6350"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:lnT><a:lnB w="6350"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:lnB>"#;
        let total: i64 = self.widths.iter().sum();
        let height: i64 =
            self.header_height() + rows.clone().map(|row| self.row_height(row)).sum::<i64>();
        let mut xml = format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="Table {id}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{LEFT}" y="{top}"/><a:ext cx="{total}" cy="{height}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr/><a:tblGrid>"#
        );
        for width in &self.widths {
            let _ = write!(xml, r#"<a:gridCol w="{width}"/>"#);
        }
        xml.push_str("</a:tblGrid>");
        let cell = |text: &str, attributes: &str, bold: bool, fill: &str| {
            format!(
                r#"<a:tc{attributes}><a:txBody><a:bodyPr/><a:lstStyle/><a:p>{}</a:p></a:txBody><a:tcPr marL="{1}" marR="{1}" marT="{2}" marB="{2}">{LINES}{fill}</a:tcPr></a:tc>"#,
                runs(text, TABLE, bold, false),
                CELL_MARGIN.0,
                CELL_MARGIN.1
            )
        };
        if let Some(headers) = &self.headers {
            let _ = write!(xml, r#"<a:tr h="{}">"#, self.header_height());
            for header in headers {
                xml.push_str(&cell(
                    header,
                    "",
                    true,
                    r#"<a:solidFill><a:srgbClr val="D9D9D9"/></a:solidFill>"#,
                ));
            }
            xml.push_str("</a:tr>");
        }
        for row in rows.clone() {
            let _ = write!(xml, r#"<a:tr h="{}">"#, self.row_height(row));
            for at in 0..self.widths.len() {
                let (text, repeated) = self.rows[row]
                    .get(at)
                    .map_or(("", false), |(text, repeated)| (text.as_str(), *repeated));
                let repeats = |row: usize| self.rows[row].get(at).is_some_and(|(_, r)| *r);
                // A cell repeating the one over it is merged with it,
                // unless that one is on the slide before.
                if repeated && row > rows.start {
                    xml.push_str(&cell("", r#" vMerge="1""#, false, "<a:noFill/>"));
                    continue;
                }
                let span = 1
                    + (row + 1..rows.end)
                        .take_while(|below| repeats(*below))
                        .count();
                let attributes = if span > 1 {
                    format!(r#" rowSpan="{span}""#)
                } else {
                    String::new()
                };
                xml.push_str(&cell(text, &attributes, false, "<a:noFill/>"));
            }
            xml.push_str("</a:tr>");
        }
        xml.push_str("</a:tbl></a:graphicData></a:graphic></p:graphicFrame>");
        xml
    }
}

/// A slide as it is filled.
struct Slide {
    title: String,
    hidden: bool,
    shapes: String,
    /// The paragraphs of the text box being filled, and where it starts.
    box_top: i64,
    paragraphs: Vec<Paragraph>,
    /// Where the next element is set.
    cursor: i64,
    /// The images it shows, by their places among the images held.
    images: Vec<usize>,
    ids: usize,
}

struct Deck<'a> {
    slides: Vec<Slide>,
    records: &'a Path,
    media: Vec<(String, Vec<u8>, &'static str, &'static str)>,
    losses: &'a mut Losses,
    /// The title and state of the slides of the page being set.
    page: (String, bool),
}

impl Deck<'_> {
    fn slide(&mut self) -> &mut Slide {
        self.slides
            .last_mut()
            .expect("a deck being filled has a slide")
    }

    /// Starts a slide of the page being set.
    fn start(&mut self, continued: bool) {
        self.close();
        let title = if continued {
            format!("{}（続き）", self.page.0)
        } else {
            self.page.0.clone()
        };
        self.slides.push(Slide {
            title,
            hidden: self.page.1,
            shapes: String::new(),
            box_top: TOP,
            paragraphs: vec![],
            cursor: TOP,
            images: vec![],
            ids: 2,
        });
    }

    /// Ends the text box being filled, if any.
    fn close(&mut self) {
        let Some(slide) = self.slides.last_mut() else {
            return;
        };
        if slide.paragraphs.is_empty() {
            return;
        }
        slide.ids += 1;
        let id = slide.ids;
        let height = slide.cursor - slide.box_top;
        let body: String = slide.paragraphs.drain(..).map(|p| p.xml()).collect();
        let _ = write!(
            slide.shapes,
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Text {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{LEFT}" y="{}"/><a:ext cx="{WIDTH}" cy="{height}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" rtlCol="0"><a:noAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>"#,
            slide.box_top
        );
        slide.cursor += GAP;
    }

    /// Whether `height` more stands on the slide; an empty slide takes
    /// what is taller than it.
    fn fits(&self, height: i64) -> bool {
        let slide = self.slides.last().expect("a deck being filled has a slide");
        slide.cursor + height <= BOTTOM || (slide.cursor == TOP && slide.paragraphs.is_empty())
    }

    fn paragraph(&mut self, paragraph: Paragraph) {
        let height = paragraph.height();
        if !self.fits(height) {
            self.start(true);
        }
        let slide = self.slide();
        if slide.paragraphs.is_empty() {
            slide.box_top = slide.cursor;
        }
        slide.cursor += height;
        slide.paragraphs.push(paragraph);
    }

    fn text(&mut self, text: &str, depth: usize) {
        let mut paragraph = Paragraph::new(text);
        paragraph.depth = depth;
        self.paragraph(paragraph);
    }

    fn bold(&mut self, text: &str) {
        let mut paragraph = Paragraph::new(text);
        paragraph.bold = true;
        self.paragraph(paragraph);
    }

    /// Sets a table, its rows carried to following slides under its
    /// headings where a slide is full.
    fn grid(&mut self, grid: Grid) {
        self.close();
        let header = grid.header_height();
        let mut from = 0;
        loop {
            // The headings stand with a row at least.
            let first = grid.rows.get(from).map_or(0, |_| grid.row_height(from));
            if !self.fits(header + first) {
                self.start(true);
            }
            let top = self.slide().cursor;
            let mut height = header;
            let mut to = from;
            while to < grid.rows.len() {
                let row = grid.row_height(to);
                if to > from && top + height + row > BOTTOM {
                    break;
                }
                height += row;
                to += 1;
            }
            let slide = self.slide();
            slide.ids += 1;
            let id = slide.ids;
            slide.shapes.push_str(&grid.xml(from..to, id, top));
            slide.cursor = top + height + GAP;
            from = to;
            if from >= grid.rows.len() {
                break;
            }
            self.start(true);
        }
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::Text(text) => {
                if !text.trim().is_empty() {
                    self.text(text, 0);
                }
            }
            Block::Formula(formula) => {
                self.losses.add(
                    "formula_as_text",
                    "a formula is written as its text: the cells it names are not where the original has them",
                );
                let mut paragraph = Paragraph::new(formula);
                paragraph.code = true;
                self.paragraph(paragraph);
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
                self.text(&format!("{mark} {}", checkbox.text), 0);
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
            self.bold(title);
        }
        if !table.columns.is_empty() {
            let rows = table
                .rows
                .iter()
                .map(|row| {
                    let mut under = row.depth;
                    row.cells
                        .iter()
                        .map(|cell| {
                            if cell.formula() {
                                self.losses.add(
                                    "formula_as_text",
                                    "a formula is written as its text: the cells it names are not where the original has them",
                                );
                            }
                            let mut text = plain(&cell.value);
                            if under > 0 && !text.is_empty() && !cell.repeated {
                                text = format!("{}└ {text}", "　".repeat(under - 1));
                                under = 0;
                            }
                            (text, cell.repeated)
                        })
                        .collect()
                })
                .collect();
            if let Some(grid) = Grid::new(table.headed(), rows) {
                self.grid(grid);
            }
        }
        for note in &table.notes {
            let mut paragraph = Paragraph::new(note);
            paragraph.size = 10.0;
            self.paragraph(paragraph);
        }
    }

    fn lines(&mut self, lines: &[Line]) {
        for line in lines {
            let text = match &line.text {
                Some(on) => format!("・{}: {}", line.line, on.replace('\n', " ")),
                None => format!("・{}", line.line),
            };
            self.text(&text, 1);
        }
    }

    fn picture(&mut self, picture: &Picture) {
        if let Some(asset) = &picture.asset {
            match package::asset(self.records, asset) {
                Some((bytes, image)) => {
                    self.close();
                    // Shown at 96 pixels an inch, no larger than the area.
                    let size = (i64::from(image.width) * 9525, i64::from(image.height) * 9525);
                    let scale = (WIDTH as f64 / size.0 as f64)
                        .min((BOTTOM - TOP) as f64 / size.1 as f64)
                        .min(1.0);
                    let (cx, cy) = (
                        ((size.0 as f64 * scale) as i64).max(1),
                        ((size.1 as f64 * scale) as i64).max(1),
                    );
                    if !self.fits(cy) {
                        self.start(true);
                    }
                    let name = format!("image{}.{}", self.media.len() + 1, image.extension);
                    self.media
                        .push((name, bytes, image.extension, image.content_type));
                    let held = self.media.len() - 1;
                    let slide = self.slide();
                    slide.images.push(held);
                    slide.ids += 1;
                    let id = slide.ids;
                    let _ = write!(
                        slide.shapes,
                        r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}" descr="{}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId{}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="{LEFT}" y="{}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#,
                        escape(picture.description.as_deref().unwrap_or(asset)),
                        slide.images.len() + 1,
                        slide.cursor
                    );
                    slide.cursor += cy + GAP;
                }
                None => self.losses.add(
                    "picture_left_out",
                    "a picture that is no PNG, JPEG or GIF, or whose file is not kept, is left out; what is read of it is written",
                ),
            }
        }
        if let Some(description) = &picture.description {
            self.text(description, 0);
        }
        let rows = super::picture_rows(&picture.text);
        // Lines parted by tabs are the rows of a table.
        if picture.tables.is_empty() && rows.len() > 1 && rows.iter().all(|row| row.len() > 1) {
            let rows = rows
                .iter()
                .map(|row| row.iter().map(|cell| ((*cell).to_owned(), false)).collect())
                .collect();
            if let Some(grid) = Grid::new(None, rows) {
                self.grid(grid);
            }
        } else if !picture.text.trim().is_empty() {
            self.text(&picture.text.replace('\t', "　"), 0);
        }
        for table in &picture.tables {
            let rows = table
                .iter()
                .map(|row| row.iter().map(|cell| (cell.clone(), false)).collect())
                .collect();
            if let Some(grid) = Grid::new(None, rows) {
                self.grid(grid);
            }
        }
        if let Some(chart) = &picture.chart {
            let mut headers = vec!["系列".to_owned()];
            headers.extend(chart.categories.iter().cloned());
            let rows = chart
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
            if let Some(grid) = Grid::new(Some(headers), rows) {
                self.grid(grid);
            }
        }
        self.lines(&picture.lines);
        for node in &picture.nodes {
            self.text(&format!("・{node}"), 1);
        }
        for (around, shapes) in &picture.contains {
            self.text(&format!("・{around}"), 1);
            for shape in shapes {
                self.text(&format!("・{shape}"), 2);
            }
        }
        for (label, list) in [("印", &picture.marks), ("取り消し線", &picture.struck)] {
            if !list.is_empty() {
                self.text(&format!("{label}:"), 0);
                for entry in list {
                    self.text(&format!("・{entry}"), 1);
                }
            }
        }
    }

    fn diagram(&mut self, diagram: &Diagram) {
        self.losses.add(
            "diagram_as_text",
            "the shapes of a diagram are written as a list of their texts and the lines joining them, not drawn",
        );
        self.bold("図形のまとまり");
        fn under(deck: &mut Deck<'_>, diagram: &Diagram, around: Option<&str>, depth: usize) {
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
                deck.text(&label, depth + 1);
                under(deck, diagram, Some(&shape.key), depth + 1);
            }
        }
        under(self, diagram, None, 0);
        if !diagram.lines.is_empty() {
            self.text("つながり:", 0);
            self.lines(&diagram.lines);
        }
    }
}

/// The PowerPoint presentation of `document`, its images read from
/// `records`.
pub(super) fn write(document: &Document, records: &Path, losses: &mut Losses) -> Result<Vec<u8>> {
    let name = document
        .source
        .rsplit('/')
        .next()
        .unwrap_or(&document.source);
    let mut deck = Deck {
        slides: vec![],
        records,
        media: vec![],
        losses,
        page: (name.to_owned(), false),
    };
    deck.start(false);
    for page in &document.pages {
        deck.page = (page.label.clone(), page.hidden);
        deck.start(false);
        for block in &page.blocks {
            deck.block(block);
        }
    }
    deck.close();
    let Deck { slides, media, .. } = deck;

    let mut package = Package::default();
    let mut types = String::from(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>"#,
    );
    let mut kinds: Vec<&str> = vec![];
    for (_, _, extension, content_type) in &media {
        if !kinds.contains(extension) {
            kinds.push(extension);
            let _ = write!(
                types,
                r#"<Default Extension="{extension}" ContentType="{content_type}"/>"#
            );
        }
    }
    types.push_str(r#"<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/><Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/><Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/><Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>"#);
    let mut listed = String::new();
    let mut relationships = vec![
        (
            "rId1".to_owned(),
            "slideMaster",
            "slideMasters/slideMaster1.xml".to_owned(),
        ),
        ("rId2".to_owned(), "theme", "theme/theme1.xml".to_owned()),
    ];
    for (n, slide) in slides.iter().enumerate() {
        let n = n + 1;
        let _ = write!(
            types,
            r#"<Override PartName="/ppt/slides/slide{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>"#
        );
        let _ = write!(listed, r#"<p:sldId id="{}" r:id="rId{}"/>"#, 255 + n, n + 2);
        relationships.push((
            format!("rId{}", n + 2),
            "slide",
            format!("slides/slide{n}.xml"),
        ));
        let show = if slide.hidden { r#" show="0""# } else { "" };
        package.xml(
            &format!("ppt/slides/slide{n}.xml"),
            &format!(
                r#"<p:sld {NAMESPACES}{show}><p:cSld><p:spTree>{GROUP}<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="ja-JP"/><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp>{}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#,
                escape(&slide.title),
                slide.shapes
            ),
        );
        let mut targets = vec![(
            "rId1".to_owned(),
            "slideLayout",
            "../slideLayouts/slideLayout1.xml".to_owned(),
        )];
        for (i, held) in slide.images.iter().enumerate() {
            targets.push((
                format!("rId{}", i + 2),
                "image",
                format!("../media/{}", media[*held].0),
            ));
        }
        package.relationships(&format!("ppt/slides/_rels/slide{n}.xml.rels"), &targets);
    }
    types.push_str("</Types>");
    package.xml("[Content_Types].xml", &types);
    package.relationships(
        "_rels/.rels",
        &[(
            "rId1".into(),
            "officeDocument",
            "ppt/presentation.xml".into(),
        )],
    );
    package.xml(
        "ppt/presentation.xml",
        &format!(
            r#"<p:presentation {NAMESPACES}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{listed}</p:sldIdLst><p:sldSz cx="{}" cy="{}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#,
            SLIDE.0, SLIDE.1
        ),
    );
    package.relationships("ppt/_rels/presentation.xml.rels", &relationships);
    let title = format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="{LEFT}" y="274320"/><a:ext cx="{WIDTH}" cy="760000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr vert="horz" lIns="0" tIns="45720" rIns="0" bIns="45720" rtlCol="0" anchor="ctr"><a:normAutofit/></a:bodyPr><a:lstStyle/><a:p><a:endParaRPr lang="ja-JP"/></a:p></p:txBody></p:sp>"#
    );
    package.xml(
        "ppt/slideMasters/slideMaster1.xml",
        &format!(
            r#"<p:sldMaster {NAMESPACES}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{GROUP}{title}</p:spTree></p:cSld><p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle><a:lvl1pPr algn="l" defTabSz="914400" rtl="0" eaLnBrk="1" latinLnBrk="0" hangingPunct="1"><a:lnSpc><a:spcPct val="90000"/></a:lnSpc><a:spcBef><a:spcPct val="0"/></a:spcBef><a:buNone/><a:defRPr kumimoji="1" sz="2800" b="1" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mj-lt"/><a:ea typeface="+mj-ea"/><a:cs typeface="+mj-cs"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr marL="0" indent="0" algn="l" defTabSz="914400" rtl="0" eaLnBrk="1" latinLnBrk="0" hangingPunct="1"><a:buNone/><a:defRPr kumimoji="1" sz="1400" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:lvl1pPr></p:bodyStyle><p:otherStyle><a:defPPr><a:defRPr lang="ja-JP"/></a:defPPr><a:lvl1pPr marL="0" algn="l" defTabSz="914400" rtl="0" eaLnBrk="1" latinLnBrk="0" hangingPunct="1"><a:defRPr kumimoji="1" sz="1400" kern="1200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill><a:latin typeface="+mn-lt"/><a:ea typeface="+mn-ea"/><a:cs typeface="+mn-cs"/></a:defRPr></a:lvl1pPr></p:otherStyle></p:txStyles></p:sldMaster>"#
        ),
    );
    package.relationships(
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        &[
            (
                "rId1".into(),
                "slideLayout",
                "../slideLayouts/slideLayout1.xml".into(),
            ),
            ("rId2".into(), "theme", "../theme/theme1.xml".into()),
        ],
    );
    package.xml(
        "ppt/slideLayouts/slideLayout1.xml",
        &format!(
            r#"<p:sldLayout {NAMESPACES} type="titleOnly" preserve="1"><p:cSld name="Title Only"><p:spTree>{GROUP}<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="ja-JP"/></a:p></p:txBody></p:sp></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"#
        ),
    );
    package.relationships(
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        &[(
            "rId1".into(),
            "slideMaster",
            "../slideMasters/slideMaster1.xml".into(),
        )],
    );
    package.xml("ppt/theme/theme1.xml", THEME);
    for (name, bytes, _, _) in media {
        package.part(&format!("ppt/media/{name}"), bytes);
    }
    package.finish()
}

/// The group every shape tree starts with.
const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;

const THEME: &str = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="ARP"><a:themeElements><a:clrScheme name="Office"><a:dk1><a:sysClr val="windowText" lastClr="000000"/></a:dk1><a:lt1><a:sysClr val="window" lastClr="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="44546A"/></a:dk2><a:lt2><a:srgbClr val="E7E6E6"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme><a:fontScheme name="ARP"><a:majorFont><a:latin typeface="Yu Gothic"/><a:ea typeface="游ゴシック"/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Yu Gothic"/><a:ea typeface="游ゴシック"/><a:cs typeface=""/></a:minorFont></a:fontScheme><a:fmtScheme name="Office"><a:fillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:fillStyleLst><a:lnStyleLst><a:ln w="6350" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/><a:miter lim="800000"/></a:ln><a:ln w="12700" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/><a:miter lim="800000"/></a:ln><a:ln w="19050" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:prstDash val="solid"/><a:miter lim="800000"/></a:ln></a:lnStyleLst><a:effectStyleLst><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle><a:effectStyle><a:effectLst/></a:effectStyle></a:effectStyleLst><a:bgFillStyleLst><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_stands_as_tall_as_its_lines_ask() {
        // The area takes 63 wide characters of 14 points a line.
        assert_eq!(lines(&"あ".repeat(63), TEXT, WIDTH), 1);
        assert_eq!(lines(&"あ".repeat(64), TEXT, WIDTH), 2);
        assert_eq!(lines("a\nb\n", TEXT, WIDTH), 3);
    }

    #[test]
    fn a_table_is_carried_to_the_next_slide_under_its_headings() {
        let rows: Vec<Vec<(String, bool)>> = (0..40)
            .map(|n| vec![("区分".to_owned(), n % 20 != 0), (format!("{n}"), false)])
            .collect();
        let mut losses = Losses::default();
        let mut deck = Deck {
            slides: vec![],
            records: Path::new("."),
            media: vec![],
            losses: &mut losses,
            page: ("表".into(), false),
        };
        deck.start(false);
        deck.grid(Grid::new(Some(vec!["区分".into(), "番号".into()]), rows).unwrap());
        deck.close();
        assert!(deck.slides.len() > 1);
        assert_eq!(deck.slides[1].title, "表（続き）");
        for slide in &deck.slides {
            assert!(slide.cursor <= BOTTOM + GAP, "{}", slide.cursor);
            assert!(slide.shapes.matches("<a:t>区分</a:t>").count() >= 2);
        }
        // The value a category repeats is merged down from the first row
        // of each slide.
        assert!(deck.slides[0].shapes.contains(r#"rowSpan=""#));
        assert!(deck.slides[1].shapes.contains(r#"vMerge="1""#));
    }
}
