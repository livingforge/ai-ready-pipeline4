//! Automatic OCR for imported image assets on Windows. The image is read as
//! 8-bit BGRA, made small enough for the engine, and laid over a backdrop
//! where it is transparent, since the engine reads the colors alone and a
//! transparent picture's hidden colors are often all black. A metafile (EMF,
//! WMF: a picture pasted from Excel, PowerPoint or Visio, the view of an
//! embedded object) is drawn on white by Windows first; an SVG picture's text
//! is read from its text elements, as it is text rather than pixels.
//!
//! The engine gives each word where it stands in the picture. The words are
//! laid out as the strings of a PDF page are
//! ([`crate::document_source::page_layout`]): those of a line are one text,
//! the lines a picture rules are a table whose cells hold the words inside
//! them, and words set in the same columns line after line are a table
//! without rulings. The text of the result is read in that order, a row a
//! line and its cells a tab apart; the layout records each cell with where
//! it stands.
mod edges;
mod forms;
mod kept;
mod mend;
mod model;
mod regions;
mod signs;
mod tilted;
mod words;

use crate::document_source::page_layout::{self, Rule, Shown};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
};

/// Has the models made ready ([`model::ahead`]) for the first of `pictures`
/// they are to read: none where `engine` does without them, and where the
/// folder `kept` holds what was read of each before.
pub fn ahead<'a>(
    pictures: impl IntoIterator<Item = (&'a String, &'a Vec<u8>)>,
    engine: Engine,
    kept: &Path,
) {
    if engine == Engine::Windows {
        return;
    }
    if let Some((_, bytes)) = pictures
        .into_iter()
        .find(|(name, bytes)| by_models(name, bytes) && !kept::holds(kept, bytes))
    {
        model::ahead(crate::picture::png_size(bytes).or_else(|| crate::picture::jpeg_size(bytes)));
    }
}

/// Whether the models read the picture: not one that says what it writes, an
/// SVG picture or a metafile.
fn by_models(name: &str, bytes: &[u8]) -> bool {
    crate::asset_files::kept(name) && !svg(name, bytes)
}

pub fn recognize(name: &str, bytes: &[u8]) -> Value {
    if svg(name, bytes) {
        return svg_reading(bytes);
    }
    read(name, bytes).0
}

/// The reading of an SVG picture: the text of its text elements.
fn svg_reading(bytes: &[u8]) -> Value {
    match svg_text(bytes) {
        Ok(text) => json!({
            "status":"available",
            "text":text,
            "reason":"text of the SVG picture's text elements, read as written"
        }),
        Err(error) => json!({
            "status":"unavailable",
            "text":"",
            "reason":format!("the SVG picture could not be read: {error:#}")
        }),
    }
}

/// The reading of an image's words, as [`recognize`] gives it, and what the
/// image shows besides them ([`crate::picture`]): none where nothing was
/// looked for.
pub fn read(name: &str, bytes: &[u8]) -> (Value, Option<Value>) {
    read_in(name, bytes, &Known::default(), Engine::default(), None)
}

/// What a document writes, for the words of its pictures to be read by: its
/// text ([`known_text`]) and the words of it, with the words the project
/// lists ([`crate::project::ocr_words`]).
#[derive(Default)]
pub struct Known {
    text: String,
    words: words::Own,
}

impl Known {
    /// The `text` of a document in a project that lists the words `listed`.
    pub fn of(text: String, listed: &[String]) -> Self {
        let words = words::Own::of(&text, listed);
        Self { text, words }
    }
}

/// The words `text` writes that are in no word of the lexicon the text of a
/// picture is mended by: its stretches of kanji and of katakana, each as
/// often as it is written. What a project may list for its pictures.
pub fn unwritten_words(text: &str) -> Vec<String> {
    words::unwritten(text)
}

/// The most pictures the process reads at once, whichever documents they are
/// of: each is held as its pixels, and there are only so many processors.
const AT_ONCE: usize = 4;
/// The pixels, and the bytes of a file that does not tell them, from which a
/// picture is large: it takes some hundred megabytes to read, and one is read
/// at a time.
const LARGE: (u64, usize) = (30_000_000, 8 << 20);

/// How many pictures are being read, and the word that one is done.
static READING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
/// Held while a large picture is read.
static LARGE_ONE: Mutex<()> = Mutex::new(());

/// The turn of a picture to be read, until it is dropped.
struct Turn {
    _large: Option<MutexGuard<'static, ()>>,
}

impl Turn {
    /// Waits until the picture `bytes` may be read.
    fn of(bytes: &[u8]) -> Self {
        let large = match crate::picture::png_size(bytes) {
            Some((width, height)) => u64::from(width) * u64::from(height) >= LARGE.0,
            None => bytes.len() >= LARGE.1,
        };
        let large = large.then(|| LARGE_ONE.lock().unwrap_or_else(PoisonError::into_inner));
        let (reading, done) = &READING;
        let mut count = done
            .wait_while(
                reading.lock().unwrap_or_else(PoisonError::into_inner),
                |count| *count >= AT_ONCE,
            )
            .unwrap_or_else(PoisonError::into_inner);
        *count += 1;
        Self { _large: large }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let (reading, done) = &READING;
        *reading.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        done.notify_one();
    }
}

/// What reads the words of a picture: `ocr_engine` of the project
/// configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    /// The engine of Windows and the PP-OCRv6 models, each where it reads
    /// better: the words of Windows where both read a line alike, the
    /// models' reading where they read it otherwise; the engine of Windows
    /// alone where the models are not at hand.
    #[default]
    Auto,
    /// The engine of Windows alone.
    Windows,
    /// The PP-OCRv6 models alone, where they are at hand.
    Ppocr,
}

impl Engine {
    /// The setting of the project configuration `config`.
    pub fn of(config: &Value) -> Result<Self> {
        config
            .get("ocr_engine")
            .map_or(Ok(Self::default()), |value| {
                serde_json::from_value(value.clone()).map_err(|_| {
                    anyhow::anyhow!("ocr_engine of .arp/config.yml must be auto, windows or ppocr")
                })
            })
    }
}

/// The most text of a document, in bytes, the words of its pictures are
/// read by.
const MAX_KNOWN: usize = 4_000_000;

/// What the sheets of a document write, a line each text: the values of
/// its cells and the texts of its shapes, for [`read_in`]. As much as is
/// at hand of a large document.
pub fn known_text(sheets: &[Value]) -> String {
    fn gather(value: &Value, key: &str, out: &mut String) {
        if out.len() >= MAX_KNOWN {
            return;
        }
        match value {
            Value::String(text) if matches!(key, "value" | "text") => {
                out.push_str(text);
                out.push('\n');
            }
            Value::Array(items) => items.iter().for_each(|item| gather(item, key, out)),
            Value::Object(map) => map.iter().for_each(|(key, item)| gather(item, key, out)),
            _ => {}
        }
    }
    let mut out = String::new();
    for sheet in sheets {
        gather(sheet, "", &mut out);
    }
    out
}

/// [`read`], for an image of a document that writes `known`: its text, as
/// much of it as is at hand. Where the engine reads a label of the image
/// several ways, the way the document writes elsewhere is taken; and a
/// letter taken for one that looks like it is told by the words it writes,
/// those of the document among them. What the engines read is kept in the
/// folder `kept`, and taken from there the next time ([`kept`]).
pub fn read_in(
    name: &str,
    bytes: &[u8],
    known: &Known,
    engine: Engine,
    kept: Option<&Path>,
) -> (Value, Option<Value>) {
    if svg(name, bytes) {
        return (svg_reading(bytes), crate::picture::of_svg(bytes));
    }
    let _turn = Turn::of(bytes);
    let (known, own) = (known.text.as_str(), &known.words);
    let kept = Arc::new(kept::Kept::of(kept, bytes));
    let mut read = match run(bytes, &kept) {
        Ok(read) => read,
        Err(error) => {
            return (
                json!({
                    "status":"unavailable",
                    "text":"",
                    "reason":format!("Windows OCR could not process imported image: {error:#}")
                }),
                None,
            );
        }
    };
    let mut means = vec![];
    // A picture that lies on its side or stands on its head, as a page
    // scanned so does, is stood upright before anything else: the engines
    // read no text turned so far. What is found in it is told where it
    // stands in the picture as it was given.
    let (quarters, mut boxes) = if engine != Engine::Windows && read.records.is_none() {
        upright(&mut read)
    } else {
        (0, None)
    };
    if quarters != 0 {
        means.push(format!(
            "stood upright by {quarters} quarter turn(s) clockwise"
        ));
    }
    let size = [read.width as usize, read.height as usize];
    let frame = [f64::from(read.width), f64::from(read.height)];
    // A picture whose text stands slanted is turned level before anything
    // else is looked for in it: its lines, boxes and columns are then level
    // too, as what finds them takes them to be.
    let slant = levelled(&mut read);
    if slant != 0.0 {
        boxes = None;
        means.push(format!("turned level by {slant:.1} degrees"));
    }
    // A table drawn slanted in the picture turned level is turned level
    // where it stands, before its lines and words are looked for.
    let tilts = level_tilted(&mut read);
    if !tilts.is_empty() {
        boxes = None;
        let angles: Vec<String> = tilts
            .iter()
            .map(|tilt| format!("{:.1}", tilt.angle))
            .collect();
        means.push(format!(
            "{} table(s) drawn slanted turned level where they stand, by {} degrees",
            tilts.len(),
            angles.join(", ")
        ));
    }
    // A metafile says what it writes: its strings take the place of the
    // words read where they stand.
    let written = match &read.records {
        Some(records) => crate::picture::metafile_words(records, size),
        None => vec![],
    };
    if !written.is_empty() {
        let within = |b: &[f64; 4], word: &[f64; 4]| {
            let (x, y) = (word[0] + word[2] / 2.0, word[1] + word[3] / 2.0);
            x >= b[0] && x <= b[0] + b[2] && y >= b[1] && y <= b[1] + b[3]
        };
        for line in &mut read.lines {
            line.retain(|(_, rect)| {
                let stood = turned(rect, read.angle, frame);
                !written
                    .iter()
                    .any(|word| within(&word.rect, &stood) || within(&stood, &word.rect))
            });
        }
        read.lines.retain(|line| !line.is_empty());
        // The strings of one row are one line, as the engine gives lines.
        let mut strings: Vec<&crate::picture::Word> = written.iter().collect();
        strings.sort_by(|a, b| {
            (a.rect[1] + a.rect[3] / 2.0).total_cmp(&(b.rect[1] + b.rect[3] / 2.0))
        });
        let mut rows: Lines = vec![];
        let mut foot = f64::MIN;
        for word in strings {
            let middle = word.rect[1] + word.rect[3] / 2.0;
            let given = (word.text.clone(), turned(&word.rect, -read.angle, frame));
            if middle <= foot {
                rows.last_mut().expect("a row").push(given);
            } else {
                foot = word.rect[1] + word.rect[3];
                rows.push(vec![given]);
            }
        }
        read.lines.extend(rows);
        means.push("text of the metafile's records where it writes any".to_owned());
    }
    // The models read the picture too, where they are asked for and at
    // hand: a metafile that writes its own text needs no reading.
    let mut modelled = false;
    if written.is_empty() && engine != Engine::Windows {
        match model::read(&kept, size[0], size[1], &read.pixels, boxes) {
            Ok(lines) if engine == Engine::Ppocr => {
                read.lines = lines
                    .into_iter()
                    .map(|line| {
                        line.into_iter()
                            .map(|(text, rect)| (text, turned(&rect, -read.angle, frame)))
                            .collect()
                    })
                    .collect();
                means.push("read by the PP-OCRv6 models alone".to_owned());
                modelled = true;
            }
            Ok(lines) => {
                let taken = with_model(&mut read, lines, own);
                means.push(format!(
                    "read by the PP-OCRv6 models too, {taken} of its lines as they read them"
                ));
                modelled = true;
            }
            Err(error) if engine == Engine::Ppocr => {
                means.push(format!("the PP-OCRv6 models were not used: {error:#}"));
            }
            Err(_) => {}
        }
    }
    mend::tell(&mut read.lines, own);
    let mut picture = shown(&read);
    // The labels of a busy picture are read again each by itself, where
    // the engine of Windows alone read it.
    if written.is_empty()
        && !modelled
        && let Some(found) = &picture
        && let Some(mended) = reread_parts(&mut read, found, known, own)
    {
        means.push(format!("{mended} of its labels read again by themselves"));
        picture = shown(&read);
    }
    // A box to tick and the mark of a legend are no letters, whatever the
    // engine read them as.
    if let Some(found) = &picture {
        let marks: Vec<[f64; 4]> = found["marks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|mark| serde_json::from_value(mark["box"].clone()).ok())
            .collect();
        let over = |rect: &[f64; 4]| {
            let stood = turned(rect, read.angle, frame);
            marks.iter().any(|mark: &[f64; 4]| {
                let shared = ((stood[0] + stood[2]).min(mark[0] + mark[2]) - stood[0].max(mark[0]))
                    .max(0.0)
                    * ((stood[1] + stood[3]).min(mark[1] + mark[3]) - stood[1].max(mark[1]))
                        .max(0.0);
                2.0 * shared >= mark[2] * mark[3]
            })
        };
        for line in &mut read.lines {
            line.retain(|(_, rect)| !over(rect));
        }
        read.lines.retain(|line| !line.is_empty());
    }
    // The boxes and lines of a diagram rule no table: its words are laid
    // out as those of a figure.
    let diagram = picture
        .as_ref()
        .filter(|picture| picture["kind"] == "diagram")
        .and_then(|picture| {
            let shapes = picture["shapes"].as_array()?.iter().filter_map(|shape| {
                let b: [f64; 4] = serde_json::from_value(shape["box"].clone()).ok()?;
                Some([b[0], b[1], b[0] + b[2], b[1] + b[3]])
            });
            let empty = vec![];
            let ends = picture["connectors"]
                .as_array()
                .unwrap_or(&empty)
                .iter()
                .flat_map(|connector| connector["points"].as_array().into_iter().flatten())
                .filter_map(|point| {
                    let p: [f64; 2] = serde_json::from_value(point.clone()).ok()?;
                    Some([p[0], p[1], p[0], p[1]])
                });
            shapes.chain(ends).reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
        });
    if let Some(parted) = reread_cells(&mut read, own) {
        means.push(format!(
            "{parted} of its words, read across the lines of a table, read again cell by cell"
        ));
    }
    let (mut text, mut layout, mut tables) = laid(&read, diagram);
    // The signs alone in the cells of its tables are told by their shapes,
    // and the words laid out again with them.
    if let Some(signs) = signed(&mut read, &tables, picture.as_ref(), diagram) {
        means.push(format!(
            "{signs} of the signs alone in the cells of its tables told by their shapes"
        ));
        (text, layout, tables) = laid(&read, diagram);
    }
    // Nothing is read of the picture from here on.
    kept.save();
    if let Some(picture) = &mut picture {
        tabled(picture, &tables);
    }
    let mut reason = format!("Windows OCR ({}) executed on imported image", read.language);
    for mean in means {
        reason.push_str("; ");
        reason.push_str(&mean);
    }
    let mut result = json!({"status":"available","text":text,"reason":reason});
    if let Some(layout) = layout {
        result["layout"] = layout;
    }
    // What was found in the picture turned level stands in the picture as
    // it was given where it is turned back: in a table turned level where
    // it stands, then in the picture.
    // A region of the layout is turned as far as what it was turned level
    // with.
    back_from_tilts(&tilts, picture.as_mut(), result.get_mut("layout"));
    if slant != 0.0 {
        if let Some(picture) = &mut picture {
            stand_back(picture, slant, frame);
        }
        if let Some(layout) = result.get_mut("layout") {
            turn_regions(layout, &|_| slant);
            stand_back(layout, slant, frame);
        }
    }
    if quarters != 0 {
        if let Some(picture) = &mut picture {
            lie_back(picture, quarters, frame);
        }
        if let Some(layout) = result.get_mut("layout") {
            lie_back(layout, quarters, frame);
        }
    }
    (result, picture)
}

/// Stands the picture `read` upright where the models find it lying on its
/// side or standing on its head ([`model::quarters`]): its pixels are turned
/// and the engine of Windows reads it again as it then stands. The quarter
/// turns clockwise it was turned by, 0 when it is left as it is, with the
/// boxes of its lines the models found then.
fn upright(read: &mut Read) -> (usize, Option<model::Boxes>) {
    let (width, height) = (read.width as usize, read.height as usize);
    let Ok((quarters, boxes)) = model::quarters(&read.kept, width, height, &read.pixels) else {
        return (0, None);
    };
    if quarters == 0 {
        return (0, Some(boxes));
    }
    let (width, height, pixels) = model::turned(width, height, &read.pixels, quarters);
    let part = (width as u32, height as u32, pixels.clone());
    let Ok(Some((lines, angle))) = read_parts(vec![part], &read.kept).map(|mut parts| parts.pop())
    else {
        return (0, Some(boxes));
    };
    read.width = width as u32;
    read.height = height as u32;
    read.pixels = pixels;
    read.lines = lines;
    read.angle = angle;
    (quarters, None)
}

/// Turns the places a picture's record gives (as [`stand_back`] does) from
/// the picture of `size` stood upright by `quarters` quarter turns clockwise
/// back to where they stand in the picture as it was given, and gives the
/// size of that picture for its own.
fn lie_back(value: &mut Value, quarters: usize, size: [f64; 2]) {
    let numbers = |value: &Value| -> Option<Vec<f64>> {
        value.as_array()?.iter().map(Value::as_f64).collect()
    };
    let [width, height] = size;
    // A box of the upright picture, in the picture as it was given.
    let back = |x: f64, y: f64, w: f64, h: f64| match quarters % 4 {
        1 => [y, width - x - w, h, w],
        2 => [width - x - w, height - y - h, w, h],
        3 => [height - y - h, x, h, w],
        _ => [x, y, w, h],
    };
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                match (key.as_str(), numbers(item).as_deref()) {
                    ("box" | "plot", Some([x, y, w, h])) => {
                        *item = json!(back(*x, *y, *w, *h).map(|n| n.round() as i64));
                    }
                    ("size", Some([w, h])) if quarters % 2 == 1 => {
                        *item = json!([*h as i64, *w as i64]);
                    }
                    ("points", _) => {
                        for point in item.as_array_mut().into_iter().flatten() {
                            if let Some([x, y]) = numbers(point).as_deref() {
                                let [x, y, ..] = back(*x, *y, 0.0, 0.0);
                                *point = json!([x.round() as i64, y.round() as i64]);
                            }
                        }
                    }
                    _ => lie_back(item, quarters, size),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                lie_back(item, quarters, size);
            }
        }
        _ => {}
    }
}

