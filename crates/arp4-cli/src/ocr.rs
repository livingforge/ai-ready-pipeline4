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
mod mend;
mod model;

use crate::document_source::page_layout::{self, Rule, Shown};
use anyhow::Result;
use serde_json::{Value, json};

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
    read_in(name, bytes, "", Engine::default())
}

/// What reads the words of a picture: `ocr_engine` of the project
/// configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    /// The engine of Windows and the PP-OCRv5 models, each where it reads
    /// better: the models where both are at hand and read a line
    /// otherwise, unless Windows reads it the same way three times; the
    /// engine of Windows alone where the models are not at hand.
    #[default]
    Auto,
    /// The engine of Windows alone.
    Windows,
    /// The PP-OCRv5 models alone, where they are at hand.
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
/// several ways, the way the document writes elsewhere is taken.
pub fn read_in(name: &str, bytes: &[u8], known: &str, engine: Engine) -> (Value, Option<Value>) {
    if svg(name, bytes) {
        return (svg_reading(bytes), crate::picture::of_svg(bytes));
    }
    let mut read = match run(bytes) {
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
    let size = [read.width as usize, read.height as usize];
    let frame = [f64::from(read.width), f64::from(read.height)];
    let mut means = vec![];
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
        match model::read(size[0], size[1], &read.pixels) {
            Ok(lines) if engine == Engine::Ppocr => {
                read.lines = lines
                    .into_iter()
                    .map(|line| {
                        line.into_iter()
                            .map(|(text, rect)| (text, turned(&rect, -read.angle, frame)))
                            .collect()
                    })
                    .collect();
                means.push("read by the PP-OCRv5 models alone".to_owned());
                modelled = true;
            }
            Ok(lines) => {
                let taken = with_model(&mut read, lines, known);
                means.push(format!(
                    "read by the PP-OCRv5 models too, {taken} of its lines as they read them"
                ));
                modelled = true;
            }
            Err(error) if engine == Engine::Ppocr => {
                means.push(format!("the PP-OCRv5 models were not used: {error:#}"));
            }
            Err(_) => {}
        }
    }
    mend::tell(&mut read.lines);
    let mut picture = shown(&read);
    // The labels of a busy picture are read again each by itself, where
    // the engine of Windows alone read it.
    if written.is_empty()
        && !modelled
        && let Some(found) = &picture
        && let Some(mended) = reread_parts(&mut read, found, known)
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
    let (text, layout) = laid(&read, diagram);
    let mut reason = format!("Windows OCR ({}) executed on imported image", read.language);
    for mean in means {
        reason.push_str("; ");
        reason.push_str(&mean);
    }
    let mut result = json!({"status":"available","text":text,"reason":reason});
    if let Some(layout) = layout {
        result["layout"] = layout;
    }
    (result, picture)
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
/// the picture: the models read a stroke beside a label as a letter.
const STROKES: &str = "Il1|!-_=.,'`~•・ー一〇O0o口ロ■□●○◆";

/// Joins what the PP-OCRv5 models read (`lines`, each word where it stands
/// in the picture) to what the engine of Windows read. A line both read
/// alike stays as Windows gave it, its words where the engine placed them.
/// A line only the models read is added. A line they read otherwise is
/// read again by the engine of Windows by itself, three ways
/// ([`mend`]): the models' reading counts twice, as they misread less, and
/// is taken unless more readings agree on another. Gives how many lines
/// are taken as the models read them.
fn with_model(read: &mut Read, lines: Lines, known: &str) -> usize {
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
    let mut taken = 0;
    // The lines read otherwise, each with its box.
    type Unlike = ([f64; 4], Vec<(String, [f64; 4])>);
    let mut unlike: Vec<Unlike> = vec![];
    let mut added: Lines = vec![];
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
        mend::tell(&mut theirs);
        let mut ours = first(&read.lines, read.angle, &b);
        mend::tell(&mut ours);
        let (theirs_text, ours_text) = (mend::text_of(&theirs), mend::text_of(&ours));
        let line = theirs.pop().unwrap_or_default();
        if ours.is_empty() {
            let stroke = theirs_text.chars().count() == 1 && STROKES.contains(&theirs_text);
            if !stroke && !theirs_text.is_empty() {
                added.push(line);
                taken += 1;
            }
        } else if theirs_text != ours_text {
            unlike.push((b, line));
        }
    }
    // The lines read otherwise, each shown to the engine of Windows by
    // itself.
    const WAYS: [mend::Shown; 3] = [mend::Shown::Plain, mend::Shown::Twice, mend::Shown::Inked];
    let regions: Vec<[usize; 4]> = unlike
        .iter()
        .map(|(b, _)| {
            [
                (b[0] - 3.0).max(0.0) as usize,
                (b[1] - 3.0).max(0.0) as usize,
                ((b[2] + 3.0).ceil().max(0.0) as usize).min(size[0]),
                ((b[3] + 3.0).ceil().max(0.0) as usize).min(size[1]),
            ]
        })
        .collect();
    let mut shown = vec![];
    let mut scales = vec![];
    for region in &regions {
        for way in WAYS {
            let (wide, high, pixels, by) = mend::part(size[0], size[1], &read.pixels, *region, way);
            scales.push(([wide, high], by));
            shown.push((wide as u32, high as u32, pixels));
        }
    }
    let readings = if shown.is_empty() {
        Ok(vec![])
    } else {
        read_parts(shown)
    };
    for (n, (b, line)) in unlike.into_iter().enumerate() {
        let theirs = vec![line];
        let mut ours = first(&read.lines, read.angle, &b);
        mend::tell(&mut ours);
        // The models' reading twice, the three ways, and Windows' first.
        let mut ways: Vec<Lines> = vec![theirs.clone(), theirs];
        if let Ok(readings) = &readings {
            for way in 0..WAYS.len() {
                let (lines, angle) = &readings[n * WAYS.len() + way];
                let (shown, by) = scales[n * WAYS.len() + way];
                let region = regions[n];
                let mut lines =
                    mend::placed(lines.clone(), *angle, shown, [region[0], region[1]], by);
                mend::tell(&mut lines);
                ways.push(lines);
            }
        }
        ways.push(ours);
        let texts: Vec<String> = ways.iter().map(mend::text_of).collect();
        let chosen = mend::chosen(&texts, known);
        if chosen + 1 == ways.len() {
            continue;
        }
        taken += usize::from(chosen < 2);
        for words in &mut read.lines {
            words.retain(|(_, rect)| !within(&b, &turned(rect, read.angle, frame)));
        }
        added.extend(ways.swap_remove(chosen));
    }
    read.lines.retain(|line| !line.is_empty());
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
fn reread_parts(read: &mut Read, picture: &Value, known: &str) -> Option<usize> {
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
    let readings = read_parts(shown).ok()?;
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
                mend::tell(&mut lines);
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

/// The size of text the layout's measures are made for: a picture's words
/// are laid out at the scale its lines of text are this high.
const TEXT_SIZE: f64 = 10.0;
/// The most pixels a picture's rulings are looked for in.
const MAX_RULED_PIXELS: usize = 80_000_000;

/// The text of what was `read`, in the order it is read, and its layout:
/// none when no word was made out. `diagram` is the box of the diagram the
/// picture draws (`[x0, y0, x1, y1]` in its pixels), where it draws one:
/// the lines in it rule no table.
fn laid(read: &Read, diagram: Option<[f64; 4]>) -> (String, Option<Value>) {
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
        return (String::new(), None);
    }
    heights.sort_by(f64::total_cmp);
    let em = heights[heights.len() / 2].max(1.0);
    let scale = TEXT_SIZE / em;
    let shown: Vec<Shown<'_>> = words
        .iter()
        .map(|(text, rect, bottom, height)| {
            // A line of low marks alone, as a dash is, stands at mid-height.
            let (size, baseline) = if *height < 0.6 * em {
                (em, bottom - height / 2.0 + 0.4 * em)
            } else {
                (*height, *bottom)
            };
            Shown {
                text,
                x: rect[0] * scale,
                y: baseline * scale,
                width: rect[2] * scale,
                size: size * scale,
                upright: true,
                invisible: false,
                unit: None,
            }
        })
        .collect();
    // The lines a picture rules are looked for where its text is level.
    let rules = if level {
        pixel_rules(read.width as usize, read.height as usize, &read.pixels, em)
            .into_iter()
            .map(|rule| Rule {
                level: rule.level,
                at: rule.at * scale,
                from: rule.from * scale,
                to: rule.to * scale,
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
    let layout = page_layout::ruled_layout(&shown, rules, &[], &[], &figures);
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
    let layout = json!({
        "size":[read.width, read.height],
        "cells":cells,
        "merges":layout.merges,
        "tables":layout.tables
    });
    (text, Some(layout))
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
                while along < length {
                    if luma[at(line, along)] >= inked {
                        along += 1;
                        continue;
                    }
                    // A run, over gaps of a pixel or two.
                    let start = along;
                    let mut end = along + 1;
                    let mut next = end;
                    while next < length && next - end <= 2 {
                        if luma[at(line, next)] < inked {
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
                                .filter(|i| luma[at(other, *i)] < luma[at(line, *i)] + APART)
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
fn run(_bytes: &[u8]) -> Result<Read> {
    anyhow::bail!("Windows OCR requires Windows")
}

#[cfg(windows)]
fn run(bytes: &[u8]) -> Result<Read> {
    use std::{sync::mpsc, time::Duration};
    let bytes = bytes.to_vec();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(recognize_winrt(&bytes).map_err(anyhow::Error::from));
    });
    receiver
        .recv_timeout(Duration::from_secs(60))
        .map_err(|_| anyhow::anyhow!("OCR timed out after 60 seconds"))?
}

/// The parts of a picture read each by itself: for each (its width, its
/// height and its opaque BGRA pixels) the words of each line, and how far
/// the engine found their text turned.
#[cfg(not(windows))]
fn read_parts(_parts: Vec<(u32, u32, Vec<u8>)>) -> Result<Vec<(Lines, f64)>> {
    anyhow::bail!("Windows OCR requires Windows")
}

#[cfg(windows)]
fn read_parts(parts: Vec<(u32, u32, Vec<u8>)>) -> Result<Vec<(Lines, f64)>> {
    use std::{sync::mpsc, time::Duration};
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let read = || -> windows::core::Result<Vec<(Lines, f64)>> {
            let engine = engine()?;
            parts
                .iter()
                .map(|(width, height, pixels)| engine_read(&engine, pixels, *width, *height))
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

/// The words of each line the engine reads in opaque BGRA pixels, and how
/// far it finds their text turned: no angle is given for text it finds
/// level.
#[cfg(windows)]
fn engine_read(
    engine: &windows::Media::Ocr::OcrEngine,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> windows::core::Result<(Lines, f64)> {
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
fn recognize_winrt(bytes: &[u8]) -> windows::core::Result<Read> {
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
        |pixels: &[u8], width: u32, height: u32| engine_read(&engine, pixels, width, height);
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
        Read, enlarged, flatten, known_text, laid, pixel_rules, recognize, reread, turned,
    };
    use serde_json::json;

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
        let (text, layout) = laid(&read, None);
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
        };
        let (text, layout) = laid(&read, None);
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
        };
        let (text, layout) = laid(&read, None);
        assert_eq!(text, "受注票\norder no.");
        assert_eq!(layout.unwrap()["tables"], json!([]));
        let none = Read {
            lines: vec![],
            ..read
        };
        assert_eq!(laid(&none, None), (String::new(), None));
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
}