/// The tables a picture's words are laid out in ([`laid`]): where each
/// lies in the picture, `[x0, y0, x1, y1]`, with whether rulings draw its
/// cells; the middles of the cells the tables hold; and how many cells the
/// layout has.
#[derive(Default)]
struct Tabled {
    bounds: Vec<([f64; 4], bool)>,
    held: Vec<[f64; 2]>,
    cells: usize,
}

/// Brings what a picture's record tells into line with the tables its
/// words are laid out in. A table is told one way: by its words standing in
/// rows and columns, ruled or not. The cells of a ruled table, and a band
/// across cells of any table (a shaded row), are then no shapes of a diagram
/// and no fields of a screen, whatever their boxes look like one by one;
/// the field of a screen holds one text beside its label, though the two
/// stand in columns as cells do. A picture most of whose words stand in
/// tables is a table, not a text, and a screen left without fields is none.
/// A diagram keeps what it draws: its lines rule no table.
fn tabled(picture: &mut Value, tables: &Tabled) {
    if tables.bounds.is_empty() || picture["kind"] == "diagram" || picture["kind"] == "chart" {
        return;
    }
    // How far the rows of the tables stand one under another: the step
    // between the heights their cells stand at that half of them take.
    let mut heights: Vec<f64> = tables.held.iter().map(|at| at[1]).collect();
    heights.sort_by(f64::total_cmp);
    let mut steps: Vec<f64> = heights
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .filter(|step| *step > 4.0)
        .collect();
    steps.sort_by(f64::total_cmp);
    let pitch = steps.get(steps.len() / 2).copied();
    let within = |item: &Value| {
        serde_json::from_value::<[f64; 4]>(item["box"].clone()).is_ok_and(|b| {
            let centre = [b[0] + b[2] / 2.0, b[1] + b[3] / 2.0];
            let holds = tables
                .held
                .iter()
                .filter(|at| {
                    (b[0]..=b[0] + b[2]).contains(&at[0]) && (b[1]..=b[1] + b[3]).contains(&at[1])
                })
                .count();
            tables.bounds.iter().any(|(t, ruled)| {
                (t[0]..=t[2]).contains(&centre[0])
                    && (t[1]..=t[3]).contains(&centre[1])
                    // A box as high as a row holding a cell is the shade of
                    // that row; a field of a screen leaves room about it.
                    && (*ruled
                        || holds >= 2
                        || (holds == 1
                            && pitch.is_some_and(|pitch| (b[3] - pitch).abs() <= 0.15 * pitch)))
            })
        })
    };
    let Some(record) = picture.as_object_mut() else {
        return;
    };
    for key in ["shapes", "controls"] {
        if let Some(items) = record.get_mut(key).and_then(Value::as_array_mut) {
            items.retain(|item| !within(item));
        }
    }
    // The choices of boxes to tick stand in rows and columns as cells do,
    // each beside its box: where half the cells the tables hold stand on
    // the lines of such boxes, the words are choices and no table.
    let marks: Vec<[f64; 4]> = record
        .get("marks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|mark| serde_json::from_value(mark["box"].clone()).ok())
        .collect();
    let chosen = tables
        .held
        .iter()
        .filter(|at| {
            marks
                .iter()
                .any(|mark: &[f64; 4]| (at[1] - mark[1] - mark[3] / 2.0).abs() <= mark[3])
        })
        .count();
    let most = tables.held.len() >= 4
        && 2 * tables.held.len() >= tables.cells
        && 2 * chosen < tables.held.len();
    let fields = record
        .get("controls")
        .and_then(Value::as_array)
        .is_some_and(|controls| {
            controls
                .iter()
                .any(|control| matches!(control["kind"].as_str(), Some("input" | "select")))
        });
    let kind = record.get("kind").and_then(Value::as_str).unwrap_or("");
    if (kind == "screen" && !fields) || (most && matches!(kind, "text" | "other")) {
        record.insert("kind".into(), json!(if most { "table" } else { "text" }));
    }
    if record.get("kind").and_then(Value::as_str) != Some("screen") {
        record.remove("controls");
    }
}

/// The steepest slant, in degrees, a picture is turned level from: what
/// stands further from level is drawn so, and a page turned on its side is
/// no slant.
const MAX_SLANT: f64 = 6.0;
/// The least slant, in degrees, a picture is turned level from.
const MIN_SLANT: f64 = 0.3;
/// How much more the rows of a picture turned level must gather its dark
/// pixels than its rows as it stands do, for it to be slanted.
const SLANT_GAIN: f64 = 1.08;
/// The longest side, in pixels, of the picture a slant is measured in, and
/// the most dark pixels it is measured by.
const SLANT_SIDE: usize = 1000;
const SLANT_PIXELS: usize = 300_000;

/// How far a picture of `width` by `height` opaque BGRA `pixels` is slanted,
/// in degrees as [`turned`] turns: the angle about its middle at which its
/// dark pixels gather in the fewest rows, as the lines of a text and the
/// level lines of a table and of a diagram do where they are level. 0 when
/// it gathers them little more than the picture as it stands, as a level
/// picture and one without lines do, or within [`MIN_SLANT`].
fn slant(width: usize, height: usize, pixels: &[u8]) -> f64 {
    let Some(dark) = Dark::of(width, height, pixels) else {
        return 0.0;
    };
    let (most, angle) = dark.most();
    if angle.abs() < MIN_SLANT || most < SLANT_GAIN * dark.gathered(0.0) {
        return 0.0;
    }
    angle
}

/// The angle a picture of `width` by `height` opaque BGRA `pixels` gathers
/// its dark pixels in the fewest rows at, 0 within [`MIN_SLANT`] of level,
/// where it gathers them there clearly more than at the angle `than`:
/// none where it does not, or draws too little to tell.
fn slant_rather(width: usize, height: usize, pixels: &[u8], than: f64) -> Option<f64> {
    let dark = Dark::of(width, height, pixels)?;
    let (_, angle) = dark.most();
    let angle = if angle.abs() < MIN_SLANT { 0.0 } else { angle };
    ((angle - than).abs() >= MIN_SLANT && dark.gathered(angle) >= SLANT_GAIN * dark.gathered(than))
        .then_some(angle)
}

/// The dark pixels of a picture, as [`slant`] measures them: from the
/// middle of the picture made at most [`SLANT_SIDE`] long, no more than
/// [`SLANT_PIXELS`] of them.
struct Dark {
    points: Vec<[f64; 2]>,
    /// How far from the middle they reach along either side, at most.
    reach: usize,
}

impl Dark {
    /// The dark pixels of a picture of `width` by `height` opaque BGRA
    /// `pixels`: none where it draws too few to tell an angle by.
    fn of(width: usize, height: usize, pixels: &[u8]) -> Option<Self> {
        if width < 16 || height < 16 || pixels.len() < width * height * 4 {
            return None;
        }
        let step = width.max(height).div_ceil(SLANT_SIDE).max(1);
        let (wide, high) = (width / step, height / step);
        // The lightness of each block of pixels.
        let mut light = vec![0u8; wide * high];
        for y in 0..high {
            for x in 0..wide {
                let mut sum = 0usize;
                for by in 0..step {
                    for bx in 0..step {
                        let at = ((y * step + by) * width + x * step + bx) * 4;
                        sum += (114 * usize::from(pixels[at])
                            + 587 * usize::from(pixels[at + 1])
                            + 299 * usize::from(pixels[at + 2]))
                            / 1000;
                    }
                }
                light[y * wide + x] = (sum / (step * step)) as u8;
            }
        }
        let mut shades = [0usize; 256];
        for value in &light {
            shades[usize::from(*value)] += 1;
        }
        let ground = (0..256).max_by_key(|shade| shades[*shade]).unwrap_or(255) as i32;
        let dark = |value: u8| {
            if ground >= 128 {
                i32::from(value) < ground - 40
            } else {
                i32::from(value) > ground + 40
            }
        };
        let total = light.iter().filter(|value| dark(**value)).count();
        if total < 50 {
            return None;
        }
        let every = total.div_ceil(SLANT_PIXELS).max(1);
        let centre = [wide as f64 / 2.0, high as f64 / 2.0];
        let mut points: Vec<[f64; 2]> = Vec::with_capacity(total / every + 1);
        let mut seen = 0;
        for y in 0..high {
            for x in 0..wide {
                if dark(light[y * wide + x]) {
                    if seen % every == 0 {
                        points.push([x as f64 - centre[0], y as f64 - centre[1]]);
                    }
                    seen += 1;
                }
            }
        }
        Some(Self {
            points,
            reach: wide + high,
        })
    }

    /// How much the rows gather the pixels with the picture turned level
    /// from `angle`: each pixel shared between the two rows it lies in, the
    /// rows smoothed, so that a row is no sharper for lying on whole pixels.
    fn gathered(&self, angle: f64) -> f64 {
        let reach = self.reach;
        let (sin, cos) = angle.to_radians().sin_cos();
        let mut rows = vec![0.0f64; 2 * reach + 3];
        for [dx, dy] in &self.points {
            let at = dy * cos - dx * sin + reach as f64;
            let low = at.floor();
            let part = at - low;
            rows[low as usize] += 1.0 - part;
            rows[low as usize + 1] += part;
        }
        rows.windows(3)
            .map(|three| {
                let smooth = 0.25 * three[0] + 0.5 * three[1] + 0.25 * three[2];
                smooth * smooth
            })
            .sum()
    }

    /// The angle within [`MAX_SLANT`] at which the rows gather the pixels
    /// most, to a twentieth of a degree, and how much they gather them.
    fn most(&self) -> (f64, f64) {
        let best = |angles: &mut dyn Iterator<Item = f64>| {
            angles
                .map(|angle| (self.gathered(angle), angle))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .expect("an angle")
        };
        let quarters = (MAX_SLANT * 4.0) as i32;
        let (_, coarse) = best(&mut (-quarters..=quarters).map(|quarter| f64::from(quarter) / 4.0));
        best(&mut (-5..=5).map(|part| coarse + f64::from(part) / 20.0))
    }
}

/// Turns the picture `read` level where it is slanted ([`slant`]): the
/// pixels are turned about the middle of the picture, what the turn brings
/// in from beyond the picture is its ground, and the words stand in them
/// where the engine read them. The angle it was slanted by, 0 when it is
/// left as it is: a metafile, or a picture that is level.
///
/// A table pasted on a page at an angle of its own draws more lines than
/// the text about it, and slants the picture by its own angle. Where the
/// picture is slanted as one of its tables is ([`tilted::tables`]) and,
/// without the lines of its tables, clearly tells another angle, it is
/// turned level by that, and its tables are turned level where they stand
/// ([`level_tilted`]). The words in a table slanted with the picture tell
/// its angle as its lines do, and a picture left level is not measured so:
/// the few words about a table tell an angle less surely than its lines.
fn levelled(read: &mut Read) -> f64 {
    let (width, height) = (read.width as usize, read.height as usize);
    if read.records.is_some() {
        return 0.0;
    }
    let mut angle = slant(width, height, &read.pixels);
    if angle == 0.0 {
        return 0.0;
    }
    let ground = edge_ground(width, height, &read.pixels);
    if let Some(em) = text_height(read) {
        let tables = tilted::tables(width, height, &read.pixels, em);
        if tables
            .found
            .iter()
            .any(|table| (table.angle - angle).abs() < MIN_SLANT)
            && let Some(rest) =
                slant_rather(width, height, &tables.without(&read.pixels, ground), angle)
        {
            angle = rest;
        }
    }
    if angle == 0.0 {
        return 0.0;
    }
    let pixels = &read.pixels;
    let (sin, cos) = angle.to_radians().sin_cos();
    let centre = [width as f64 / 2.0, height as f64 / 2.0];
    let mut out = vec![255u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let (dx, dy) = (x as f64 + 0.5 - centre[0], y as f64 + 0.5 - centre[1]);
            // Where the pixel stands in the picture as it was given.
            let from = [
                centre[0] + dx * cos - dy * sin - 0.5,
                centre[1] + dx * sin + dy * cos - 0.5,
            ];
            let at = (y * width + x) * 4;
            out[at..at + 3].copy_from_slice(&sampled(width, height, pixels, from, ground));
        }
    }
    // The words where they stand in the picture turned level: from where
    // the engine gives them, in the picture as far as it turned it.
    let frame = [width as f64, height as f64];
    let given = read.angle;
    for (_, rect) in read.lines.iter_mut().flatten() {
        *rect = turned(&turned(rect, given, frame), -angle, frame);
    }
    read.pixels = out;
    read.angle = 0.0;
    angle
}

/// The ground of a picture of `width` by `height` opaque BGRA `pixels`: the
/// colour most of its edge shows.
fn edge_ground(width: usize, height: usize, pixels: &[u8]) -> [u8; 3] {
    let mut edge: std::collections::HashMap<[u8; 3], usize> = std::collections::HashMap::new();
    let mut count = |x: usize, y: usize| {
        let at = (y * width + x) * 4;
        *edge
            .entry([
                pixels[at] & 0xF0,
                pixels[at + 1] & 0xF0,
                pixels[at + 2] & 0xF0,
            ])
            .or_default() += 1;
    };
    for x in 0..width {
        count(x, 0);
        count(x, height - 1);
    }
    for y in 0..height {
        count(0, y);
        count(width - 1, y);
    }
    edge.into_iter()
        .max_by_key(|(colour, count)| (*count, *colour))
        .map_or([255, 255, 255], |(colour, _)| {
            [colour[0] | 0x0F, colour[1] | 0x0F, colour[2] | 0x0F]
        })
}

/// The colour a picture of `width` by `height` opaque BGRA `pixels` shows
/// at `[x, y]`, between the middles of its pixels, as the four nearest
/// show it: beyond the picture it shows its `ground`.
fn sampled(
    width: usize,
    height: usize,
    pixels: &[u8],
    [x, y]: [f64; 2],
    ground: [u8; 3],
) -> [u8; 3] {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let mut out = [0u8; 3];
    for (channel, shade) in out.iter_mut().enumerate() {
        let sample = |x: f64, y: f64| -> f64 {
            if x < 0.0 || y < 0.0 || x >= width as f64 || y >= height as f64 {
                f64::from(ground[channel])
            } else {
                f64::from(pixels[(y as usize * width + x as usize) * 4 + channel])
            }
        };
        let value = sample(x0, y0) * (1.0 - fx) * (1.0 - fy)
            + sample(x0 + 1.0, y0) * fx * (1.0 - fy)
            + sample(x0, y0 + 1.0) * (1.0 - fx) * fy
            + sample(x0 + 1.0, y0 + 1.0) * fx * fy;
        *shade = value.round().clamp(0.0, 255.0) as u8;
    }
    out
}

/// How high the words of what was `read` are, as most of them are: none
/// where no word was read.
fn text_height(read: &Read) -> Option<f64> {
    let mut heights: Vec<f64> = read
        .lines
        .iter()
        .flatten()
        .map(|(_, rect)| rect[3])
        .collect();
    heights.sort_by(f64::total_cmp);
    heights.get(heights.len() / 2).copied()
}

/// Turns the tables drawn slanted in the picture `read` level where they
/// stand ([`tilted`]): its words stand in the picture as it was given
/// rather than as the engine turned it, and those of a table where the
/// table stands turned level. The tables turned, none where each is level.
fn level_tilted(read: &mut Read) -> Vec<tilted::Tilt> {
    if read.records.is_some() {
        return vec![];
    }
    let Some(em) = text_height(read) else {
        return vec![];
    };
    let (width, height) = (read.width as usize, read.height as usize);
    let tilts = tilted::find(width, height, &read.pixels, em);
    if tilts.is_empty() {
        return tilts;
    }
    let frame = [f64::from(read.width), f64::from(read.height)];
    let given = read.angle;
    for (_, rect) in read.lines.iter_mut().flatten() {
        let stood = turned(rect, given, frame);
        let middle = [stood[0] + stood[2] / 2.0, stood[1] + stood[3] / 2.0];
        *rect = match tilts.iter().find_map(|tilt| tilt.levelled(middle)) {
            Some(at) => [
                at[0] - stood[2] / 2.0,
                at[1] - stood[3] / 2.0,
                stood[2],
                stood[3],
            ],
            None => stood,
        };
    }
    read.angle = 0.0;
    let ground = edge_ground(width, height, &read.pixels);
    read.pixels = tilted::level(width, height, &read.pixels, &tilts, ground);
    tilts
}

/// Turns the places a picture's record gives (the boxes of its shapes,
/// marks, parts and emphasized words, the ends of its lines and the area
/// its chart was read in) `angle` degrees about the middle of a picture of
/// `size`, back to where they stand in the picture that was turned level
/// by as much. A box keeps its size.
fn stand_back(value: &mut Value, angle: f64, size: [f64; 2]) {
    placed_back(value, &|[x, y]| {
        let stood = turned(&[x, y, 0.0, 0.0], angle, size);
        [stood[0], stood[1]]
    });
}

/// Tells what was found in a picture whose `tilts` were turned level where
/// they stand ([`level_tilted`]) where it stands in the picture as it was
/// given: the places of its `picture` record and of its `layout`, and the
/// angle of each region of the layout in a table turned.
fn back_from_tilts(
    tilts: &[tilted::Tilt],
    picture: Option<&mut Value>,
    layout: Option<&mut Value>,
) {
    if tilts.is_empty() {
        return;
    }
    let place = |p: [f64; 2]| tilts.iter().find_map(|tilt| tilt.given(p)).unwrap_or(p);
    if let Some(picture) = picture {
        placed_back(picture, &place);
    }
    if let Some(layout) = layout {
        turn_regions(layout, &|middle| {
            tilts
                .iter()
                .find(|tilt| tilt.given(middle).is_some())
                .map_or(0.0, |tilt| tilt.angle)
        });
        placed_back(layout, &place);
    }
}

/// Turns each region of a `layout` ([`regions`]) as far again as `by` gives
/// for the middle of its box, in degrees as [`turned`] turns.
fn turn_regions(layout: &mut Value, by: &dyn Fn([f64; 2]) -> f64) {
    for region in layout["regions"].as_array_mut().into_iter().flatten() {
        let Ok([x, y, w, h]) = serde_json::from_value::<[f64; 4]>(region["box"].clone()) else {
            continue;
        };
        let angle = region["angle"].as_f64().unwrap_or(0.0) + by([x + w / 2.0, y + h / 2.0]);
        region["angle"] = json!((angle * 10.0).round() / 10.0);
    }
}

/// Moves the places a picture's record gives, as [`stand_back`] names them,
/// to where `place` puts the point each stands at: a box by its middle,
/// its size kept.
fn placed_back(value: &mut Value, place: &dyn Fn([f64; 2]) -> [f64; 2]) {
    let numbers = |value: &Value| -> Option<Vec<f64>> {
        value.as_array()?.iter().map(Value::as_f64).collect()
    };
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                match (key.as_str(), numbers(item).as_deref()) {
                    ("box" | "plot", Some([x, y, w, h])) => {
                        let middle = place([x + w / 2.0, y + h / 2.0]);
                        *item = json!([
                            (middle[0] - w / 2.0).round() as i64,
                            (middle[1] - h / 2.0).round() as i64,
                            w.round() as i64,
                            h.round() as i64
                        ]);
                    }
                    ("points", _) => {
                        for point in item.as_array_mut().into_iter().flatten() {
                            if let Some([x, y]) = numbers(point).as_deref() {
                                let at = place([*x, *y]);
                                *point = json!([at[0].round() as i64, at[1].round() as i64]);
                            }
                        }
                    }
                    _ => placed_back(item, place),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                placed_back(item, place);
            }
        }
        _ => {}
    }
}

/// What the picture `read` shows besides its words, with the words as
/// they stand in it.
fn shown(read: &Read) -> Option<Value> {
    let mut line = 0;
    let words: Vec<crate::picture::Word> = read
        .lines
        .iter()
        .flat_map(|words| {
            line += 1;
            words.iter().map(move |(text, rect)| (text, rect, line))
        })
        .map(|(text, rect, line)| crate::picture::Word {
            text: text.clone(),
            rect: read.stood(rect),
            line,
        })
        .collect();
    let seen = crate::picture::Seen {
        width: read.width as usize,
        height: read.height as usize,
        pixels: &read.pixels,
        words: &words,
    };
    // A metafile says what it draws; other pictures show it.
    match &read.records {
        Some(records) => crate::picture::of_metafile(records, &seen),
        None => crate::picture::of_pixels(&seen),
    }
}

/// A line read as one letter that is as likely a line, a box or a dot of
/// the picture: the models read a stroke beside a label as a letter, and
/// the head of an arrow as 4. A head or a mark they read as another letter
/// (V, A, D, 中) is told by what is drawn there, which is filled in
/// ([`signs::filled`]).
const STROKES: &str = "Il1|!-_=.,'`~•・ー一〇O0o口ロ■□●○◆4";

/// Joins what the PP-OCRv6 models read (`lines`, each word where it stands
/// in the picture) to what the engine of Windows read. A line both read
/// alike stays as Windows gave it, its words where the engine placed them.
/// A line only the models read is added. A line they read otherwise is
/// taken as the models read it, in place of the words of Windows there:
/// the models misread a letter where the engine misreads four, and the
/// engine misreads the same way however a line is shown to it (0 as e, 1
/// as I), so that its readings agreeing tells nothing. Where both read the
/// same words on one row but for their letters, each word is taken as the
/// models read it, from where to where Windows placed it: the models tell
/// a letter about its middle, and their words stand half a letter along.
/// Gives how many lines are taken as the models read them.
fn with_model(read: &mut Read, lines: Lines, own: &words::Own) -> usize {
    let size = [read.width as usize, read.height as usize];
    let frame = [f64::from(read.width), f64::from(read.height)];
    let within = |b: &[f64; 4], rect: &[f64; 4]| {
        let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        x >= b[0] - 2.0 && x <= b[2] + 2.0 && y >= b[1] - 2.0 && y <= b[3] + 2.0
    };
    // The words Windows read in a box of the picture.
    let first = |lines: &Lines, angle: f64, b: &[f64; 4]| -> Lines {
        lines
            .iter()
            .map(|line| {
                line.iter()
                    .map(|(text, rect)| (text.clone(), turned(rect, angle, frame)))
                    .filter(|(_, rect)| within(b, rect))
                    .collect::<Vec<_>>()
            })
            .filter(|line| !line.is_empty())
            .collect()
    };
    // Where numbers stand written, each by itself: those Windows read, and
    // those of the models that are no letter a stroke is read as.
    let digits = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
    let numbers: Vec<[f64; 4]> = read
        .lines
        .iter()
        .flatten()
        .map(|(text, rect)| (text, turned(rect, read.angle, frame)))
        .chain(
            lines
                .iter()
                .flatten()
                .filter(|(text, _)| !STROKES.contains(text.as_str()))
                .map(|(text, rect)| (text, *rect)),
        )
        .filter(|(text, _)| digits(text))
        .map(|(_, rect)| rect)
        .collect();
    // Whether a digit stands in a column of numbers: two others stand over
    // or under it, on lines of their own, their middles or a side in line
    // with its own. The numbers of the rows of a table stand so, and the
    // heads of arrows one under another, all read as 4, do not.
    let numbered = |rect: &[f64; 4]| {
        let near = 0.5 * rect[3];
        let mut rows: Vec<f64> = numbers
            .iter()
            .filter(|n| {
                (n[0] - rect[0]).abs() <= near
                    || (n[0] + n[2] - rect[0] - rect[2]).abs() <= near
                    || (n[0] + n[2] / 2.0 - rect[0] - rect[2] / 2.0).abs() <= near
            })
            .map(|n| n[1] + n[3] / 2.0)
            .filter(|y| (y - rect[1] - rect[3] / 2.0).abs() > rect[3])
            .collect();
        rows.sort_by(f64::total_cmp);
        rows.dedup_by(|b, a| *b - *a <= rect[3]);
        rows.len() >= 2
    };
    let mut taken = 0;
    // The lines read otherwise, each with its box.
    type Unlike = ([f64; 4], Vec<(String, [f64; 4])>);
    let mut unlike: Vec<Unlike> = vec![];
    let mut added: Lines = vec![];
    // The words of Windows that take the letters of the models, by the
    // line and place Windows gave each, a line of the models a list.
    let mut moved: Vec<Vec<(usize, usize)>> = vec![];
    for mut line in lines {
        let b = line
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, (_, r)| {
                [
                    b[0].min(r[0]),
                    b[1].min(r[1]),
                    b[2].max(r[0] + r[2]),
                    b[3].max(r[1] + r[3]),
                ]
            });
        let mut theirs = vec![std::mem::take(&mut line)];
        mend::tell(&mut theirs, own);
        let mut ours = first(&read.lines, read.angle, &b);
        mend::tell(&mut ours, own);
        let (theirs_text, ours_text) = (mend::text_of(&theirs), mend::text_of(&ours));
        let line = theirs.pop().unwrap_or_default();
        if ours.is_empty() {
            let filled = || {
                line.iter()
                    .all(|(_, rect)| signs::filled(size[0], size[1], &read.pixels, rect))
            };
            let stroke = theirs_text.chars().count() == 1
                && (filled()
                    || STROKES.contains(&theirs_text)
                        && !(digits(&theirs_text) && line.iter().all(|(_, r)| numbered(r))));
            if !stroke && !theirs_text.is_empty() {
                added.push(line);
                taken += 1;
            }
        } else if theirs_text != ours_text {
            // As many letters on one row, some read otherwise: the words
            // stay where Windows placed them, which is closer than where
            // the models tell their letters, and take the models' letters.
            let row = |text: &str| (!text.contains('\n')).then(|| text.chars().count());
            // Not where a word read otherwise stands on what is drawn
            // filled in, a mark of the picture each read as a letter: the
            // box of Windows fits the mark, and marks it as text.
            let angle = read.angle;
            let mut words: Vec<(usize, usize, [f64; 4])> = vec![];
            for (l, line) in read.lines.iter().enumerate() {
                for (w, (_, rect)) in line.iter().enumerate() {
                    let rect = turned(rect, angle, frame);
                    if within(&b, &rect) {
                        words.push((l, w, rect));
                    }
                }
            }
            words.sort_by(|a, b| a.2[0].total_cmp(&b.2[0]));
            let mut letters = theirs_text.chars();
            let told: Vec<String> = words
                .iter()
                .map(|(l, w, _)| {
                    let count = read.lines[*l][*w].0.chars().count();
                    letters.by_ref().take(count).collect()
                })
                .collect();
            let marked = words.iter().zip(&told).any(|((l, w, rect), told)| {
                read.lines[*l][*w].0 != *told && signs::filled(size[0], size[1], &read.pixels, rect)
            });
            // And where both part the row into the same words, each of
            // Windows about where the models tell theirs: Windows parts a
            // number at its comma, and reads a speck after a line whose
            // first letter it missed.
            let mut parted: Vec<&(String, [f64; 4])> = line.iter().collect();
            parted.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
            let alike = parted.len() == told.len()
                && parted.iter().zip(&told).zip(&words).all(
                    |(((text, theirs), told), (.., ours))| {
                        let middle = ours[0] + ours[2] / 2.0;
                        text.chars().count() == told.chars().count()
                            && middle >= theirs[0] - 0.25 * theirs[3]
                            && middle <= theirs[0] + theirs[2]
                    },
                );
            if row(&ours_text).is_some() && row(&ours_text) == row(&theirs_text) && alike && !marked
            {
                // From where to where along the line as Windows placed
                // it, as high as the line the models found: the height of
                // the text of a picture is told from its words.
                for (((l, w, ours), told), (_, theirs)) in words.iter().zip(told).zip(&parted) {
                    let stood = [ours[0], theirs[1], ours[2], theirs[3]];
                    read.lines[*l][*w] = (told, turned(&stood, -angle, frame));
                }
                moved.push(words.into_iter().map(|(l, w, _)| (l, w)).collect());
                taken += 1;
            } else {
                unlike.push((b, line));
            }
        }
    }
    // They are a line by themselves, as the models read them: Windows
    // may have taken them into a line with what stands over and under.
    let mut gone: Vec<(usize, usize)> = vec![];
    let mut alone: Lines = moved
        .iter()
        .map(|words| {
            let fresh: Vec<&(usize, usize)> =
                words.iter().filter(|at| !gone.contains(at)).collect();
            gone.extend(fresh.iter().copied());
            fresh
                .into_iter()
                .map(|(l, w)| read.lines[*l][*w].clone())
                .collect()
        })
        .collect();
    gone.sort_unstable();
    for (l, w) in gone.into_iter().rev() {
        read.lines[l].remove(w);
    }
    for (b, line) in unlike {
        for words in read.lines.iter_mut().chain(&mut alone) {
            words.retain(|(_, rect)| !within(&b, &turned(rect, read.angle, frame)));
        }
        added.push(line);
        taken += 1;
    }
    read.lines.retain(|line| !line.is_empty());
    read.lines
        .extend(alone.into_iter().filter(|line| !line.is_empty()));
    for line in added {
        read.lines.push(
            line.into_iter()
                .map(|(text, rect)| (text, turned(&rect, -read.angle, frame)))
                .collect(),
        );
    }
    taken
}

/// Reads the labels of a busy picture again, each by itself and several
/// ways ([`mend`]), and takes for each the reading most ways agree on in
/// place of the words first read there. Gives how many labels were read
/// otherwise than at first; none where none was, or the engine failed.
fn reread_parts(read: &mut Read, picture: &Value, known: &str, own: &words::Own) -> Option<usize> {
    let size = [read.width as usize, read.height as usize];
    let frame = [f64::from(read.width), f64::from(read.height)];
    let stood: Vec<[f64; 4]> = read
        .lines
        .iter()
        .flatten()
        .map(|(_, rect)| turned(rect, read.angle, frame))
        .collect();
    let mut heights: Vec<f64> = stood.iter().map(|rect| rect[3]).collect();
    heights.sort_by(f64::total_cmp);
    let em = heights
        .get(heights.len() / 2)
        .copied()
        .unwrap_or(16.0)
        .max(6.0);
    let parts = mend::parts(picture, &stood, em, size);
    if parts.is_empty() {
        return None;
    }
    const WAYS: [mend::Shown; 3] = [mend::Shown::Plain, mend::Shown::Twice, mend::Shown::Inked];
    let mut shown = vec![];
    let mut scales = vec![];
    for region in &parts {
        for way in WAYS {
            let (wide, high, pixels, by) = mend::part(size[0], size[1], &read.pixels, *region, way);
            scales.push(([wide, high], by));
            shown.push((wide as u32, high as u32, pixels));
        }
    }
    let readings = read_parts(shown, &read.kept).ok()?;
    let mut mended = 0;
    for (n, region) in parts.iter().enumerate() {
        // The words first read in the part, and the part read each way.
        let within = |rect: &[f64; 4]| {
            let rect = turned(rect, read.angle, frame);
            let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
            x >= region[0] as f64 - 2.0
                && x <= region[2] as f64 + 2.0
                && y >= region[1] as f64 - 2.0
                && y <= region[3] as f64 + 2.0
        };
        let first: Lines = read
            .lines
            .iter()
            .map(|line| {
                line.iter()
                    .filter(|(_, rect)| within(rect))
                    .map(|(text, rect)| (text.clone(), turned(rect, read.angle, frame)))
                    .collect::<Vec<_>>()
            })
            .filter(|line| !line.is_empty())
            .collect();
        let mut ways: Vec<Lines> = (0..WAYS.len())
            .map(|way| {
                let (lines, angle) = &readings[n * WAYS.len() + way];
                let (shown, by) = scales[n * WAYS.len() + way];
                let mut lines =
                    mend::placed(lines.clone(), *angle, shown, [region[0], region[1]], by);
                mend::tell(&mut lines, own);
                lines
            })
            .collect();
        ways.push(first);
        let texts: Vec<String> = ways.iter().map(mend::text_of).collect();
        let taken = mend::chosen(&texts, known);
        if taken == WAYS.len() || texts[taken] == texts[WAYS.len()] {
            continue;
        }
        mended += 1;
        for line in &mut read.lines {
            line.retain(|(_, rect)| !within(rect));
        }
        read.lines.retain(|line| !line.is_empty());
        for line in ways.swap_remove(taken) {
            read.lines.push(
                line.into_iter()
                    .map(|(text, rect)| (text, turned(&rect, -read.angle, frame)))
                    .collect(),
            );
        }
    }
    (mended > 0).then_some(mended)
}

/// What the engine made out of a picture: the language it read in, the size
/// of the picture as it read it, the words of each line with where each
/// stands (`[x, y, width, height]` in pixels from the top left), how far
/// it found the text turned clockwise, in degrees, and the opaque BGRA
/// pixels it read.
///
/// Where the engine finds the text turned, it turns the picture about its
/// middle until the text is level and gives the words where they stand in
/// the picture so turned, not in the picture it was given.
#[cfg_attr(not(windows), allow(dead_code))]
struct Read {
    language: String,
    width: u32,
    height: u32,
    lines: Lines,
    angle: f64,
    pixels: Vec<u8>,
    /// The enhanced metafile the pixels were drawn from, for a metafile.
    records: Option<Vec<u8>>,
    /// What the engines read in it before.
    kept: Arc<kept::Kept>,
}

/// A word's box turned `angle` degrees clockwise about the middle of a
/// picture of `size`, its own size kept.
fn turned(rect: &[f64; 4], angle: f64, size: [f64; 2]) -> [f64; 4] {
    if angle == 0.0 {
        return *rect;
    }
    let (sin, cos) = angle.to_radians().sin_cos();
    let centre = [size[0] / 2.0, size[1] / 2.0];
    let (dx, dy) = (
        rect[0] + rect[2] / 2.0 - centre[0],
        rect[1] + rect[3] / 2.0 - centre[1],
    );
    [
        centre[0] + dx * cos - dy * sin - rect[2] / 2.0,
        centre[1] + dx * sin + dy * cos - rect[3] / 2.0,
        rect[2],
        rect[3],
    ]
}

/// The words of one reading: those of each line with where each stands.
type Lines = Vec<Vec<(String, [f64; 4])>>;

/// The largest picture, in pixels, that is read a second time.
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_REREAD_PIXELS: usize = 6_000_000;
/// The share of a picture that is strokes no word was read at from which
/// it is read a second time.
#[cfg_attr(not(windows), allow(dead_code))]
const UNREAD: f64 = 0.002;

/// A picture twice its size, to be read a second time: the engine passes
/// over small words among the lines and boxes of a diagram or a chart
/// (the numbers along an axis, the label of a line) that it reads in the
/// picture enlarged. Given for a picture of `width` by `height` opaque
/// BGRA `pixels` where strokes are left that none of the `words` read
/// (boxes in the picture) cover, and twice its sides are no longer than
/// the `limit` of the engine; with its width and height.
#[cfg_attr(not(windows), allow(dead_code))]
fn enlarged(
    width: usize,
    height: usize,
    pixels: &[u8],
    words: &[[f64; 4]],
    limit: usize,
) -> Option<(usize, usize, Vec<u8>)> {
    if width < 2
        || height < 2
        || width * height > MAX_REREAD_PIXELS
        || 2 * width.max(height) > limit
        || pixels.len() < width * height * 4
    {
        return None;
    }
    let luma = |i: usize| {
        (114 * u32::from(pixels[4 * i])
            + 587 * u32::from(pixels[4 * i + 1])
            + 299 * u32::from(pixels[4 * i + 2]))
            / 1000
    };
    let mut shades = [0usize; 256];
    for i in 0..width * height {
        shades[luma(i) as usize] += 1;
    }
    let ground = (0..256).max_by_key(|shade| shades[*shade]).unwrap_or(255) as i64;
    let mut read = vec![false; width * height];
    for b in words {
        let (x0, y0) = (
            (b[0] - 2.0).max(0.0) as usize,
            (b[1] - 2.0).max(0.0) as usize,
        );
        let x1 = ((b[0] + b[2] + 2.0).ceil().max(0.0) as usize).min(width);
        let y1 = ((b[1] + b[3] + 2.0).ceil().max(0.0) as usize).min(height);
        for y in y0..y1 {
            read[y * width..][x0.min(x1)..x1].fill(true);
        }
    }
    let unread = (0..width * height)
        .filter(|i| !read[*i] && (i64::from(luma(*i)) - ground).abs() > 60)
        .count();
    if (unread as f64) < UNREAD * (width * height) as f64 {
        return None;
    }
    // Each pixel between the four it lies among.
    let (large_width, large_height) = (2 * width, 2 * height);
    let mut large = vec![255u8; large_width * large_height * 4];
    for y in 0..large_height {
        let from = (y as f64 - 0.5) / 2.0;
        let (y0, fy) = (from.floor().max(0.0) as usize, from - from.floor());
        let y1 = (y0 + 1).min(height - 1);
        let fy = if from < 0.0 { 0.0 } else { fy };
        for x in 0..large_width {
            let from = (x as f64 - 0.5) / 2.0;
            let (x0, fx) = (from.floor().max(0.0) as usize, from - from.floor());
            let x1 = (x0 + 1).min(width - 1);
            let fx = if from < 0.0 { 0.0 } else { fx };
            for c in 0..3 {
                let at = |x: usize, y: usize| f64::from(pixels[(y * width + x) * 4 + c]);
                let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
                let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
                large[(y * large_width + x) * 4 + c] =
                    (top * (1.0 - fy) + bottom * fy).round() as u8;
            }
        }
    }
    Some((large_width, large_height, large))
}

/// The height, in pixels, under which the engine reads words poorly: it
/// is made for text 20 pixels and more high.
#[cfg_attr(not(windows), allow(dead_code))]
const SMALL: f64 = 20.0;

/// Mends the `lines` read of a picture of `size`, its text found turned
/// `angle`, with the words read in it at twice its size (`more`, found
/// turned `more_angle`), each where it stands among the first. A word read
/// only at twice the size is added; where both readings have a word, the
/// second takes the place of a first that is small and has fewer letters:
/// the engine drops letters of small words, and reads them where the words
/// are twice as high. A small word read with as many letters stays as it
/// was first read, as the second reading misreads words the first read.
/// A word joins the line of the first reading its own line lies over, and
/// is of a line of its own where there is none.
#[cfg_attr(not(windows), allow(dead_code))]
fn reread(lines: &mut Lines, angle: f64, size: [f64; 2], more: Lines, more_angle: f64) {
    let large = [2.0 * size[0], 2.0 * size[1]];
    let within = |b: &[f64; 4], x: f64, y: f64| {
        x >= b[0] - 2.0 && x <= b[0] + b[2] + 2.0 && y >= b[1] - 2.0 && y <= b[1] + b[3] + 2.0
    };
    let middle = |b: &[f64; 4]| (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
    for line in more {
        let mut home = None;
        let mut taken: Vec<(String, [f64; 4])> = vec![];
        for (text, rect) in line {
            // A line or a box read as letters says nothing: the enlarged
            // picture has more of those.
            if text.chars().all(|c| "一二三ー―-—_=ロ口□|｜l".contains(c)) {
                continue;
            }
            // Where it stands in the picture, then where the first reading
            // would give it.
            let stood = turned(&rect, more_angle, large).map(|n| n / 2.0);
            let rect = turned(&stood, -angle, size);
            let (x, y) = middle(&rect);
            let mut over: Vec<(usize, usize)> = vec![];
            for (l, words) in lines.iter().enumerate() {
                for (w, (_, read)) in words.iter().enumerate() {
                    let (rx, ry) = middle(read);
                    if within(read, x, y) || within(&rect, rx, ry) {
                        over.push((l, w));
                    }
                }
            }
            let Some((first, _)) = over.first().copied() else {
                taken.push((text, rect));
                continue;
            };
            home.get_or_insert(first);
            let letters: usize = over
                .iter()
                .map(|(l, w)| lines[*l][*w].0.chars().count())
                .sum();
            if over.iter().all(|(l, w)| lines[*l][*w].1[3] < SMALL)
                && text.chars().count() > letters
            {
                for (l, w) in over.into_iter().rev() {
                    lines[l].remove(w);
                }
                taken.push((text, rect));
            }
        }
        if taken.is_empty() {
            continue;
        }
        match home {
            Some(home) => {
                lines[home].extend(taken);
                lines[home].sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
            }
            None => lines.push(taken),
        }
    }
    lines.retain(|line| !line.is_empty());
}

impl Read {
    /// Where a word stands in the picture it was read in: where the engine
    /// gives it, turned back about the middle of the picture as far as the
    /// engine found the text turned, its size kept.
    fn stood(&self, rect: &[f64; 4]) -> [f64; 4] {
        turned(
            rect,
            self.angle,
            [f64::from(self.width), f64::from(self.height)],
        )
    }
}

impl Read {
    /// Whether the text is level in the picture it was read in, rather
    /// than in the picture as the engine turned it. The engine finds the
    /// text of some level pictures turned (the slanted lines of a diagram
    /// mislead it): the lines it read then run more level in the picture
    /// than where it gives them. Without lines long enough to tell, the
    /// text is turned as the engine found.
    fn level(&self) -> bool {
        if self.angle == 0.0 {
            return true;
        }
        // How far from level the lines run, as the engine gives them and
        // in the picture: the middle of their slopes.
        let slopes = |place: &dyn Fn(&[f64; 4]) -> [f64; 4]| {
            let mut slopes: Vec<f64> = self
                .lines
                .iter()
                .filter_map(|line| {
                    let (first, last) = (place(&line.first()?.1), place(&line.last()?.1));
                    let run = (last[0] + last[2] / 2.0) - (first[0] + first[2] / 2.0);
                    let rise = (last[1] + last[3] / 2.0) - (first[1] + first[3] / 2.0);
                    (line.len() >= 3 && run >= 4.0 * first[3].max(last[3]))
                        .then(|| (rise / run).abs())
                })
                .collect();
            slopes.sort_by(f64::total_cmp);
            slopes.get(slopes.len() / 2).copied()
        };
        match (slopes(&|rect| *rect), slopes(&|rect| self.stood(rect))) {
            (Some(given), Some(stood)) => stood < given,
            _ => false,
        }
    }
}

/// Marks an engine reads a line drawn down the picture as.
const RULE_MARKS: [char; 6] = [':', '・', '|', '¦', '·', ';'];
/// Marks an engine reads the strokes of a dashed line down the picture as.
const DASH_MARKS: [char; 7] = ['.', '!', '。', '\'', '`', ',', '、'];

/// Whether a pixel of what was `read` is drawn on: far from the shade most
/// of the picture has.
fn drawn_of(read: &Read) -> impl Fn(usize, usize) -> bool + '_ {
    let (width, height) = (read.width as usize, read.height as usize);
    let luma = move |x: usize, y: usize| {
        let p = &read.pixels[4 * (y * width + x)..];
        (114 * u32::from(p[0]) + 587 * u32::from(p[1]) + 299 * u32::from(p[2])) / 1000
    };
    let mut shades = [0usize; 256];
    for y in (0..height).step_by(7) {
        for x in (0..width).step_by(7) {
            shades[luma(x, y) as usize] += 1;
        }
    }
    let ground = (0..256).max_by_key(|shade| shades[*shade]).unwrap_or(255) as u32;
    move |x: usize, y: usize| x < width && y < height && luma(x, y).abs_diff(ground) >= 64
}

/// Where the upright lines of `rules` that pass the height `middle` stand
/// between `from` and `to`, from the left: lines closer than half a height
/// of the text `em` are one.
fn upright_between(rules: &[Rule], middle: f64, [from, to]: [f64; 2], em: f64) -> Vec<f64> {
    let mut cuts: Vec<f64> = rules
        .iter()
        .filter(|rule| {
            !rule.level
                && rule.from <= middle
                && rule.to >= middle
                && rule.at > from
                && rule.at < to
        })
        .map(|rule| rule.at)
        .collect();
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|b, a| *b - *a < 0.5 * em);
    cuts
}

/// The most cells read again of one picture.
const MAX_CELLS: usize = 160;

/// Reads again, cell by cell, the words read across the upright lines a
/// picture rules: an engine reads the texts of cells side by side as one
/// word where the line between them is thin or dashed, and which of its
/// letters stand on which side the word does not say. Each part of such a
/// word between two lines is shown to the engine by itself, twice its
/// size, and what it reads there takes that part of the word's place
/// where it is about as long as the letters of the word that stand there;
/// a part it reads nothing like of keeps those letters. How many words
/// were read so; none where the text is not level in the picture, where a
/// metafile wrote the words or where no word crosses a line.
fn reread_cells(read: &mut Read, own: &words::Own) -> Option<usize> {
    if read.records.is_some() || !read.level() {
        return None;
    }
    let (width, height) = (read.width as usize, read.height as usize);
    let frame = [f64::from(read.width), f64::from(read.height)];
    let mut heights: Vec<f64> = read
        .lines
        .iter()
        .flatten()
        .map(|(_, rect)| rect[3])
        .collect();
    heights.sort_by(f64::total_cmp);
    let em = heights.get(heights.len() / 2).copied()?.max(1.0);
    let rules = pixel_rules(width, height, &read.pixels, em);
    if !rules.iter().any(|rule| !rule.level) {
        return None;
    }
    // Each word a line runs through, with the parts of it between lines.
    let mut crossed: Vec<(usize, usize, Vec<[usize; 4]>)> = vec![];
    let mut shown = vec![];
    let mut scales = vec![];
    'lines: for (l, line) in read.lines.iter().enumerate() {
        for (w, (text, rect)) in line.iter().enumerate() {
            if text.chars().count() < 2 {
                continue;
            }
            let rect = read.stood(rect);
            let cuts = upright_between(
                &rules,
                rect[1] + rect[3] / 2.0,
                [rect[0] + 0.25 * em, rect[0] + rect[2] - 0.25 * em],
                em,
            );
            if cuts.is_empty() {
                continue;
            }
            if shown.len() + cuts.len() + 1 > MAX_CELLS {
                break 'lines;
            }
            let mut edges = vec![rect[0] - 0.3 * em];
            edges.extend(cuts);
            edges.push(rect[0] + rect[2] + 0.3 * em);
            let regions: Vec<[usize; 4]> = edges
                .windows(2)
                .map(|pair| {
                    [
                        (pair[0] + 3.0).max(0.0) as usize,
                        (rect[1] - 0.2 * rect[3]).max(0.0) as usize,
                        ((pair[1] - 3.0).max(0.0) as usize).min(width),
                        ((rect[1] + 1.2 * rect[3]).max(0.0) as usize).min(height),
                    ]
                })
                .collect();
            for region in &regions {
                let (wide, high, pixels, by) =
                    mend::part(width, height, &read.pixels, *region, mend::Shown::Twice);
                scales.push(([wide, high], by));
                shown.push((wide as u32, high as u32, pixels));
            }
            crossed.push((l, w, regions));
        }
    }
    if crossed.is_empty() {
        return None;
    }
    let readings = read_parts(shown, &read.kept).ok()?;
    let letters = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace() && !RULE_MARKS.contains(c))
            .count()
    };
    let drawn = drawn_of(read);
    let mut at = 0;
    let mut taken: Vec<(usize, usize)> = vec![];
    let mut added: Lines = vec![];
    for (l, w, regions) in crossed {
        // The letters of the word that stand in each part, as near as the
        // word tells: what a part read alone must be about as long as.
        let (text, rect) = &read.lines[l][w];
        let stood = read.stood(rect);
        let told = parted(
            vec![(text.as_str(), stood, stood[1] + stood[3], stood[3])],
            &rules,
            em,
            &drawn,
        );
        let mut cells: Lines = vec![];
        let mut reread = false;
        for region in &regions {
            let (lines, angle) = &readings[at];
            let (size, by) = scales[at];
            at += 1;
            let mut lines = mend::placed(lines.clone(), *angle, size, [region[0], region[1]], by);
            mend::tell(&mut lines, own);
            let alone: Vec<(String, [f64; 4])> = lines.into_iter().flatten().collect();
            let there: Vec<(String, [f64; 4])> = told
                .iter()
                .filter(|(_, rect, ..)| {
                    let middle = rect[0] + rect[2] / 2.0;
                    middle >= region[0] as f64 - 3.0 && middle <= region[2] as f64 + 3.0
                })
                .map(|(text, rect, ..)| ((*text).to_owned(), *rect))
                .collect();
            let count = |words: &[(String, [f64; 4])]| -> usize {
                words.iter().map(|(text, _)| letters(text)).sum()
            };
            let (now, was) = (count(&alone), count(&there).max(1));
            // A part of a letter or two is read worse alone than in its
            // word: an engine makes nothing of a digit by itself.
            let cell = if now > 0 && 10 * now >= 6 * was && 10 * now <= 15 * was {
                reread = true;
                alone
            } else {
                there
            };
            if !cell.is_empty() {
                cells.push(cell);
            }
        }
        if !reread || cells.is_empty() {
            continue;
        }
        taken.push((l, w));
        added.extend(cells.into_iter().map(|cell| {
            cell.into_iter()
                .map(|(text, rect)| (text, turned(&rect, -read.angle, frame)))
                .collect::<Vec<_>>()
        }));
    }
    drop(drawn);
    if taken.is_empty() {
        return None;
    }
    for (l, line) in read.lines.iter_mut().enumerate() {
        let mut w = 0;
        line.retain(|_| {
            w += 1;
            !taken.contains(&(l, w - 1))
        });
    }
    read.lines.retain(|line| !line.is_empty());
    read.lines.extend(added);
    Some(taken.len())
}

/// Tells the signs that stand alone in the cells of the `tables` a
/// picture's words are laid out in by their shapes ([`signs`]): a circle,
/// a cross, a dash. An engine reads them as letters like them or not at
/// all. A sign takes the place of the one letter read where it stands, if
/// that is a letter an engine reads the sign as, and is left alone where
/// anything else was read; it is no sign in the diagram or the chart the
/// `picture` draws, nor where the picture has a box to tick. How many
/// signs were told; none where the text is not level in the picture or a
/// metafile wrote the words.
fn signed(
    read: &mut Read,
    tables: &Tabled,
    picture: Option<&Value>,
    diagram: Option<[f64; 4]>,
) -> Option<usize> {
    if read.records.is_some()
        || tables.bounds.is_empty()
        || picture.is_some_and(|picture| picture.get("chart").is_some())
        || !read.level()
    {
        return None;
    }
    let frame = [f64::from(read.width), f64::from(read.height)];
    let mut heights: Vec<f64> = read
        .lines
        .iter()
        .flatten()
        .map(|(_, rect)| rect[3])
        .collect();
    heights.sort_by(f64::total_cmp);
    let em = heights.get(heights.len() / 2).copied()?.max(1.0);
    let within: Vec<[f64; 4]> = tables.bounds.iter().map(|(bounds, _)| *bounds).collect();
    let found = signs::find(
        read.width as usize,
        read.height as usize,
        &read.pixels,
        em,
        &within,
    );
    // The boxes to tick and the fields of a screen: `[x0, y0, x1, y1]`.
    let boxes: Vec<[f64; 4]> = ["marks", "controls"]
        .iter()
        .filter_map(|key| picture?.get(key)?.as_array())
        .flatten()
        .filter_map(|record| serde_json::from_value::<[f64; 4]>(record["box"].clone()).ok())
        .map(|b| [b[0], b[1], b[0] + b[2], b[1] + b[3]])
        .chain(diagram)
        .collect();
    let mut told = 0;
    for sign in found {
        let b = sign.bounds.map(|n| n as f64);
        let middle = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
        let holds =
            |b: &[f64; 4], [x, y]: [f64; 2]| x >= b[0] && x <= b[2] && y >= b[1] && y <= b[3];
        if boxes.iter().any(|other| holds(other, middle)) {
            continue;
        }
        // What was read where the sign stands.
        let mut over = vec![];
        for (l, line) in read.lines.iter().enumerate() {
            for (w, (text, rect)) in line.iter().enumerate() {
                let r = read.stood(rect);
                if holds(&[r[0], r[1], r[0] + r[2], r[1] + r[3]], middle)
                    || holds(&b, [r[0] + r[2] / 2.0, r[1] + r[3] / 2.0])
                {
                    over.push((l, w, text.as_str()));
                }
            }
        }
        let like = signs::read_as(sign.text);
        if over.iter().any(|(_, _, text)| {
            let mut letters = text.chars();
            !(letters.next().is_some_and(|c| like.contains(c)) && letters.next().is_none())
        }) {
            continue;
        }
        let over: Vec<(usize, usize)> = over.into_iter().map(|(l, w, _)| (l, w)).collect();
        for (l, line) in read.lines.iter_mut().enumerate() {
            let mut w = 0;
            line.retain(|_| {
                w += 1;
                !over.contains(&(l, w - 1))
            });
        }
        read.lines.retain(|line| !line.is_empty());
        let rect = [b[0], b[1], b[2] - b[0], b[3] - b[1]];
        read.lines.push(vec![(
            sign.text.to_owned(),
            turned(&rect, -read.angle, frame),
        )]);
        told += 1;
    }
    (told > 0).then_some(told)
}

/// The `words` (each with its box, the bottom and the height of its line)
/// with those an upright line of `rules` runs through parted there: an
/// engine reads the texts of cells side by side as one word where the line
/// between them is thin or dashed. The letters are taken to be as wide as
/// each other, those of Latin script half as wide, and to stand where the
/// word's box is `inked`: the space the cells leave beside the line holds
/// none of them. A mark the line itself was read as is left out.
fn parted<'a>(
    words: Vec<(&'a str, [f64; 4], f64, f64)>,
    rules: &[Rule],
    em: f64,
    inked: &dyn Fn(usize, usize) -> bool,
) -> Vec<(&'a str, [f64; 4], f64, f64)> {
    let mark = |c: char| c.is_whitespace() || RULE_MARKS.contains(&c);
    // The strokes of a dashed line are read as smaller marks too, alone
    // or at the end of the word beside the line.
    let stroke = |c: char| mark(c) || DASH_MARKS.contains(&c);
    let mut out = Vec::with_capacity(words.len());
    for (text, rect, bottom, height) in words {
        let middle = rect[1] + rect[3] / 2.0;
        let through = |from: f64, to: f64| upright_between(rules, middle, [from, to], em);
        // A mark alone on a line is the line.
        if !text.trim().is_empty()
            && text.chars().all(stroke)
            && !through(rect[0] - 0.3 * em, rect[0] + rect[2] + 0.3 * em).is_empty()
        {
            continue;
        }
        // A mark at the end of a word that a line runs by is the line.
        let letters = text.chars().count().max(1) as f64;
        let (mut text, mut rect) = (text, rect);
        if !through(rect[0] - 0.3 * em, rect[0] + 0.3 * em).is_empty() {
            let kept = text.trim_start_matches(stroke);
            if !kept.is_empty() && kept.len() < text.len() {
                let gone = (text.chars().count() - kept.chars().count()) as f64 / letters;
                rect = [
                    rect[0] + rect[2] * gone,
                    rect[1],
                    rect[2] * (1.0 - gone),
                    rect[3],
                ];
                text = kept;
            }
        }
        if !through(rect[0] + rect[2] - 0.3 * em, rect[0] + rect[2] + 0.3 * em).is_empty() {
            let kept = text.trim_end_matches(stroke);
            if !kept.is_empty() && kept.len() < text.len() {
                let gone = (text.chars().count() - kept.chars().count()) as f64 / letters;
                rect = [rect[0], rect[1], rect[2] * (1.0 - gone), rect[3]];
                text = kept;
            }
        }
        let cuts = through(rect[0] + 0.25 * em, rect[0] + rect[2] - 0.25 * em);
        if cuts.is_empty() || text.chars().count() < 2 {
            out.push((text, rect, bottom, height));
            continue;
        }
        // The columns of the box its letters stand in: those from the
        // first inked to the last, without the gaps wider than letters
        // leave and without the lines themselves.
        let (left, right) = (
            rect[0].max(0.0) as usize,
            (rect[0] + rect[2]).max(0.0) as usize,
        );
        let (top, foot) = (
            (rect[1] + 0.15 * rect[3]).max(0.0) as usize,
            (rect[1] + 0.85 * rect[3]).max(0.0) as usize,
        );
        let drawn: Vec<bool> = (left..right)
            .map(|x| {
                !cuts.iter().any(|cut| (x as f64 - cut).abs() <= 2.5)
                    && (top..=foot).any(|y| inked(x, y))
            })
            .collect();
        let mut lettered: Vec<usize> = vec![];
        let mut last: Option<usize> = None;
        for (n, on) in drawn.iter().enumerate() {
            if !on {
                continue;
            }
            if let Some(last) = last
                && ((n - last) as f64) <= 0.4 * em
            {
                lettered.extend(left + last + 1..left + n);
            }
            lettered.push(left + n);
            last = Some(n);
        }
        let place = |share: f64| -> f64 {
            if lettered.is_empty() {
                return rect[0] + rect[2] * share;
            }
            let at = share * lettered.len() as f64;
            match lettered.get(at as usize) {
                Some(x) => *x as f64 + at.fract(),
                None => lettered[lettered.len() - 1] as f64 + 1.0,
            }
        };
        let wide = |c: char| if c.is_ascii() { 1.0 } else { 2.0 };
        let total: f64 = text.chars().filter(|c| !c.is_whitespace()).map(wide).sum();
        if total <= 0.0 {
            out.push((text, rect, bottom, height));
            continue;
        }
        // Where each letter begins, and where the text ends.
        let mut starts: Vec<(usize, f64)> = vec![];
        let mut along = 0.0;
        for (at, c) in text.char_indices() {
            starts.push((at, place(along / total)));
            if !c.is_whitespace() {
                along += wide(c);
            }
        }
        starts.push((text.len(), place(1.0)));
        let mut from = 0;
        let mut pieces: Vec<(usize, usize)> = vec![];
        for cut in cuts {
            let nearest = (from + 1..starts.len() - 1).min_by(|a, b| {
                (starts[*a].1 - cut)
                    .abs()
                    .total_cmp(&(starts[*b].1 - cut).abs())
            });
            if let Some(nearest) = nearest {
                pieces.push((from, nearest));
                from = nearest;
            }
        }
        pieces.push((from, starts.len() - 1));
        for (first, last) in pieces {
            let piece = &text[starts[first].0..starts[last].0];
            let kept = piece.trim_matches(mark);
            if kept.is_empty() {
                continue;
            }
            // The box of the letters kept.
            let begin = starts[first].0 + (piece.len() - piece.trim_start_matches(mark).len());
            let end = begin + kept.len();
            let x = |byte: usize| {
                starts
                    .iter()
                    .find(|(at, _)| *at >= byte)
                    .map_or(rect[0] + rect[2], |(_, x)| *x)
            };
            let (x0, x1) = (x(begin), x(end));
            out.push((
                kept,
                [x0, rect[1], (x1 - x0).max(1.0), rect[3]],
                bottom,
                height,
            ));
        }
    }
    out
}

/// The size of text the layout's measures are made for: a picture's words
/// are laid out at the scale its lines of text are this high.
const TEXT_SIZE: f64 = 10.0;
/// The most pixels a picture's rulings are looked for in.
const MAX_RULED_PIXELS: usize = 80_000_000;

/// The text of what was `read`, in the order it is read, and its layout:
/// none when no word was made out. `diagram` is the box of the diagram the
/// picture draws (`[x0, y0, x1, y1]` in its pixels), where it draws one:
/// the lines in it rule no table.
fn laid(read: &Read, diagram: Option<[f64; 4]>) -> (String, Option<Value>, Tabled) {
    // The words are laid out where the text is level: in the picture, or
    // in the picture as the engine turned it.
    let level = read.level();
    let placed: Vec<Vec<(&str, [f64; 4])>> = read
        .lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|(text, rect)| (text.as_str(), if level { read.stood(rect) } else { *rect }))
                .collect()
        })
        .collect();
    // Each word with the bottom and height of its line. A line the engine
    // read downwards, as it reads the words of a narrow column, is no line
    // of the page: each of its words stands by itself.
    let mut words: Vec<(&str, [f64; 4], f64, f64)> = vec![];
    let mut heights = vec![];
    for line in &placed {
        let fold = |pick: fn(&[f64; 4]) -> f64, least: bool| {
            line.iter().map(|(_, r)| pick(r)).fold(
                if least { f64::MAX } else { f64::MIN },
                if least { f64::min } else { f64::max },
            )
        };
        let (left, right) = (fold(|r| r[0], true), fold(|r| r[0] + r[2], false));
        let (top, bottom) = (fold(|r| r[1], true), fold(|r| r[1] + r[3], false));
        if line.is_empty() || bottom <= top {
            continue;
        }
        if line.len() > 1 && bottom - top > 1.5 * (right - left) {
            for (text, rect) in line {
                heights.push(rect[3]);
                words.push((text, *rect, rect[1] + rect[3], rect[3]));
            }
            continue;
        }
        heights.push(bottom - top);
        for (text, rect) in line {
            words.push((text, *rect, bottom, bottom - top));
        }
    }
    if words.is_empty() {
        return (String::new(), None, Tabled::default());
    }
    heights.sort_by(f64::total_cmp);
    let em = heights[heights.len() / 2].max(1.0);
    let scale = TEXT_SIZE / em;
    // What parts the cells of a picture is looked for where its text is
    // level: the lines darker than its ground, and where it changes from
    // one shade to another along a straight line, which a line darker than
    // the ground does too.
    let (width, height) = (read.width as usize, read.height as usize);
    let dark = if level {
        pixel_rules(width, height, &read.pixels, em)
    } else {
        vec![]
    };
    // A change of shade where a dark line is drawn is that line. Where most
    // of it is, the rest of it rules by itself where it is long enough to be
    // the side of a cell: a dark line is too short to be found along a
    // narrow cell, as that of a column of single digits is.
    let changes: Vec<Rule> = if level {
        let boxes: Vec<[f64; 4]> = words.iter().map(|word| word.1).collect();
        edges::separators(width, height, &read.pixels, em, &boxes)
            .into_iter()
            .flat_map(|change| {
                let long = change.to - change.from;
                let rest = uncovered(&change, &dark, 0.35 * em);
                let drawn = long - rest.iter().map(|piece| piece.to - piece.from).sum::<f64>();
                if drawn < 0.9 * long {
                    vec![change]
                } else {
                    rest.into_iter()
                        .filter(|piece| piece.to - piece.from >= 1.5 * em)
                        .collect()
                }
            })
            .collect()
    } else {
        vec![]
    };
    // The diagram is where the picture is, as the words are when level.
    let figures: Vec<([f64; 4], bool)> = diagram
        .filter(|_| level)
        .map(|b| {
            (
                [b[0] - em, b[1] - em, b[2] + em, b[3] + em].map(|n| n * scale),
                true,
            )
        })
        .into_iter()
        .collect();
    let scaled = |rules: &[Rule]| -> Vec<Rule> {
        rules
            .iter()
            .map(|rule| Rule {
                level: rule.level,
                at: rule.at * scale,
                from: rule.from * scale,
                to: rule.to * scale,
            })
            .collect()
    };
    // The words laid out as the lines `rules` part them, with the changes
    // of shade `more` that rule cells where those lines do not
    // ([`page_layout::ruling_edges`]).
    let arrange = |rules: &[Rule], more: &[Rule]| {
        let all: Vec<Rule> = rules.iter().chain(more).copied().collect();
        let words = if all.iter().any(|rule| !rule.level) {
            parted(words.clone(), &all, em, &drawn_of(read))
        } else {
            words.clone()
        };
        // The words of one row of the picture stand on one line: the lines
        // the engine reads side by side reach a little higher or lower
        // each, by the letters they hold (a comma, a letter with a tail),
        // which is no difference of the page. Lines that share half their
        // height are of one row, as high as most of them are, and its words
        // stand with its middle at theirs. A line of low marks alone, as a
        // dash is, is as high as text is.
        let middle = |(_, _, bottom, height): &(&str, [f64; 4], f64, f64)| bottom - height / 2.0;
        let mut order: Vec<usize> = (0..words.len()).collect();
        order.sort_by(|a, b| middle(&words[*a]).total_cmp(&middle(&words[*b])));
        let mut rows: Vec<Vec<usize>> = vec![];
        // Where the row being gathered reaches from and to, as its lines do
        // on average.
        let mut reach = (f64::MIN, f64::MIN);
        for i in order {
            let (bottom, height) = (words[i].2, words[i].3.max(0.6 * em));
            let top = bottom - height;
            let shared = bottom.min(reach.1) - top.max(reach.0);
            match rows.last_mut() {
                Some(row) if shared >= 0.5 * height.min(reach.1 - reach.0) => {
                    let n = (row.len() + 1) as f64;
                    reach = (
                        reach.0 + (top - reach.0) / n,
                        reach.1 + (bottom - reach.1) / n,
                    );
                    row.push(i);
                }
                _ => {
                    reach = (top, bottom);
                    rows.push(vec![i]);
                }
            }
        }
        let mut placed_at = vec![(0.0, 0.0); words.len()];
        for row in rows {
            let mut high: Vec<f64> = row.iter().map(|i| words[*i].3.max(0.6 * em)).collect();
            high.sort_by(f64::total_cmp);
            let size = if high[0] < 0.61 * em && high[high.len() - 1] < 0.61 * em {
                em
            } else {
                high[high.len() / 2]
            };
            let at = row.iter().map(|i| middle(&words[*i])).sum::<f64>() / row.len() as f64;
            for i in row {
                // The line the letters stand on lies under their middle by
                // their height, not by that of the box a line was found in:
                // the models box a line of the usual text taller than it is.
                placed_at[i] = (size, at + 0.3 * size.min(1.15 * em));
            }
        }
        let shown: Vec<Shown<'_>> = words
            .iter()
            .zip(&placed_at)
            .map(|((text, rect, ..), (size, baseline))| Shown {
                text,
                x: rect[0] * scale,
                y: baseline * scale,
                width: rect[2] * scale,
                size: size * scale,
                upright: true,
                invisible: false,
                unit: None,
            })
            .collect();
        let mut rules = scaled(rules);
        if !more.is_empty() {
            let more = page_layout::ruling_edges(&rules, scaled(more), &shown);
            rules.extend(more);
        }
        let layout = page_layout::ruled_layout(&shown, rules, &[], &[], &figures, None);
        drop(shown);
        (words, layout)
    };
    // The picture is laid out by the dark lines alone, by all that parts
    // its shades, and by the dark lines with the changes of shade that rule
    // cells of their own; the layout the picture bears out best is its
    // layout, the first of those that do alike.
    let both: Vec<Rule> = dark.iter().chain(&changes).copied().collect();
    let mut ways = vec![arrange(&dark, &[])];
    if !changes.is_empty() {
        ways.push(arrange(&both, &[]));
        ways.push(arrange(&dark, &changes));
    }
    // A way of laying the words out: the words, as each is placed, and the
    // layout of them.
    type Way<'a> = (Vec<(&'a str, [f64; 4], f64, f64)>, page_layout::Layout);
    let far = |(words, layout): &Way<'_>| {
        let mut cell_of = vec![usize::MAX; words.len()];
        for (n, cell) in layout.cells.iter().enumerate() {
            for piece in &cell.pieces {
                cell_of[piece.string] = n;
            }
        }
        let placed: Vec<edges::Placed> = words
            .iter()
            .zip(&cell_of)
            .enumerate()
            .map(|(i, (word, cell))| edges::Placed {
                rect: word.1,
                cell: if *cell == usize::MAX {
                    usize::MAX - i
                } else {
                    *cell
                },
            })
            .collect();
        let tables: Vec<[f64; 4]> = layout
            .table_bounds
            .iter()
            .map(|bounds| bounds.map(|n| n / scale))
            .collect();
        edges::disagreement(&placed, &both, &tables, em)
    };
    let amiss: Vec<Vec<(usize, usize, &str)>> = ways.iter().map(far).collect();
    let best = (0..ways.len())
        .min_by_key(|way| amiss[*way].len())
        .unwrap_or(0);
    let (words, layout) = ways.swap_remove(best);
    // The lines of a cell are one text on its row.
    let flat = |text: &str| {
        let mut out = String::new();
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                let apart = out.chars().next_back().zip(line.chars().next());
                if apart
                    .is_some_and(|(a, b)| !page_layout::unspaced(a) && !page_layout::unspaced(b))
                {
                    out.push(' ');
                }
            }
            out.push_str(line);
        }
        out
    };
    let mut text = String::new();
    let mut cells = vec![];
    let mut placed = vec![];
    let (mut row, mut column) = (0, 1);
    for cell in &layout.cells {
        let value = page_layout::composed(&cell.pieces, |i| words[i].0);
        if cell.row != row {
            if row > 0 {
                text.push('\n');
            }
            (row, column) = (cell.row, 1);
        }
        for _ in column..cell.column {
            text.push('\t');
        }
        column = cell.column;
        text.push_str(&flat(&value));
        let bounds = cell
            .pieces
            .iter()
            .map(|piece| {
                let rect = words[piece.string].1;
                // Where the word stands in the picture, wherever the text
                // is level.
                if level { rect } else { read.stood(&rect) }
            })
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, r| {
                [
                    b[0].min(r[0]),
                    b[1].min(r[1]),
                    b[2].max(r[0] + r[2]),
                    b[3].max(r[1] + r[3]),
                ]
            });
        placed.push(regions::Placed {
            row: cell.row,
            column: cell.column,
            bounds,
        });
        let name = crate::excel::column_name(cell.column).expect("a column of a sheet");
        cells.push(json!({
            "address":format!("{name}{}", cell.row),
            "text":value,
            "box":[
                bounds[0].round() as i64,
                bounds[1].round() as i64,
                (bounds[2] - bounds[0]).round() as i64,
                (bounds[3] - bounds[1]).round() as i64
            ]
        }));
    }
    // The tables where they lie in the picture, and the cells they hold.
    let mut tabled = Tabled {
        bounds: vec![],
        held: vec![],
        cells: layout.cells.len(),
    };
    if level {
        for (table, bounds) in layout.tables.iter().zip(&layout.table_bounds) {
            let rows = table["range"]
                .as_str()
                .and_then(|range| range.split_once(':'))
                .and_then(|(first, last)| {
                    let row = |address: &str| {
                        address
                            .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                            .parse::<u32>()
                            .ok()
                    };
                    Some(row(first)?..=row(last)?)
                });
            let Some(rows) = rows else {
                continue;
            };
            let mut ruled = false;
            for (cell, record) in layout.cells.iter().zip(&cells) {
                if rows.contains(&cell.row)
                    && let Ok(b) = serde_json::from_value::<[f64; 4]>(record["box"].clone())
                {
                    ruled |= cell.ruled;
                    tabled.held.push([b[0] + b[2] / 2.0, b[1] + b[3] / 2.0]);
                }
            }
            tabled.bounds.push((bounds.map(|n| n / scale), ruled));
        }
    }
    // The parts of the picture: its tables where they lie where the text
    // is level, the figure it draws and the blocks of the rest of its text.
    let ruled: Vec<regions::Ruled> = layout
        .tables
        .iter()
        .zip(&layout.table_bounds)
        .filter_map(|(table, bounds)| {
            let (first, last) = table["range"].as_str()?.split_once(':')?;
            let (left, top) = crate::excel::coordinate(first).ok()?;
            let (right, bottom) = crate::excel::coordinate(last).ok()?;
            Some(regions::Ruled {
                range: [left, top, right, bottom],
                bounds: level.then(|| bounds.map(|n| n / scale)),
            })
        })
        .collect();
    let parts = regions::regions(&placed, &ruled, diagram.filter(|_| level), em);
    let layout = json!({
        "size":[read.width, read.height],
        "cells":cells,
        "merges":layout.merges,
        "tables":layout.tables,
        "regions":parts
    });
    (text, Some(layout), tabled)
}

/// The stretches of `rule` that no line of `by` runs along: one lying the
/// same way within `near` of it across.
fn uncovered(rule: &Rule, by: &[Rule], near: f64) -> Vec<Rule> {
    let mut covered: Vec<(f64, f64)> = by
        .iter()
        .filter(|other| other.level == rule.level && (other.at - rule.at).abs() <= near)
        .map(|other| (other.from.max(rule.from), other.to.min(rule.to)))
        .filter(|(from, to)| from < to)
        .collect();
    covered.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut rest = vec![];
    let mut along = rule.from;
    for (from, to) in covered {
        if from > along {
            rest.push(Rule {
                from: along,
                to: from,
                ..*rule
            });
        }
        along = along.max(to);
    }
    if along < rule.to {
        rest.push(Rule {
            from: along,
            ..*rule
        });
    }
    rest
}

/// The lines a picture of `width` by `height` opaque BGRA `pixels` rules:
/// runs of pixels darker than its ground (lighter on a dark ground) along a
/// row or column, three lines of text of height `em` long or longer, with
/// something lighter than themselves a little to both sides along most of
/// their length. A line has that on both sides, be it the ground or the
/// shade of a heading it rules off; a filled area has more of itself on
/// one. In pixels.
fn pixel_rules(width: usize, height: usize, pixels: &[u8], em: f64) -> Vec<Rule> {
    if width == 0
        || height == 0
        || width * height > MAX_RULED_PIXELS
        || pixels.len() < width * height * 4
    {
        return vec![];
    }
    let mut luma: Vec<i16> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .take(width * height)
        .map(|p| {
            ((114 * u32::from(p[0]) + 587 * u32::from(p[1]) + 299 * u32::from(p[2])) / 1000) as i16
        })
        .collect();
    // The ground is the shade most of the picture has; a picture on a dark
    // ground is read as its negative.
    let mut shades = [0usize; 256];
    for value in &luma {
        shades[*value as usize] += 1;
    }
    let mut ground = (0..256).max_by_key(|shade| shades[*shade]).unwrap_or(255) as i16;
    if ground < 128 {
        ground = 255 - ground;
        for value in &mut luma {
            *value = 255 - *value;
        }
    }
    /// How much darker than what it stands on a line is.
    const APART: i16 = 40;
    let inked = ground - APART.max(ground / 4);
    let faint = ground - APART / 2;
    let least = (3.0 * em).max(24.0) as usize;
    // How far to each side of a run what it stands on is looked at.
    let beside = (0.35 * em).max(3.0).ceil() as usize + 1;
    let mut rules = vec![];
    // Along `count` lines of `length` pixels, the pixel `(line, along)` at
    // `at(line, along)`.
    let mut scan =
        |level: bool, count: usize, length: usize, at: &dyn Fn(usize, usize) -> usize| {
            for line in 0..count {
                let mut along = 0;
                let mut short: Vec<(usize, usize)> = vec![];
                // A dashed line: eight strokes or more as long as each
                // other, as far apart as each other, longer than the line
                // is thick, six lines of text long together and with
                // nothing as dark beside them.
                let dashed = |strokes: &[(usize, usize)], rules: &mut Vec<Rule>| {
                    if strokes.len() < 8 {
                        return;
                    }
                    // The line ends where its strokes do: one at its end
                    // of another length, or further off, is of a letter
                    // the line runs up to.
                    let usual = |mut all: Vec<usize>| {
                        all.sort_unstable();
                        all[all.len() / 2]
                    };
                    let long = usual(strokes.iter().map(|(a, b)| b - a).collect());
                    let apart = usual(strokes.windows(2).map(|w| w[1].0 - w[0].1).collect());
                    let like = |n: usize, usual: usize| n.abs_diff(usual) <= 1 + usual / 4;
                    let mut strokes = strokes;
                    while let [first, second, ..] = strokes
                        && (!like(first.1 - first.0, long) || !like(second.0 - first.1, apart))
                    {
                        strokes = &strokes[1..];
                    }
                    while let [.., before, last] = strokes
                        && (!like(last.1 - last.0, long) || !like(last.0 - before.1, apart))
                    {
                        strokes = &strokes[..strokes.len() - 1];
                    }
                    let (Some(first), Some(last)) = (strokes.first(), strokes.last()) else {
                        return;
                    };
                    let span = last.1 - first.0;
                    if strokes.len() < 8 || span < 2 * least {
                        return;
                    }
                    let mut long: Vec<usize> = strokes.iter().map(|(a, b)| b - a).collect();
                    let mut gaps: Vec<usize> =
                        strokes.windows(2).map(|w| w[1].0 - w[0].1).collect();
                    long.sort_unstable();
                    gaps.sort_unstable();
                    let (stroke, gap) = (long[long.len() / 2], gaps[gaps.len() / 2]);
                    let ink: usize = long.iter().sum();
                    // Nearly all as long and as far apart: where dashed
                    // lines cross, a stroke or a gap is another length.
                    let alike = |all: &[usize], usual: usize| {
                        let like = all
                            .iter()
                            .filter(|n| n.abs_diff(usual) <= 1 + usual / 4)
                            .count();
                        20 * like >= 17 * all.len()
                    };
                    if !alike(&long, stroke)
                        || !alike(&gaps, gap)
                        // The strokes a third of it or more: what crosses
                        // the letters of lines of text is mostly gaps.
                        || 3 * ink < span
                        || 5 * ink > 4 * span
                    {
                        return;
                    }
                    // As thick as the thinnest of three of its strokes: one
                    // may stand where a line crosses it, and is as thick
                    // there as that line is long.
                    let thick = |which: usize| {
                        let (a, b) = strokes[which];
                        let middle = (a + b) / 2;
                        let run = |step: i64| {
                            (1..=stroke as i64)
                                .take_while(|n| {
                                    let other = line as i64 + step * n;
                                    other >= 0
                                        && (other as usize) < count
                                        && luma[at(other as usize, middle)] < faint
                                })
                                .count()
                        };
                        1 + run(-1) + run(1)
                    };
                    let thick = [strokes.len() / 4, strokes.len() / 2, 3 * strokes.len() / 4]
                        .into_iter()
                        .map(thick)
                        .min()
                        .unwrap_or(1);
                    if stroke <= thick {
                        return;
                    }
                    // As dark is darker than the ground too: beside a faint
                    // stroke the ground itself is within that of it.
                    let clear = |other: Option<usize>, most: usize| {
                        other.filter(|other| *other < count).is_none_or(|other| {
                            let same = strokes
                                .iter()
                                .flat_map(|(a, b)| *a..*b)
                                .filter(|i| {
                                    luma[at(other, *i)] < (luma[at(line, *i)] + APART).min(faint)
                                })
                                .count();
                            most * same < ink
                        })
                    };
                    // Right beside it too: the strokes of letters a line
                    // of text is cut through at run on over and under it.
                    if clear(line.checked_sub(beside), 2)
                        && clear(Some(line + beside), 2)
                        && clear(line.checked_sub(thick + 1), 5)
                        && clear(Some(line + thick + 1), 5)
                    {
                        rules.push(Rule {
                            level,
                            at: line as f64 + 0.5,
                            from: first.0 as f64,
                            to: last.1 as f64,
                        });
                    }
                };
                let most = (0.8 * em).max(6.0) as usize;
                let mut strokes: Vec<(usize, usize)> = vec![];
                // How dark the line is at a pixel. A thin line a scan of
                // few pixels shows lies across two lines of pixels, each
                // fainter than a line is: the two together are as dark as
                // the line drawn on one.
                let ink = |along: usize| {
                    let shade = luma[at(line, along)];
                    if shade < inked || shade >= faint || line == 0 || line + 2 >= count {
                        return shade;
                    }
                    // With the ground on both sides of the two: the edge
                    // of a shaded area is fainter than the area too.
                    let next = luma[at(line + 1, along)];
                    if next < faint
                        && luma[at(line - 1, along)] >= faint
                        && luma[at(line + 2, along)] >= faint
                    {
                        (shade + next - ground).max(0)
                    } else {
                        shade
                    }
                };
                while along < length {
                    if ink(along) >= inked {
                        along += 1;
                        continue;
                    }
                    // A run, over gaps of a pixel or two.
                    let start = along;
                    let mut end = along + 1;
                    let mut next = end;
                    while next < length && next - end <= 2 {
                        if ink(next) < inked {
                            end = next + 1;
                        }
                        next += 1;
                    }
                    along = end;
                    if end - start < least {
                        continue;
                    }
                    // Past the edge of the picture is its ground.
                    let lighter = |other: Option<usize>| {
                        other.filter(|other| *other < count).is_none_or(|other| {
                            let same = (start..end)
                                .filter(|i| luma[at(other, *i)] < ink(*i) + APART)
                                .count();
                            2 * same < end - start
                        })
                    };
                    if lighter(line.checked_sub(beside)) && lighter(Some(line + beside)) {
                        rules.push(Rule {
                            level,
                            at: line as f64 + 0.5,
                            from: start as f64,
                            to: end as f64,
                        });
                    }
                }
                // The strokes of the line, faint ones too: a thin dashed
                // line a scan shows is grey. One that is no dash is
                // recorded empty; a speck of one pixel is none at all, as a
                // lossy picture leaves between the strokes.
                let mut along = 0;
                while along < length {
                    if luma[at(line, along)] >= faint {
                        along += 1;
                        continue;
                    }
                    let start = along;
                    while along < length && luma[at(line, along)] < faint {
                        along += 1;
                    }
                    if along - start >= 2 && along - start <= most {
                        short.push((start, along));
                    } else if along - start > 1 {
                        short.push((start, start));
                    }
                }
                // The strokes that follow each other closely; one that is
                // no dash parts them.
                for (a, b) in short {
                    let follows = strokes
                        .last()
                        .is_some_and(|(_, end)| a > *end && a - end <= most);
                    if b > a && follows {
                        strokes.push((a, b));
                        continue;
                    }
                    dashed(&strokes, &mut rules);
                    strokes.clear();
                    if b > a {
                        strokes.push((a, b));
                    }
                }
                dashed(&strokes, &mut rules);
            }
        };
    scan(true, height, width, &|row, column| row * width + column);
    scan(false, width, height, &|column, row| row * width + column);
    rules
}

/// Whether an image (by its asset name and bytes) is an SVG picture.
fn svg(name: &str, bytes: &[u8]) -> bool {
    let named = std::path::Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    named
        || (head
            .trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('<')
            && head.contains("<svg"))
}

/// The text an SVG picture draws: that of each of its `text` elements, in
/// the order it draws them, a line each; not the title, description or
/// metadata it holds for readers.
fn svg_text(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes)?.trim_start_matches('\u{feff}');
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    let xml = roxmltree::Document::parse_with_options(text, options)?;
    let unshown = |node: roxmltree::Node<'_, '_>| {
        node.ancestors().any(|a| {
            matches!(
                a.tag_name().name(),
                "title" | "desc" | "metadata" | "style" | "script" | "defs"
            )
        })
    };
    let lines: Vec<String> = xml
        .descendants()
        .filter(|n| n.tag_name().name() == "text" && !unshown(*n))
        .map(|n| {
            n.descendants()
                .filter(|t| t.is_text())
                .filter_map(|t| t.text())
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|line| !line.is_empty())
        .collect();
    Ok(lines.join("\n"))
}

#[cfg(not(windows))]
fn run(_bytes: &[u8], _kept: &Arc<kept::Kept>) -> Result<Read> {
    anyhow::bail!("Windows OCR requires Windows")
}

#[cfg(windows)]
fn run(bytes: &[u8], kept: &Arc<kept::Kept>) -> Result<Read> {
    use std::{sync::mpsc, time::Duration};
    let bytes = bytes.to_vec();
    let kept = kept.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(recognize_winrt(&bytes, &kept).map_err(anyhow::Error::from));
    });
    receiver
        .recv_timeout(Duration::from_secs(60))
        .map_err(|_| anyhow::anyhow!("OCR timed out after 60 seconds"))?
}

/// The parts of a picture read each by itself: for each (its width, its
/// height and its opaque BGRA pixels) the words of each line, and how far
/// the engine found their text turned.
#[cfg(not(windows))]
fn read_parts(
    _parts: Vec<(u32, u32, Vec<u8>)>,
    _kept: &Arc<kept::Kept>,
) -> Result<Vec<kept::Reading>> {
    anyhow::bail!("Windows OCR requires Windows")
}

#[cfg(windows)]
fn read_parts(
    parts: Vec<(u32, u32, Vec<u8>)>,
    kept: &Arc<kept::Kept>,
) -> Result<Vec<kept::Reading>> {
    use std::{sync::mpsc, time::Duration};
    let kept = kept.clone();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let read = || -> windows::core::Result<Vec<kept::Reading>> {
            let engine = engine()?;
            parts
                .iter()
                .map(|(width, height, pixels)| kept_read(&kept, &engine, pixels, *width, *height))
                .collect()
        };
        let _ = sender.send(read().map_err(anyhow::Error::from));
    });
    receiver
        .recv_timeout(Duration::from_secs(60))
        .map_err(|_| anyhow::anyhow!("OCR timed out after 60 seconds"))?
}

/// The engine that reads the languages of the user's profile.
#[cfg(windows)]
fn engine() -> windows::core::Result<windows::Media::Ocr::OcrEngine> {
    use windows::core::{Error, HRESULT};
    windows::Media::Ocr::OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
        Error::new(
            HRESULT(0x80004005u32 as i32),
            "No Windows OCR language matches the user profile.",
        )
    })
}

/// [`engine_read`], or what it gave of the same pixels before: the engine
/// of the same language, its files unchanged since.
#[cfg(windows)]
fn kept_read(
    kept: &kept::Kept,
    engine: &windows::Media::Ocr::OcrEngine,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> windows::core::Result<kept::Reading> {
    let named = || {
        let language = engine.RecognizerLanguage().ok()?.LanguageTag().ok()?;
        Some(format!("windows\n{language}\n{}", engine_files()?))
    };
    kept.or_read_words(named, (width as usize, height as usize, pixels), || {
        engine_read(engine, pixels, width, height)
    })
}

/// The stamp of the files of the engine of Windows: the engine and what it
/// knows of each language, which updates of Windows and added languages
/// change.
#[cfg(windows)]
fn engine_files() -> Option<&'static str> {
    static STAMP: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    STAMP
        .get_or_init(|| {
            let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot")?);
            let mut files = vec![windows.join("System32/Windows.Media.Ocr.dll")];
            files.extend(crate::data::files(&windows.join("OCR")).ok()?.into_values());
            kept::stamp(&files)
        })
        .as_deref()
}

/// The words of each line the engine reads in opaque BGRA pixels, and how
/// far it finds their text turned: no angle is given for text it finds
/// level.
#[cfg(windows)]
fn engine_read(
    engine: &windows::Media::Ocr::OcrEngine,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> windows::core::Result<kept::Reading> {
    use windows::{
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Storage::Streams::DataWriter,
    };
    let writer = DataWriter::new()?;
    writer.WriteBytes(pixels)?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Bgra8,
        width as i32,
        height as i32,
    )?;
    let result = engine.RecognizeAsync(&bitmap)?.join()?;
    let mut lines = vec![];
    for line in result.Lines()? {
        let mut words = vec![];
        for word in line.Words()? {
            let rect = word.BoundingRect()?;
            words.push((
                word.Text()?.to_string(),
                [
                    f64::from(rect.X),
                    f64::from(rect.Y),
                    f64::from(rect.Width),
                    f64::from(rect.Height),
                ],
            ));
        }
        lines.push(words);
    }
    let angle = result
        .TextAngle()
        .and_then(|angle| angle.Value())
        .unwrap_or(0.0);
    bitmap.Close()?;
    Ok((lines, angle))
}

#[cfg(windows)]
fn recognize_winrt(bytes: &[u8], kept: &Arc<kept::Kept>) -> windows::core::Result<Read> {
    use windows::{
        Graphics::Imaging::{
            BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
            BitmapTransform, ColorManagementMode, ExifOrientationMode,
        },
        Media::Ocr::OcrEngine,
        Storage::Streams::{Buffer, DataReader, DataWriter, InMemoryRandomAccessStream},
    };
    let engine = engine()?;
    // A metafile is drawn by Windows, on white, and read as drawn.
    let (width, height, pixels, records) = match metafile_pixels(bytes)? {
        Some((width, height, pixels, records)) => (width, height, pixels, Some(records)),
        None => {
            let stream = InMemoryRandomAccessStream::new()?;
            let writer = DataWriter::CreateDataWriter(&stream)?;
            writer.WriteBytes(bytes)?;
            writer.StoreAsync()?.join()?;
            writer.FlushAsync()?.join()?;
            writer.DetachStream()?;
            stream.Seek(0)?;
            let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
            // An image longer than the engine takes is scaled down to fit.
            let (width, height) = (
                decoder.OrientedPixelWidth()?,
                decoder.OrientedPixelHeight()?,
            );
            let longest = width.max(height).max(1);
            let limit = OcrEngine::MaxImageDimension()?;
            let transform = BitmapTransform::new()?;
            if longest > limit {
                let scale = |side: u32| {
                    (u64::from(side) * u64::from(limit) / u64::from(longest)).max(1) as u32
                };
                transform.SetScaledWidth(scale(width))?;
                transform.SetScaledHeight(scale(height))?;
                transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
            }
            let read = decoder
                .GetSoftwareBitmapTransformedAsync(
                    BitmapPixelFormat::Bgra8,
                    BitmapAlphaMode::Straight,
                    &transform,
                    ExifOrientationMode::RespectExifOrientation,
                    ColorManagementMode::DoNotColorManage,
                )?
                .join()?;
            let (width, height) = (read.PixelWidth()? as u32, read.PixelHeight()? as u32);
            let size = (width as usize) * (height as usize) * 4;
            let buffer = Buffer::Create(size as u32)?;
            read.CopyToBuffer(&buffer)?;
            read.Close()?;
            let mut pixels = vec![0u8; size];
            DataReader::FromBuffer(&buffer)?.ReadBytes(&mut pixels)?;
            // An image without alpha (JPEG, a PNG without it) is read as it
            // is: its alpha says nothing.
            if decoder.BitmapAlphaMode()? == BitmapAlphaMode::Ignore {
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
            } else {
                flatten(&mut pixels);
            }
            (width, height, pixels, None)
        }
    };
    let recognise =
        |pixels: &[u8], width: u32, height: u32| kept_read(kept, &engine, pixels, width, height);
    let (mut lines, angle) = recognise(&pixels, width, height)?;
    // Where strokes are left that no word was read at, the picture is read
    // again at twice its size, and the words found only then are added.
    let size = [f64::from(width), f64::from(height)];
    let read: Vec<[f64; 4]> = lines
        .iter()
        .flatten()
        .map(|(_, rect)| turned(rect, angle, size))
        .collect();
    let limit = OcrEngine::MaxImageDimension()? as usize;
    if let Some((large_width, large_height, large)) =
        enlarged(width as usize, height as usize, &pixels, &read, limit)
    {
        let (more, more_angle) = recognise(&large, large_width as u32, large_height as u32)?;
        reread(&mut lines, angle, size, more, more_angle);
    }
    let language = engine.RecognizerLanguage()?.LanguageTag()?.to_string();
    Ok(Read {
        language,
        width,
        height,
        lines,
        angle,
        pixels,
        records,
        kept: kept.clone(),
    })
}

/// The longest side a metafile is drawn at, the longest it is drawn at
/// least (a small one, as the view of an embedded object a cell large, is
/// drawn larger: it is drawn from lines and text, not pixels), and the pixels
/// per inch it is drawn at between them.
#[cfg(windows)]
const METAFILE_SIDE: f64 = 4000.0;
#[cfg(windows)]
const METAFILE_LEAST_SIDE: f64 = 1600.0;
#[cfg(windows)]
const METAFILE_DPI: f64 = 200.0;

/// A metafile drawn: its width and height, its pixels and the enhanced
/// metafile they were drawn from.
#[cfg(windows)]
type Drawing = (u32, u32, Vec<u8>, Vec<u8>);

/// An EMF or WMF picture drawn on white by Windows (GDI) as opaque top-down
/// BGRA pixels, with its width and height; none for another image. A
/// placeable WMF is drawn as large as its header says, a WMF without one as
/// Windows takes it.
#[cfg(windows)]
fn metafile_pixels(bytes: &[u8]) -> windows::core::Result<Option<Drawing>> {
    use windows::Win32::{
        Foundation::RECT,
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteEnhMetaFile, DeleteObject, ENHMETAHEADER, GdiFlush,
            GetEnhMetaFileBits, GetEnhMetaFileHeader, HGDIOBJ, PatBlt, PlayEnhMetaFile,
            SelectObject, SetEnhMetaFileBits, WHITENESS,
        },
        System::DataExchange::{METAFILEPICT, SetWinMetaFileBits},
    };
    let word = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let emf = bytes.len() >= 44 && bytes[..4] == [1, 0, 0, 0] && &bytes[40..44] == b" EMF";
    let placeable = bytes.len() >= 40 && bytes[..4] == [0xd7, 0xcd, 0xc6, 0x9a];
    let standard = bytes.len() >= 18 && matches!(word(0), Some(1 | 2)) && word(2) == Some(9);
    // MM_ANISOTROPIC: the picture is stretched to the size it is played at.
    const ANISOTROPIC: i32 = 8;
    let handle = unsafe {
        if emf {
            SetEnhMetaFileBits(bytes)
        } else if placeable {
            // The bounding box in units of which `inch` make an inch, as
            // HIMETRIC (hundredths of a millimeter).
            let at = |offset: usize| i32::from(word(offset).unwrap_or(0) as i16);
            let inch = i32::from(word(14).unwrap_or(1440).max(1));
            let picture = METAFILEPICT {
                mm: ANISOTROPIC,
                xExt: (at(10) - at(6)).abs() * 2540 / inch,
                yExt: (at(12) - at(8)).abs() * 2540 / inch,
                hMF: Default::default(),
            };
            SetWinMetaFileBits(&bytes[22..], None, Some(&picture))
        } else if standard {
            let picture = METAFILEPICT {
                mm: ANISOTROPIC,
                ..Default::default()
            };
            SetWinMetaFileBits(bytes, None, Some(&picture))
        } else {
            return Ok(None);
        }
    };
    if handle.is_invalid() {
        return Err(windows::core::Error::from_thread());
    }
    // The enhanced metafile itself: as given, or as Windows makes one of
    // the older kind.
    let records = if emf {
        bytes.to_vec()
    } else {
        unsafe {
            let mut records = vec![0u8; GetEnhMetaFileBits(handle, None) as usize];
            GetEnhMetaFileBits(handle, Some(&mut records));
            records
        }
    };
    let mut header = ENHMETAHEADER::default();
    unsafe {
        GetEnhMetaFileHeader(
            handle,
            std::mem::size_of::<ENHMETAHEADER>() as u32,
            Some(&mut header),
        )
    };
    // Its frame, in hundredths of a millimeter, at the drawing resolution;
    // else its bounds, in pixels.
    let frame = header.rclFrame;
    let bounds = header.rclBounds;
    let (mut width, mut height) = (
        f64::from(frame.right - frame.left) / 2540.0 * METAFILE_DPI,
        f64::from(frame.bottom - frame.top) / 2540.0 * METAFILE_DPI,
    );
    if width <= 0.0 || height <= 0.0 {
        (width, height) = (
            f64::from(bounds.right - bounds.left),
            f64::from(bounds.bottom - bounds.top),
        );
    }
    let longest = width.max(height).max(1.0);
    let scale = (METAFILE_LEAST_SIDE / longest)
        .max(1.0)
        .min(METAFILE_SIDE / longest);
    width *= scale;
    height *= scale;
    let (width, height) = (
        (width.round() as i32).clamp(1, METAFILE_SIDE as i32),
        (height.round() as i32).clamp(1, METAFILE_SIDE as i32),
    );
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: rows from the top down.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let drawn = unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let drawn =
            CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).map(|bitmap| {
                let previous = SelectObject(dc, HGDIOBJ::from(bitmap));
                let _ = PatBlt(dc, 0, 0, width, height, WHITENESS);
                let _ = PlayEnhMetaFile(
                    dc,
                    handle,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height,
                    },
                );
                let _ = GdiFlush();
                let size = (width as usize) * (height as usize) * 4;
                let mut pixels = std::slice::from_raw_parts(bits as *const u8, size).to_vec();
                SelectObject(dc, previous);
                let _ = DeleteObject(HGDIOBJ::from(bitmap));
                // GDI leaves the alpha of what it draws 0: all is opaque.
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                pixels
            });
        let _ = DeleteDC(dc);
        let _ = DeleteEnhMetaFile(Some(handle));
        drawn?
    };
    Ok(Some((width as u32, height as u32, drawn, records)))
}

/// Lays 8-bit straight BGRA pixels over a backdrop where they are not
/// opaque, leaving them opaque: white under a dark picture, black under a
/// light one (white text on a transparent ground), as the picture shows
/// against what it is drawn over. Opaque pixels stay as they are.
#[cfg_attr(not(windows), allow(dead_code))]
fn flatten(pixels: &mut [u8]) {
    if pixels
        .as_chunks::<4>()
        .0
        .iter()
        .all(|pixel| pixel[3] == 255)
    {
        return;
    }
    let (mut covered, mut light) = (0u64, 0u64);
    for pixel in pixels.as_chunks::<4>().0 {
        let alpha = u64::from(pixel[3]);
        // Luma of the pixel's own color, weighted by how much of it shows.
        let luma =
            (114 * u64::from(pixel[0]) + 587 * u64::from(pixel[1]) + 299 * u64::from(pixel[2]))
                / 1000;
        covered += alpha;
        light += alpha * luma;
    }
    let backdrop = if covered > 0 && light / covered > 160 {
        0
    } else {
        255
    };
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * alpha + backdrop * (255 - alpha) + 127) / 255) as u8;
        }
        pixel[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Read, back_from_tilts, enlarged, flatten, known_text, laid, level_tilted, levelled,
        lie_back, model, pixel_rules, recognize, reread, signed, slant, stand_back, tilted, turned,
        uncovered,
    };
    use crate::document_source::page_layout::Rule;
    use serde_json::json;

    /// A change of shade under a dark line that the line leaves a narrow
    /// cell of rules that cell by itself: the stretches no line runs along,
    /// wherever they are.
    #[test]
    fn the_stretches_of_a_line_no_other_runs_along_are_its_rest() {
        let rule = |level: bool, at: f64, from: f64, to: f64| Rule {
            level,
            at,
            from,
            to,
        };
        let change = rule(true, 148.0, 37.0, 817.0);
        // Dark lines along all but the first cell, one of them beside it
        // across, and an upright line and one far off that run along none of
        // it.
        let dark = [
            rule(true, 148.5, 100.0, 303.0),
            rule(true, 148.5, 306.0, 508.0),
            rule(true, 147.5, 500.0, 816.0),
            rule(false, 148.0, 0.0, 900.0),
            rule(true, 160.0, 0.0, 900.0),
        ];
        assert_eq!(
            uncovered(&change, &dark, 7.0),
            [
                rule(true, 148.0, 37.0, 100.0),
                rule(true, 148.0, 303.0, 306.0),
                rule(true, 148.0, 816.0, 817.0)
            ]
        );
        assert!(uncovered(&change, &[rule(true, 148.0, 0.0, 900.0)], 7.0).is_empty());
        assert_eq!(uncovered(&change, &[], 7.0), [change]);
    }

    /// What is found in a picture stood upright is told where it stands in
    /// the picture as it was given, whichever way it was turned, and the
    /// picture's size is that of the picture given.
    #[test]
    fn places_of_a_picture_stood_upright_are_told_in_the_picture_given() {
        // One pixel of a picture of 4 by 2 is marked.
        let (width, height) = (4, 2);
        let mut pixels = vec![0u8; width * height * 4];
        let marked = (3, 0);
        pixels[(marked.1 * width + marked.0) * 4] = 255;
        for quarters in 0..4 {
            let (w, h, turned) = model::turned(width, height, &pixels, quarters);
            assert_eq!((w, h), if quarters % 2 == 0 { (4, 2) } else { (2, 4) });
            let at = turned
                .iter()
                .step_by(4)
                .position(|blue| *blue == 255)
                .unwrap();
            let mut record = json!({
                "size":[w, h],
                "shapes":[{"box":[at % w, at / w, 1, 1]}],
                "lines":[{"points":[[at % w, at / w]]}]
            });
            lie_back(&mut record, quarters, [w as f64, h as f64]);
            assert_eq!(record["size"], json!([4, 2]), "{quarters}");
            assert_eq!(
                record["shapes"][0]["box"],
                json!([3, 0, 1, 1]),
                "{quarters}"
            );
        }
        // A box keeps its sides as the picture given shows them.
        let mut record = json!({"box":[10, 20, 30, 5]});
        lie_back(&mut record, 1, [100.0, 200.0]);
        assert_eq!(record["box"], json!([20, 60, 5, 30]));
    }

    /// A picture of level lines drawn `angle` degrees off level, as
    /// [`turned`] turns.
    fn slanted(angle: f64) -> (usize, usize, Vec<u8>) {
        let (width, height) = (400usize, 300usize);
        let mut pixels = vec![255u8; width * height * 4];
        let (sin, cos) = angle.to_radians().sin_cos();
        for y in 0..height {
            for x in 0..width {
                let (dx, dy) = (x as f64 - 200.0, y as f64 - 150.0);
                // The row of the level picture this pixel shows.
                let row = dy * cos - dx * sin + 150.0;
                if (20.0..280.0).contains(&row) && row.rem_euclid(40.0) < 2.0 {
                    pixels[(y * width + x) * 4..][..3].fill(0);
                }
            }
        }
        (width, height, pixels)
    }

    #[test]
    fn the_models_read_no_picture_that_says_what_it_writes() {
        assert!(super::by_models("image-001.png", b"\x89PNG"));
        assert!(super::by_models("image-001.jpg", b"\xff\xd8"));
        assert!(!super::by_models("image-001.emf", &[1, 0, 0, 0]));
        assert!(!super::by_models("image-001.wmf", &[]));
        assert!(!super::by_models("image-001.svg", b"<svg/>"));
    }

    #[test]
    fn a_slanted_picture_is_measured_and_a_level_one_left() {
        let (width, height, pixels) = slanted(2.0);
        assert!((slant(width, height, &pixels) - 2.0).abs() <= 0.1);
        let (width, height, pixels) = slanted(-1.5);
        assert!((slant(width, height, &pixels) + 1.5).abs() <= 0.1);
        let (width, height, pixels) = slanted(0.0);
        assert_eq!(slant(width, height, &pixels), 0.0);
        // Without lines nothing tells a slant.
        assert_eq!(slant(64, 64, &vec![255u8; 64 * 64 * 4]), 0.0);
    }

    #[test]
    fn places_are_turned_back_to_the_picture_as_it_was_given() {
        let mut record = json!({"shapes":[{"box":[90, 40, 20, 20]}],
            "connectors":[{"points":[[100, 50],[100, 150]]}]});
        stand_back(&mut record, 90.0, [200.0, 200.0]);
        assert_eq!(record["shapes"][0]["box"], json!([140, 90, 20, 20]));
        assert_eq!(
            record["connectors"][0]["points"],
            json!([[150, 100], [50, 100]])
        );
    }

    /// A white picture of `width` by `height` with the black lines `rules`
    /// (`[x0, y0, x1, y1]`, two pixels thick).
    fn ruled(width: usize, height: usize, rules: &[[usize; 4]]) -> Vec<u8> {
        let mut pixels = vec![255u8; width * height * 4];
        for [x0, y0, x1, y1] in rules {
            for y in *y0..=(*y1 + 1).min(height - 1) {
                for x in *x0..=(*x1 + 1).min(width - 1) {
                    pixels[(y * width + x) * 4..][..3].fill(0);
                }
            }
        }
        pixels
    }

    /// Words 20 pixels high at `(x, y)`, each a line of its own as the
    /// engine gives the cells of a table, 12 pixels wide a character.
    fn words(words: &[(&str, f64, f64)]) -> Vec<Vec<(String, [f64; 4])>> {
        words
            .iter()
            .map(|(text, x, y)| {
                vec![(
                    (*text).to_owned(),
                    [*x, *y, text.chars().count() as f64 * 12.0, 20.0],
                )]
            })
            .collect()
    }

    #[test]
    fn words_stand_in_the_picture_where_the_engine_turned_it_back_from() {
        // The engine found the text of a level picture turned 4 degrees
        // and gives its words in the picture turned level: a line that
        // runs level in the picture slopes there. Turned back, it is level.
        let size = [800.0, 400.0];
        let given: Vec<[f64; 4]> = (0..6)
            .map(|n| {
                turned(
                    &[100.0 + 100.0 * f64::from(n), 90.0, 40.0, 20.0],
                    -4.0,
                    size,
                )
            })
            .collect();
        assert!(given[5][1] - given[0][1] < -30.0, "{given:?}");
        let read = Read {
            language: "ja".into(),
            width: 800,
            height: 400,
            lines: vec![
                given
                    .iter()
                    .map(|rect| ("word".to_owned(), *rect))
                    .collect(),
            ],
            angle: 4.0,
            pixels: ruled(800, 400, &[]),
            records: None,
            kept: Default::default(),
        };
        assert!(read.level());
        for (n, rect) in given.iter().enumerate() {
            let stood = read.stood(rect);
            assert!(
                (stood[0] - (100.0 + 100.0 * n as f64)).abs() < 1e-6,
                "{stood:?}"
            );
            assert!((stood[1] - 90.0).abs() < 1e-6, "{stood:?}");
        }
        let (text, layout, _) = laid(&read, None);
        // Far apart on one row: a cell each.
        assert_eq!(text, "word	word	word	word	word	word");
        let layout = layout.unwrap();
        assert_eq!(layout["cells"][0]["box"], json!([100, 90, 40, 20]));
        assert_eq!(layout["cells"][5]["box"], json!([600, 90, 40, 20]));
        // A picture whose text is turned as the engine found: its words
        // are level as given, and are laid out so.
        let turned_picture = Read {
            lines: vec![
                (0..6)
                    .map(|n| {
                        (
                            "word".to_owned(),
                            [100.0 + 100.0 * f64::from(n), 90.0, 40.0, 20.0],
                        )
                    })
                    .collect(),
            ],
            ..read
        };
        assert!(!turned_picture.level());
        assert_eq!(
            laid(&turned_picture, None).0,
            "word	word	word	word	word	word"
        );
    }

    #[test]
    fn what_a_document_writes_is_the_values_of_its_cells_and_the_texts_of_its_shapes() {
        let sheets = [json!({
            "name": "受注",
            "cells": [
                {"address": "A1", "value": "得意先コード", "style": "s1"},
                {"address": "B1", "value": 12, "formula": "SUM(A1)"}
            ],
            "drawings": [{"id": "d1", "kind": "shape", "text": "出荷倉庫", "name": "Rectangle 1"}]
        })];
        assert_eq!(known_text(&sheets), "得意先コード\n出荷倉庫\n");
    }

    #[test]
    fn a_picture_with_strokes_no_word_covers_is_enlarged_to_be_read_again() {
        // Two marks of letters; the words read cover the first.
        let mut pixels = ruled(200, 100, &[]);
        for (x0, y0) in [(20, 20), (120, 60)] {
            for y in y0..y0 + 12 {
                for x in x0..x0 + 30 {
                    pixels[(y * 200 + x) * 4..][..3].fill(0);
                }
            }
        }
        let first = [20.0, 20.0, 30.0, 12.0];
        let (width, height, large) = enlarged(200, 100, &pixels, &[first], 10_000).unwrap();
        assert_eq!((width, height, large.len()), (400, 200, 400 * 200 * 4));
        assert_eq!(large[(50 * 400 + 60) * 4], 0);
        assert_eq!(large[(10 * 400 + 10) * 4], 255);
        // All read, or too large to be twice as large: read once.
        assert!(
            enlarged(
                200,
                100,
                &pixels,
                &[first, [120.0, 60.0, 30.0, 12.0]],
                10_000
            )
            .is_none()
        );
        assert!(enlarged(200, 100, &pixels, &[first], 300).is_none());
    }

    #[test]
    fn the_second_reading_adds_words_and_mends_small_ones() {
        let word =
            |text: &str, x: f64, y: f64, height: f64| (text.to_owned(), [x, y, 30.0, height]);
        let mut lines = vec![
            vec![
                word("28", 20.0, 40.0, 14.0),
                word("total", 80.0, 40.0, 14.0),
            ],
            vec![word("Large", 20.0, 100.0, 30.0)],
        ];
        // At twice the size: the small number read otherwise, the small
        // word the same, the large word otherwise, a word not read before,
        // and a line read as letters.
        let more = vec![
            vec![
                word("200", 40.0, 80.0, 28.0),
                word("total", 160.0, 80.0, 28.0),
            ],
            vec![word("Lorge", 40.0, 200.0, 60.0)],
            vec![word("unit", 300.0, 80.0, 28.0)],
            vec![word("三一", 300.0, 300.0, 28.0)],
        ];
        reread(&mut lines, 0.0, [400.0, 400.0], more, 0.0);
        let texts: Vec<Vec<&str>> = lines
            .iter()
            .map(|line| line.iter().map(|(text, _)| text.as_str()).collect())
            .collect();
        assert_eq!(texts, [vec!["200", "total"], vec!["Large"], vec!["unit"]]);
        // Where it stands in the picture read first.
        assert_eq!(lines[0][0].1, [20.0, 40.0, 15.0, 14.0]);
        assert_eq!(lines[2][0].1, [150.0, 40.0, 15.0, 14.0]);
    }

    #[test]
    fn the_lines_a_picture_rules_are_found_and_filled_areas_and_text_are_not() {
        let mut pixels = ruled(400, 300, &[[20, 40, 380, 40], [200, 40, 200, 260]]);
        // A filled block, and strokes as short as those of letters.
        for y in 100..180 {
            for x in 30..150 {
                pixels[(y * 400 + x) * 4..][..3].fill(0);
            }
        }
        for x in 250..270 {
            pixels[(220 * 400 + x) * 4..][..3].fill(0);
        }
        let rules = pixel_rules(400, 300, &pixels, 20.0);
        assert!(!rules.is_empty());
        for rule in &rules {
            if rule.level {
                assert!((40.0..43.0).contains(&rule.at), "{rule:?}");
                assert!(rule.from <= 21.0 && rule.to >= 380.0, "{rule:?}");
            } else {
                assert!((200.0..203.0).contains(&rule.at), "{rule:?}");
                assert!(rule.from <= 41.0 && rule.to >= 260.0, "{rule:?}");
            }
        }
        assert!(rules.iter().any(|r| r.level) && rules.iter().any(|r| !r.level));
    }

    #[test]
    fn a_word_read_across_a_line_drawn_down_the_picture_is_parted_there() {
        let rule = |at: f64, from: f64, to: f64| super::Rule {
            level: false,
            at,
            from,
            to,
        };
        let rules = [rule(50.0, 0.0, 200.0), rule(300.0, 0.0, 40.0)];
        let words = vec![
            // Read with the line as a mark between two cells.
            ("AB:CD", [0.0, 100.0, 100.0, 20.0], 120.0, 20.0),
            // The line read as a word of its own.
            ("|", [47.0, 140.0, 6.0, 20.0], 160.0, 20.0),
            // No line runs through these: one stands beside it, one under
            // a line that ends above it.
            ("EF", [60.0, 100.0, 40.0, 20.0], 120.0, 20.0),
            ("GHIJ", [260.0, 100.0, 80.0, 20.0], 120.0, 20.0),
        ];
        let parted = super::parted(words, &rules, 20.0, &|_, _| true);
        let texts: Vec<&str> = parted.iter().map(|word| word.0).collect();
        assert_eq!(texts, ["AB", "CD", "EF", "GHIJ"]);
        assert!(parted[0].1[0] + parted[0].1[2] <= 50.0);
        assert!(parted[1].1[0] >= 50.0);
    }

    #[test]
    fn a_dashed_line_rules_a_picture_and_a_row_of_dots_does_not() {
        // Dashes seven pixels long, seven apart, along and down; dots as
        // high as they are wide.
        let mut rules = vec![];
        for x in (20..370).step_by(14) {
            rules.push([x, 40, x + 5, 40]);
        }
        for y in (60..250).step_by(14) {
            rules.push([200, y, 200, y + 5]);
        }
        for x in (20..370).step_by(8) {
            rules.push([x, 280, x, 280]);
        }
        let pixels = ruled(400, 300, &rules);
        let found = pixel_rules(400, 300, &pixels, 20.0);
        assert!(found.iter().any(|r| r.level) && found.iter().any(|r| !r.level));
        for rule in &found {
            if rule.level {
                assert!((40.0..43.0).contains(&rule.at), "{rule:?}");
                assert!(rule.from <= 21.0 && rule.to >= 360.0, "{rule:?}");
            } else {
                assert!((200.0..203.0).contains(&rule.at), "{rule:?}");
                assert!(rule.from <= 61.0 && rule.to >= 240.0, "{rule:?}");
            }
        }
    }

    /// A table drawn 3 degrees off level in a picture whose text is level,
    /// its words read where they stand in it: turned level where it stands,
    /// its words are read as its cells, and their places are told back in
    /// the picture as it was given.
    #[test]
    fn a_table_drawn_slanted_in_a_level_picture_is_read_as_a_table() {
        let (width, height) = (700usize, 400usize);
        let (centre, cell, angle) = ([350.0, 230.0], [150.0, 50.0], 3.0);
        let pixels = tilted::tests::table_picture((width, height), centre, (3, 3), cell, angle);
        let (sin, cos) = f64::to_radians(angle).sin_cos();
        let texts = [
            ["Code", "Name", "Qty"],
            ["A-1", "Bolt", "120"],
            ["B-2", "Nut", "300"],
        ];
        let mut placed = vec![];
        for (row, cells) in texts.iter().enumerate() {
            for (column, text) in cells.iter().enumerate() {
                // The middle of the cell, as the table is drawn.
                let (u, v) = (
                    (column as f64 - 1.0) * cell[0],
                    (row as f64 - 1.0) * cell[1],
                );
                let (x, y) = (centre[0] + u * cos - v * sin, centre[1] + u * sin + v * cos);
                let wide = text.chars().count() as f64 * 12.0;
                placed.push((*text, x - wide / 2.0, y - 10.0));
            }
        }
        let mut read = Read {
            language: "en-US".into(),
            width: width as u32,
            height: height as u32,
            lines: words(&placed),
            angle: 0.0,
            pixels,
            records: None,
            kept: Default::default(),
        };
        let (_, layout, _) = laid(&read, None);
        assert_eq!(layout.unwrap()["tables"], json!([]));
        // The lines of the table slant the picture as a whole by its angle;
        // without them, its text tells it level, and it is left so.
        assert!((slant(width, height, &read.pixels) - angle).abs() <= 0.1);
        assert_eq!(levelled(&mut read), 0.0);
        let tilts = level_tilted(&mut read);
        assert_eq!(tilts.len(), 1);
        let (text, layout, _) = laid(&read, None);
        assert_eq!(text, "Code\tName\tQty\nA-1\tBolt\t120\nB-2\tNut\t300");
        let mut layout = layout.unwrap();
        assert_eq!(
            layout["tables"],
            json!([{"name":"table-1","range":"A1:C3","totals_rows":0}])
        );
        // Each word is told where the engine read it, and the table as a
        // region turned as it is drawn about its middle.
        back_from_tilts(&tilts, None, Some(&mut layout));
        let regions = layout["regions"].as_array().unwrap();
        assert_eq!(regions.len(), 1, "{regions:?}");
        assert_eq!(regions[0]["kind"], "table");
        assert_eq!(regions[0]["angle"], json!(3.0));
        let b: [f64; 4] = serde_json::from_value(regions[0]["box"].clone()).unwrap();
        let middle = [b[0] + b[2] / 2.0, b[1] + b[3] / 2.0];
        assert!(
            (middle[0] - centre[0]).abs() <= 2.0 && (middle[1] - centre[1]).abs() <= 2.0,
            "{b:?}"
        );
        assert!(
            (b[2] - 450.0).abs() <= 4.0 && (b[3] - 150.0).abs() <= 4.0,
            "{b:?}"
        );
        for (cell, (text, x, y)) in layout["cells"].as_array().unwrap().iter().zip(&placed) {
            assert_eq!(cell["text"], *text);
            let b: Vec<f64> = serde_json::from_value(cell["box"].clone()).unwrap();
            assert!(
                (b[0] - x).abs() <= 1.0 && (b[1] - y).abs() <= 1.0,
                "{cell} {x} {y}"
            );
        }
    }

    #[test]
    fn words_in_a_ruled_picture_are_read_as_the_cells_of_its_table() {
        // A table of three columns and rows under a heading, its words read
        // in another order than they stand.
        let mut lines = vec![];
        for y in [100, 150, 200, 250] {
            lines.push([40, y, 640, y]);
        }
        for x in [40, 240, 440, 640] {
            lines.push([x, 100, x, 250]);
        }
        let read = Read {
            language: "en-US".into(),
            width: 700,
            height: 300,
            lines: words(&[
                ("120", 460.0, 165.0),
                ("Parts", 40.0, 40.0),
                ("Code", 60.0, 115.0),
                ("Qty", 460.0, 115.0),
                ("Name", 260.0, 115.0),
                ("A-1", 60.0, 165.0),
                ("Hex", 260.0, 158.0),
                ("bolt", 310.0, 158.0),
                ("B-2", 60.0, 215.0),
                ("300", 460.0, 215.0),
            ]),
            angle: 0.0,
            pixels: ruled(700, 300, &lines),
            records: None,
            kept: Default::default(),
        };
        let (text, layout, _) = laid(&read, None);
        assert_eq!(
            text,
            "Parts\nCode\tName\tQty\nA-1\tHex bolt\t120\nB-2\t\t300"
        );
        let layout = layout.unwrap();
        assert_eq!(layout["size"], json!([700, 300]));
        assert_eq!(
            layout["tables"],
            json!([{"name":"table-1","range":"A2:C4","totals_rows":0}])
        );
        assert_eq!(layout["merges"], json!([]));
        assert_eq!(
            layout["cells"][5],
            json!({"address":"B3","text":"Hex bolt","box":[260, 158, 98, 20]})
        );
        assert_eq!(layout["cells"].as_array().unwrap().len(), 9);
        // The heading is a block of text and the table a region of its
        // own, over its rulings.
        let regions = layout["regions"].as_array().unwrap();
        assert_eq!(regions.len(), 2, "{regions:?}");
        assert_eq!(regions[0]["kind"], "text");
        assert_eq!(regions[0]["range"], "A1:A1");
        assert_eq!(regions[1]["kind"], "table");
        assert_eq!(regions[1]["range"], "A2:C4");
        let b: [i64; 4] = serde_json::from_value(regions[1]["box"].clone()).unwrap();
        assert!(b[0].abs_diff(40) <= 2 && b[1].abs_diff(100) <= 2, "{b:?}");
        assert!(b[2].abs_diff(600) <= 3 && b[3].abs_diff(150) <= 3, "{b:?}");
    }

    #[test]
    fn signs_alone_in_the_cells_of_a_table_are_told_by_their_shapes() {
        // A table whose last column holds a circle, a cross and a circle:
        // the first read as a zero, the second not read, the third read as
        // a letter no engine takes a circle for.
        let mut lines = vec![];
        for y in [100, 150, 200, 250, 300] {
            lines.push([40, y, 640, y]);
        }
        for x in [40, 240, 440, 640] {
            lines.push([x, 100, x, 300]);
        }
        let mut pixels = ruled(700, 350, &lines);
        let mut draw = |x: usize, y: usize| pixels[(y * 700 + x) * 4..][..3].fill(0);
        for top in [166, 266] {
            for y in 0..14 {
                for x in 0..14 {
                    let (dx, dy) = (x as f64 - 6.5, y as f64 - 6.5);
                    if (5.0..=7.0).contains(&(dx * dx + dy * dy).sqrt()) {
                        draw(470 + x, top + y);
                    }
                }
            }
        }
        for n in 0..13 {
            for thick in 0..2 {
                draw(470 + n + thick, 216 + n);
                draw(483 - n + thick, 216 + n);
            }
        }
        let mut read = Read {
            language: "en-US".into(),
            width: 700,
            height: 350,
            lines: words(&[
                ("Code", 60.0, 115.0),
                ("Name", 260.0, 115.0),
                ("Use", 460.0, 115.0),
                ("A-1", 60.0, 165.0),
                ("Bolt", 260.0, 165.0),
                ("0", 471.0, 163.0),
                ("B-2", 60.0, 215.0),
                ("Nut", 260.0, 215.0),
                ("C-3", 60.0, 265.0),
                ("Pin", 260.0, 265.0),
                ("8", 471.0, 263.0),
            ]),
            angle: 0.0,
            pixels,
            records: None,
            kept: Default::default(),
        };
        let (text, _, tables) = laid(&read, None);
        assert_eq!(
            text,
            "Code	Name	Use
A-1	Bolt	0
B-2	Nut
C-3	Pin	8"
        );
        assert_eq!(signed(&mut read, &tables, None, None), Some(2));
        let (text, layout, _) = laid(&read, None);
        assert_eq!(
            text,
            "Code	Name	Use
A-1	Bolt	○
B-2	Nut	×
C-3	Pin	8"
        );
        assert_eq!(
            layout.unwrap()["cells"][5],
            json!({"address":"C2","text":"○","box":[470, 166, 14, 14]})
        );
        // Nothing is told in the chart a picture draws.
        let chart = json!({"kind":"chart","chart":{}});
        assert_eq!(signed(&mut read, &tables, Some(&chart), None), None);
    }

    #[test]
    fn words_of_a_picture_without_rulings_are_read_line_by_line() {
        // Japanese is read a character a word; no space stands between
        // them, and one does between words written with spaces.
        let mut lines = words(&[("order", 20.0, 60.0), ("no.", 90.0, 60.0)]);
        lines.insert(
            0,
            ["受", "注", "票"]
                .iter()
                .enumerate()
                .map(|(i, c)| ((*c).to_owned(), [20.0 + 24.0 * i as f64, 20.0, 20.0, 20.0]))
                .collect(),
        );
        let read = Read {
            language: "ja".into(),
            width: 300,
            height: 100,
            lines,
            angle: 0.0,
            pixels: ruled(300, 100, &[]),
            records: None,
            kept: Default::default(),
        };
        let (text, layout, _) = laid(&read, None);
        assert_eq!(text, "受注票\norder no.");
        assert_eq!(layout.unwrap()["tables"], json!([]));
        let none = Read {
            lines: vec![],
            ..read
        };
        let (text, layout, _) = laid(&none, None);
        assert_eq!((text, layout), (String::new(), None));
    }

    #[test]
    fn an_svg_picture_is_read_by_its_text_elements() {
        let svg = br#"<?xml version="1.0"?><!DOCTYPE svg><svg xmlns="http://www.w3.org/2000/svg"><title>Icon</title><defs><text id="t">hidden</text></defs><text x="1" y="2">ZQ100 <tspan>first</tspan></text><g><text>second
line</text></g></svg>"#;
        let read = recognize("image-001.svg", svg);
        assert_eq!(read["status"], "available");
        assert_eq!(read["text"], "ZQ100 first\nsecond line");
        // Known by its bytes too.
        assert_eq!(recognize("image-002.bin", svg)["text"], read["text"]);
        assert_eq!(recognize("image-003.svg", b"<svg")["status"], "unavailable");
    }

    #[test]
    fn transparent_pixels_take_the_backdrop_that_shows_the_picture() {
        // Black text on a transparent ground whose hidden color is black too.
        let mut dark = [0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 128];
        flatten(&mut dark);
        assert_eq!(dark, [0, 0, 0, 255, 255, 255, 255, 255, 127, 127, 127, 255]);
        // White text on a transparent ground goes over black.
        let mut light = [255, 255, 255, 255, 255, 255, 255, 0];
        flatten(&mut light);
        assert_eq!(light, [255, 255, 255, 255, 0, 0, 0, 255]);
        // An opaque picture is left alone.
        let mut opaque = [10, 20, 30, 255];
        flatten(&mut opaque);
        assert_eq!(opaque, [10, 20, 30, 255]);
    }

    /// The middles of the cells of a table of 3 rows, 20 apart, and 2
    /// columns, filling the box 0, 0, 200, 60.
    fn table(ruled: bool) -> super::Tabled {
        super::Tabled {
            bounds: vec![([0.0, 0.0, 200.0, 60.0], ruled)],
            held: [10.0, 30.0, 50.0]
                .into_iter()
                .flat_map(|y| [[50.0, y], [150.0, y]])
                .collect(),
            cells: 6,
        }
    }

    fn told(mut picture: serde_json::Value, tables: &super::Tabled) -> serde_json::Value {
        super::tabled(&mut picture, tables);
        picture
    }

    /// The cells of a ruled table and a shaded row of any are no shapes; a
    /// box beside the table is.
    #[test]
    fn the_cells_of_a_table_are_no_shapes() {
        let cell = json!({"box":[2.0,2.0,90.0,12.0]});
        let shade = json!({"box":[0.0,20.0,200.0,20.0]});
        let beside = json!({"box":[300.0,0.0,50.0,20.0]});
        let picture = json!({"kind":"other","shapes":[cell, shade, beside]});
        assert_eq!(
            told(picture.clone(), &table(true)),
            json!({"kind":"table","shapes":[beside]})
        );
        // Without rulings, a box lower than a row may be a field.
        assert_eq!(
            told(picture.clone(), &table(false)),
            json!({"kind":"table","shapes":[cell, beside]})
        );
        assert_eq!(told(picture.clone(), &super::Tabled::default()), picture);
        // A diagram keeps what it draws.
        for kind in ["diagram", "chart"] {
            let mut drawn = picture.clone();
            drawn["kind"] = json!(kind);
            assert_eq!(told(drawn.clone(), &table(true)), drawn);
        }
    }

    #[test]
    fn a_screen_left_without_fields_is_none() {
        let field = json!({"kind":"input","box":[300.0,0.0,50.0,12.0]});
        let button = json!({"kind":"button","box":[300.0,40.0,50.0,12.0]});
        let cell = json!({"kind":"input","box":[2.0,2.0,90.0,12.0]});
        let screen = json!({"kind":"screen","controls":[field, button, cell]});
        assert_eq!(
            told(screen, &table(true)),
            json!({"kind":"screen","controls":[field, button]})
        );
        let without = json!({"kind":"screen","controls":[button, cell]});
        assert_eq!(told(without.clone(), &table(true)), json!({"kind":"table"}));
        // Where the tables hold few of the words, it is a text.
        let mut few = table(true);
        few.cells = 40;
        assert_eq!(told(without, &few), json!({"kind":"text"}));
        assert_eq!(told(json!({"kind":"text"}), &few), json!({"kind":"text"}));
    }

    /// Choices beside boxes to tick stand in rows and columns, and are no
    /// table.
    #[test]
    fn choices_beside_boxes_are_no_table() {
        let marks: Vec<_> = [10.0, 30.0]
            .into_iter()
            .map(|y| json!({"box":[4.0, y - 4.0, 8.0, 8.0]}))
            .collect();
        let picture = json!({"kind":"text","marks":marks});
        assert_eq!(told(picture.clone(), &table(false)), picture);
        let one = json!({"kind":"text","marks":[marks[0]]});
        assert_eq!(told(one, &table(false))["kind"], "table");
    }
}
