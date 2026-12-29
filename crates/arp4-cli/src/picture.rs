//! What a picture shows besides its words: the shapes it draws and the
//! lines joining them, which shape stands in which, the boxes it has to
//! tick, the words it marks, the values of its chart, the controls of its
//! screen, and what kind of picture it is. The record is kept beside the
//! reading of the words, measured in the same pixels.
//!
//! A picture drawn from records (an SVG picture, a metafile) says what it
//! draws: its shapes and lines are read from the records. All else is made
//! out among the pixels the words were read from, and is a guess to be
//! checked against the picture: each kind of finding has its own module,
//! which says how it is found and what it cannot tell.
mod boxes;
mod chart;
mod emf;
mod emphasis;
mod graph;
mod marks;
mod raster;
mod records;
mod screen;
mod svg;

use crate::document_source::page_layout::unspaced;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};

/// A word read in a picture: its text, where it stands
/// (`[x, y, width, height]` in pixels from the top left) and the line of
/// text it is of.
#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub rect: [f64; 4],
    pub line: usize,
}

/// A picture as it was read: its size, its opaque BGRA pixels and the words
/// read in it.
pub struct Seen<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a [u8],
    pub words: &'a [Word],
}

/// The gap between words, in heights of the text, from which they are a
/// space apart, as in the text of the page they are laid out as.
const SPACE: f64 = 0.18;

/// The text of words of one line of text, from left to right: a space
/// between two where the picture leaves a gap and neither is written
/// without spaces. `em` is the height of the text.
pub(crate) fn text_of(words: &mut [&Word], em: f64) -> String {
    words.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
    let mut text = String::new();
    let mut end = f64::MIN;
    for word in words {
        let letters = text.chars().next_back().zip(word.text.chars().next());
        if letters.is_some_and(|(a, b)| !unspaced(a) && !unspaced(b))
            && word.rect[0] - end > SPACE * em
        {
            text.push(' ');
        }
        text.push_str(&word.text);
        end = word.rect[0] + word.rect[2];
    }
    text
}

/// The smallest picture, a side, anything is looked for in.
const LEAST_SIDE: usize = 16;
/// The most pixels a picture is looked through at; a larger one is looked
/// through at a part of its size.
const MAX_PIXELS: usize = 6_000_000;

/// The height of the text of a picture: that of the middle of its words,
/// or what a picture of its size is likely written at.
fn text_height(seen: &Seen<'_>) -> f64 {
    let mut heights: Vec<f64> = seen.words.iter().map(|word| word.rect[3]).collect();
    heights.sort_by(f64::total_cmp);
    match heights.get(heights.len() / 2) {
        Some(height) => height.max(6.0),
        None => (seen.width.min(seen.height) as f64 / 30.0).clamp(10.0, 24.0),
    }
}

/// The width and height a PNG file states, in pixels.
pub(crate) fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let header = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n")?
        .get(4..16)?
        .strip_prefix(b"IHDR")?;
    let number = |at: usize| Some(u32::from_be_bytes(header.get(at..at + 4)?.try_into().ok()?));
    Some((number(0)?, number(4)?))
}

/// Checks that `bytes` are a whole PNG picture: its chunks, the header
/// first, follow one another as written to the end chunk, and their data can
/// hold the pixels the header states. The pixels themselves are not read.
pub(crate) fn check_png(bytes: &[u8]) -> Result<()> {
    let mut rest = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n")
        .context("image asset is not a PNG")?;
    let cut =
        "image asset is a damaged PNG: it is cut off or changed; save the picture as a PNG again";
    // The bytes of the pixels, a line having a byte before them.
    let mut needed: Option<u64> = None;
    let mut data = 0u64;
    loop {
        let (length, after) = rest.split_first_chunk::<4>().context(cut)?;
        let length = usize::try_from(u32::from_be_bytes(*length))?;
        let (chunk, after) = after
            .split_at_checked(length.checked_add(4).context(cut)?)
            .context(cut)?;
        let (stated, after) = after.split_first_chunk::<4>().context(cut)?;
        rest = after;
        let (kind, body) = chunk.split_at(4);
        // Readers leave out a damaged chunk they need not know.
        if kind[0].is_ascii_uppercase() {
            let mut sum = flate2::Crc::new();
            sum.update(chunk);
            ensure!(sum.sum() == u32::from_be_bytes(*stated), cut);
        }
        match (kind, needed) {
            (b"IHDR", None) => {
                let (width, height) = png_size(bytes)
                    .filter(|(width, height)| *width > 0 && *height > 0)
                    .context("image asset is a PNG without a width and height")?;
                let samples = match body.get(9) {
                    Some(0 | 3) => 1,
                    Some(4) => 2,
                    Some(2) => 3,
                    Some(6) => 4,
                    _ => bail!(cut),
                };
                let bits = u64::from(*body.get(8).context(cut)?) * samples;
                let line = (u64::from(width) * bits).div_ceil(8) + 1;
                needed = Some(line.saturating_mul(u64::from(height)));
            }
            (_, None) => bail!(cut),
            (b"IDAT", _) => data += body.len() as u64,
            (b"IEND", Some(needed)) => {
                // Deflate makes at most 1,032 bytes of one.
                ensure!(data > 0 && needed <= data.saturating_mul(1032), cut);
                return Ok(());
            }
            _ => {}
        }
    }
}

/// The width and height a JPEG file states, in pixels: those of its first
/// frame header.
pub(crate) fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut rest = bytes.strip_prefix(b"\xff\xd8")?;
    loop {
        let [0xff, marker, after @ ..] = rest else {
            return None;
        };
        // Filled up with 0xFF before the marker.
        if *marker == 0xff {
            rest = &rest[1..];
            continue;
        }
        let length = usize::from(u16::from_be_bytes(after.get(..2)?.try_into().ok()?));
        // The frame headers, not the tables among them (DHT, JPG, DAC).
        if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            let side = |at: usize| {
                let side = u16::from_be_bytes(after.get(at..at + 2)?.try_into().ok()?);
                (side > 0).then_some(u32::from(side))
            };
            return Some((side(5)?, side(3)?));
        }
        rest = after.get(length.max(2)..)?;
    }
}

/// The picture at one pixel of each `by` along and down: of each block,
/// the pixel furthest from the colour most of the picture has, so thin
/// lines stay.
fn reduced(seen: &Seen<'_>, by: usize) -> (usize, usize, Vec<u8>) {
    let (width, height) = (seen.width / by, seen.height / by);
    let mut shades = vec![0usize; 4096];
    let key = |p: &[u8]| {
        (usize::from(p[2] >> 4) << 8) | (usize::from(p[1] >> 4) << 4) | usize::from(p[0] >> 4)
    };
    for pixel in seen.pixels.as_chunks::<4>().0.iter().step_by(7) {
        shades[key(pixel)] += 1;
    }
    let most = (0..4096).max_by_key(|shade| shades[*shade]).unwrap_or(0);
    let ground = [
        ((most >> 8) << 4 | 8) as u8,
        (((most >> 4) & 15) << 4 | 8) as u8,
        ((most & 15) << 4 | 8) as u8,
    ];
    let mut pixels = vec![255u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let mut furthest = (-1, 0);
            for dy in 0..by {
                for dx in 0..by {
                    let i = ((y * by + dy) * seen.width + x * by + dx) * 4;
                    let p = &seen.pixels[i..i + 4];
                    let far = raster::apart([p[2], p[1], p[0]], ground);
                    if far > furthest.0 {
                        furthest = (far, i);
                    }
                }
            }
            pixels[(y * width + x) * 4..][..4].copy_from_slice(&seen.pixels[furthest.1..][..4]);
        }
    }
    (width, height, pixels)
}

/// What the picture `seen` shows besides its words; none for a picture too
/// small to show anything.
pub fn of_pixels(seen: &Seen<'_>) -> Option<Value> {
    if seen.width < LEAST_SIDE
        || seen.height < LEAST_SIDE
        || seen.pixels.len() < seen.width * seen.height * 4
    {
        return None;
    }
    let by = (1..)
        .find(|by| (seen.width / by) * (seen.height / by) <= MAX_PIXELS)
        .unwrap_or(1);
    if by > 1 {
        let (width, height, pixels) = reduced(seen, by);
        let scale = 1.0 / by as f64;
        let words: Vec<Word> = seen
            .words
            .iter()
            .map(|word| Word {
                text: word.text.clone(),
                rect: word.rect.map(|n| n * scale),
                line: word.line,
            })
            .collect();
        let small = Seen {
            width,
            height,
            pixels: &pixels,
            words: &words,
        };
        return Some(read(&small, by as f64, [seen.width, seen.height]));
    }
    Some(read(seen, 1.0, [seen.width, seen.height]))
}

/// The record of what a drawing made of records shows: its shapes and
/// connectors with the strings `labels` each holds, and how many cells of
/// ruled tables it has. `em` is the height of its text.
fn recorded(
    drawn: &records::Drawn,
    labels: &[graph::Label],
    em: f64,
) -> (Vec<Value>, Vec<Value>, usize) {
    let (graph, cells) = records::graph(drawn, em);
    let (shapes, connectors) = graph.record(labels, em, 1.0);
    (shapes, connectors, cells)
}

/// Whether lines join shapes: a diagram.
fn diagram(shapes: &[Value], connectors: &[Value]) -> bool {
    shapes.len() >= 2
        && connectors
            .iter()
            .any(|c| c.get("from").is_some() && c.get("to").is_some())
}

/// What an SVG picture shows besides its words: the shapes its elements
/// draw and the lines joining them, measured as the picture measures
/// itself. None for a picture that cannot be read or draws nothing.
pub fn of_svg(bytes: &[u8]) -> Option<Value> {
    let (drawn, size) = svg::read(bytes).ok()?;
    if drawn.outlines.is_empty() && drawn.strokes.is_empty() && drawn.labels.is_empty() {
        return None;
    }
    let em = records::text_height(&drawn, size);
    let (shapes, connectors, cells) = recorded(&drawn, &drawn.labels, em);
    let kind = if diagram(&shapes, &connectors) {
        "diagram"
    } else if cells >= 4 {
        "table"
    } else if !drawn.labels.is_empty() {
        "text"
    } else {
        "other"
    };
    let mut record = Map::new();
    record.insert("basis".into(), json!("records"));
    record.insert("kind".into(), json!(kind));
    record.insert(
        "size".into(),
        json!([size[0].round() as i64, size[1].round() as i64]),
    );
    if !shapes.is_empty() {
        record.insert("shapes".into(), json!(shapes));
    }
    if !connectors.is_empty() {
        record.insert("connectors".into(), json!(connectors));
    }
    Some(Value::Object(record))
}

/// What the records of an enhanced metafile draw, in the pixels of a
/// picture of `size` drawn from it: its shapes and connectors with the
/// strings its records write. None for what is no enhanced metafile or
/// draws no shape.
pub fn of_emf(records: &[u8], size: [usize; 2]) -> Option<Value> {
    let measures = [size[0] as f64, size[1] as f64];
    let drawn = emf::read(records, measures)?;
    let em = records::text_height(&drawn, measures);
    let (shapes, connectors, cells) = recorded(&drawn, &drawn.labels, em);
    if shapes.is_empty() {
        return None;
    }
    let kind = if diagram(&shapes, &connectors) {
        "diagram"
    } else if cells >= 4 {
        "table"
    } else if !drawn.labels.is_empty() {
        "text"
    } else {
        "other"
    };
    let mut record = Map::new();
    record.insert("basis".into(), json!("records"));
    record.insert("kind".into(), json!(kind));
    record.insert("size".into(), json!(size));
    record.insert("shapes".into(), json!(shapes));
    if !connectors.is_empty() {
        record.insert("connectors".into(), json!(connectors));
    }
    Some(Value::Object(record))
}

/// The strings the records of an enhanced metafile write, each a word
/// where it stands in a picture of `size` drawn from it: what the metafile
/// says its text is. None for a metafile that writes none as letters.
pub fn metafile_words(records: &[u8], size: [usize; 2]) -> Vec<Word> {
    emf::read(records, [size[0] as f64, size[1] as f64])
        .map(|drawn| {
            drawn
                .labels
                .into_iter()
                .map(|label| Word {
                    text: label.text,
                    rect: [
                        label.bounds[0],
                        label.bounds[1],
                        label.bounds[2] - label.bounds[0],
                        label.bounds[3] - label.bounds[1],
                    ],
                    line: label.line,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What a metafile shows besides its words: `seen` is the picture drawn
/// from it, `records` the enhanced metafile itself. The shapes and
/// connectors are those its records draw, where they draw any, in the
/// pixels of the picture drawn; their text is that of the records, or the
/// words read where the records give no strings. A chart or a screen is
/// read from the pixels, as any picture is.
pub fn of_metafile(records: &[u8], seen: &Seen<'_>) -> Option<Value> {
    let mut picture = of_pixels(seen)?;
    if matches!(picture["kind"].as_str(), Some("chart" | "screen" | "photo")) {
        return Some(picture);
    }
    let size = [seen.width as f64, seen.height as f64];
    let Some(drawn) = emf::read(records, size) else {
        return Some(picture);
    };
    let words: Vec<graph::Label> = seen
        .words
        .iter()
        .map(|word| graph::Label {
            text: word.text.clone(),
            bounds: [
                word.rect[0],
                word.rect[1],
                word.rect[0] + word.rect[2],
                word.rect[1] + word.rect[3],
            ],
            line: word.line,
        })
        .collect();
    let labels = if drawn.labels.is_empty() {
        &words
    } else {
        &drawn.labels
    };
    let em = if drawn.labels.is_empty() {
        text_height(seen)
    } else {
        records::text_height(&drawn, size)
    };
    let (shapes, connectors, _) = recorded(&drawn, labels, em);
    if shapes.is_empty() {
        return Some(picture);
    }
    if diagram(&shapes, &connectors) {
        picture["kind"] = json!("diagram");
    }
    picture["basis"] = json!("records");
    picture["shapes"] = json!(shapes);
    match connectors.is_empty() {
        true => {
            picture.as_object_mut()?.remove("connectors");
        }
        false => picture["connectors"] = json!(connectors),
    }
    Some(picture)
}

/// How many colours a picture has, a few of its pixels each, and the share
/// of it that is of its eight commonest: a drawing has few colours and is
/// mostly of a few, a photograph has many and is mostly of none.
fn palette(seen: &Seen<'_>) -> (usize, f64) {
    let mut shades = vec![0u32; 4096];
    for pixel in seen.pixels.as_chunks::<4>().0 {
        shades[(usize::from(pixel[2] >> 4) << 8)
            | (usize::from(pixel[1] >> 4) << 4)
            | usize::from(pixel[0] >> 4)] += 1;
    }
    let least = (seen.width * seen.height / 5000).max(1) as u32;
    let colours = shades.iter().filter(|count| **count >= least).count();
    shades.sort_unstable_by(|a, b| b.cmp(a));
    let common: u32 = shades[..8].iter().sum();
    (
        colours,
        f64::from(common) / (seen.width * seen.height).max(1) as f64,
    )
}

/// The colours from which a picture is a photograph, where less than this
/// share of it is areas of one colour.
const PHOTOGRAPH: (usize, f64) = (256, 0.6);
/// The share of a picture of many colours that is of its eight commonest
/// under which it is a photograph, whatever its areas: saved with loss, a
/// photograph is smooth, its pixels side by side all alike.
const COMMON: f64 = 0.3;
/// The grain ([`raster::grain`]) from which a picture is looked through
/// without it.
const GRAIN: i32 = 3;
/// The share of a picture without words that is not its ground under
/// which it is blank.
const BLANK: f64 = 0.002;

/// The record of the picture `seen`, its measures `scale` times what they
/// are found as and its size `size`.
fn read(seen: &Seen<'_>, scale: f64, size: [usize; 2]) -> Value {
    let em = text_height(seen);
    let reach = ((0.3 * em).round() as usize).clamp(2, 10);
    let regions = raster::Regions::of(seen.width, seen.height, seen.pixels, reach);
    let count = (seen.width * seen.height) as f64;
    let mut record = Map::new();
    record.insert("basis".into(), json!("pixels"));
    record.insert("kind".into(), Value::Null);
    record.insert("size".into(), json!(size));
    // A photograph is not looked through: what it shows is no drawing.
    let (mut wide, mut grounded) = (0, 0);
    for r in 0..regions.list.len() {
        if regions.wide(r) {
            wide += regions.list[r].area;
        }
        if regions.grounded(r) {
            grounded += regions.list[r].area;
        }
    }
    let (colours, common) = palette(seen);
    if colours >= PHOTOGRAPH.0 && ((wide as f64) < PHOTOGRAPH.1 * count || common < COMMON) {
        record.insert("kind".into(), json!("photo"));
        return Value::Object(record);
    }
    // A grainy drawing is looked through without its grain, which parts
    // each area of one colour into specks.
    let grain = raster::grain(seen.width, seen.height, seen.pixels);
    let calmed;
    let (seen, regions) = if grain >= GRAIN {
        calmed = raster::calmed(seen.width, seen.height, seen.pixels, grain);
        let seen = Seen {
            width: seen.width,
            height: seen.height,
            pixels: &calmed,
            words: seen.words,
        };
        let regions = raster::Regions::of(seen.width, seen.height, &calmed, reach);
        (seen, regions)
    } else {
        (
            Seen {
                width: seen.width,
                height: seen.height,
                pixels: seen.pixels,
                words: seen.words,
            },
            regions,
        )
    };
    let seen = &seen;
    let found = boxes::find(&regions, seen.words, em);
    let labels: Vec<graph::Label> = seen
        .words
        .iter()
        .map(|word| graph::Label {
            text: word.text.clone(),
            bounds: [
                word.rect[0],
                word.rect[1],
                word.rect[0] + word.rect[2],
                word.rect[1] + word.rect[3],
            ],
            line: word.line,
        })
        .collect();
    let (mut shapes, mut connectors) = found.graph.record(&labels, em, scale);
    let lots = raster::Lots::of(&regions, 60);
    let marks = marks::record(&marks::find(&regions, &lots, seen.words, em), scale);
    let emphasis = emphasis::find(&regions, &lots, seen.words, em, scale);
    let chart = chart::find(&regions, seen.words, em, scale);
    let diagram = diagram(&shapes, &connectors);
    let mut controls = vec![];
    let kind = if chart.is_some() {
        // The bars of a chart are no shapes.
        shapes.clear();
        connectors.clear();
        "chart"
    } else if diagram {
        "diagram"
    } else if let Some((found, rest)) = screen::find(&regions, seen.words, &shapes, em, scale) {
        controls = found;
        shapes = rest;
        "screen"
    } else if found.cells >= 4 {
        "table"
    } else if !seen.words.is_empty() {
        "text"
    } else if count - (grounded as f64) < BLANK * count {
        "blank"
    } else {
        "other"
    };
    record.insert("kind".into(), json!(kind));
    for (key, list) in [
        ("shapes", shapes),
        ("connectors", connectors),
        ("controls", controls),
        ("marks", marks),
        ("emphasis", emphasis),
    ] {
        if !list.is_empty() {
            record.insert(key.into(), json!(list));
        }
    }
    if let Some(chart) = chart {
        record.insert("chart".into(), chart);
    }
    Value::Object(record)
}

#[cfg(test)]
pub(crate) mod canvas {
    //! Pictures drawn for the tests: lines, boxes, ellipses, polygons and
    //! words, the words as marks where their letters would be.
    use super::{Seen, Word};

    pub(crate) struct Canvas {
        pub width: usize,
        pub height: usize,
        pub pixels: Vec<u8>,
        pub words: Vec<Word>,
    }

    pub(crate) const BLACK: [u8; 3] = [0, 0, 0];

    impl Canvas {
        pub fn new(width: usize, height: usize) -> Self {
            Self {
                width,
                height,
                pixels: vec![255; width * height * 4],
                words: vec![],
            }
        }

        pub fn seen(&self) -> Seen<'_> {
            Seen {
                width: self.width,
                height: self.height,
                pixels: &self.pixels,
                words: &self.words,
            }
        }

        pub fn dot(&mut self, x: i64, y: i64, [r, g, b]: [u8; 3]) {
            if x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height {
                let i = (y as usize * self.width + x as usize) * 4;
                self.pixels[i..i + 4].copy_from_slice(&[b, g, r, 255]);
            }
        }

        /// The box from `(x0, y0)` to `(x1, y1)`, filled.
        pub fn fill(&mut self, [x0, y0, x1, y1]: [i64; 4], colour: [u8; 3]) {
            for y in y0..=y1 {
                for x in x0..=x1 {
                    self.dot(x, y, colour);
                }
            }
        }

        /// A line `thick` pixels thick.
        pub fn line(&mut self, from: (i64, i64), to: (i64, i64), thick: i64, colour: [u8; 3]) {
            let steps = (to.0 - from.0).abs().max((to.1 - from.1).abs()).max(1);
            for n in 0..=steps {
                let x = from.0 + (to.0 - from.0) * n / steps;
                let y = from.1 + (to.1 - from.1) * n / steps;
                self.fill([x, y, x + thick - 1, y + thick - 1], colour);
            }
        }

        /// The outline of a box, two pixels thick.
        pub fn outline(&mut self, [x0, y0, x1, y1]: [i64; 4], colour: [u8; 3]) {
            self.line((x0, y0), (x1, y0), 2, colour);
            self.line((x0, y1), (x1, y1), 2, colour);
            self.line((x0, y0), (x0, y1), 2, colour);
            self.line((x1, y0), (x1, y1), 2, colour);
        }

        /// The outline through `points`, closed, two pixels thick.
        pub fn polygon(&mut self, points: &[(i64, i64)], colour: [u8; 3]) {
            for (n, from) in points.iter().enumerate() {
                self.line(*from, points[(n + 1) % points.len()], 2, colour);
            }
        }

        /// The outline of the ellipse in a box, two pixels thick.
        pub fn ellipse(&mut self, [x0, y0, x1, y1]: [i64; 4], colour: [u8; 3]) {
            let (cx, cy) = ((x0 + x1) as f64 / 2.0, (y0 + y1) as f64 / 2.0);
            let (rx, ry) = ((x1 - x0) as f64 / 2.0, (y1 - y0) as f64 / 2.0);
            for n in 0..2000 {
                let t = f64::from(n) * std::f64::consts::TAU / 2000.0;
                let (x, y) = (cx + rx * t.cos(), cy + ry * t.sin());
                self.fill([x as i64, y as i64, x as i64 + 1, y as i64 + 1], colour);
            }
        }

        /// A filled arrowhead with its tip at `tip`, pointing along
        /// `(dx, dy)` (one of them 0, the other 1 or -1).
        pub fn head(&mut self, tip: (i64, i64), (dx, dy): (i64, i64), colour: [u8; 3]) {
            for back in 0..12 {
                let half = back / 2;
                for side in -half..=half {
                    let x = tip.0 - dx * back + dy.abs() * side;
                    let y = tip.1 - dy * back + dx.abs() * side;
                    self.fill([x, y, x + 1, y + 1], colour);
                }
            }
        }

        /// A word 16 pixels high from `(x, y)`, 10 pixels a letter, drawn
        /// as the strokes of letters, of the `line`th line of text.
        pub fn word(&mut self, text: &str, (x, y): (i64, i64), line: usize, colour: [u8; 3]) {
            let width = text.chars().count() as i64 * 10;
            for letter in 0..text.chars().count() as i64 {
                let left = x + letter * 10;
                self.fill([left + 1, y + 2, left + 2, y + 14], colour);
                self.fill([left + 1, y + 2, left + 7, y + 3], colour);
                self.fill([left + 1, y + 13, left + 7, y + 14], colour);
            }
            self.words.push(Word {
                text: text.to_owned(),
                rect: [x as f64, y as f64, width as f64, 16.0],
                line,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        canvas::{BLACK, Canvas},
        of_pixels,
    };
    use serde_json::json;

    #[test]
    fn the_size_a_jpeg_states_is_that_of_its_frame_header() {
        let segment = |marker: u8, body: &[u8]| {
            let length = (body.len() as u16 + 2).to_be_bytes();
            [&[0xff, marker], &length[..], body].concat()
        };
        // Its tables come before the frame header, one of them (DHT) with a
        // marker among those of the frame headers.
        let frame = segment(0xc2, &[8, 0x01, 0x02, 0x03, 0x04, 3]);
        let jpeg = [
            &[0xff, 0xd8][..],
            &segment(0xe0, b"JFIF\0"),
            &segment(0xc4, &[0; 20]),
            &[0xff],
            &frame,
        ]
        .concat();
        assert_eq!(super::jpeg_size(&jpeg), Some((0x0304, 0x0102)));
        // Cut short anywhere, or another file, it states none.
        for end in 0..jpeg.len() - 1 {
            assert_eq!(super::jpeg_size(&jpeg[..end]), None, "{end}");
        }
        assert_eq!(super::jpeg_size(b"\x89PNG\r\n\x1a\n"), None);
    }

    #[test]
    fn boxes_joined_by_lines_are_shapes_and_connectors() {
        // Start -> Check (a diamond) -> Done, and a plain line down from
        // Check to a filled, rounded Stop.
        let mut canvas = Canvas::new(700, 400);
        canvas.outline([40, 60, 160, 120], BLACK);
        canvas.word("Start", (70, 82), 0, BLACK);
        canvas.polygon(&[(320, 40), (420, 90), (320, 140), (220, 90)], BLACK);
        canvas.word("Check", (295, 82), 1, BLACK);
        canvas.ellipse([500, 55, 660, 125], BLACK);
        canvas.word("Done", (560, 82), 2, BLACK);
        canvas.line((162, 90), (218, 90), 2, BLACK);
        canvas.head((218, 90), (1, 0), BLACK);
        canvas.line((422, 90), (498, 90), 2, BLACK);
        canvas.head((498, 90), (1, 0), BLACK);
        canvas.word("yes", (445, 66), 3, BLACK);
        canvas.fill([250, 260, 390, 330], [200, 220, 250]);
        canvas.word("Stop", (300, 288), 4, BLACK);
        canvas.line((320, 142), (320, 258), 2, BLACK);
        let picture = of_pixels(&canvas.seen()).unwrap();
        assert_eq!(picture["basis"], "pixels");
        assert_eq!(picture["kind"], "diagram");
        assert_eq!(picture["size"], json!([700, 400]));
        let shapes = picture["shapes"].as_array().unwrap();
        let named: Vec<(&str, &str, &str)> = shapes
            .iter()
            .map(|shape| {
                (
                    shape["id"].as_str().unwrap(),
                    shape["geometry"].as_str().unwrap(),
                    shape["text"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            named,
            [
                ("s1", "rect", "Start"),
                ("s2", "diamond", "Check"),
                ("s3", "ellipse", "Done"),
                ("s4", "rect", "Stop")
            ],
            "{picture}"
        );
        assert_eq!(shapes[3]["fill"], "C8DCFA");
        assert!(shapes[0].get("fill").is_none());
        let joined: Vec<(&str, &str, &str, &str)> = picture["connectors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["from"].as_str().unwrap(),
                    c["to"].as_str().unwrap(),
                    c["arrow"].as_str().unwrap(),
                    c["text"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            joined,
            [
                ("s1", "s2", "to", ""),
                ("s2", "s3", "to", "yes"),
                ("s2", "s4", "none", "")
            ],
            "{picture}"
        );
    }

    #[test]
    fn a_shape_in_a_shape_is_inside_it_and_a_table_is_no_shape() {
        let mut canvas = Canvas::new(600, 420);
        // A frame titled Zone around two boxes, a line between them.
        canvas.outline([20, 20, 380, 200], BLACK);
        canvas.word("Zone", (30, 28), 0, BLACK);
        canvas.outline([50, 90, 150, 150], BLACK);
        canvas.word("A", (95, 112), 1, BLACK);
        canvas.outline([250, 90, 350, 150], BLACK);
        canvas.word("B", (295, 112), 1, BLACK);
        canvas.line((152, 120), (248, 120), 2, BLACK);
        // A table of two columns and rows under a heading across it.
        canvas.outline([420, 200, 580, 400], BLACK);
        canvas.line((420, 240), (580, 240), 2, BLACK);
        canvas.line((500, 240), (500, 400), 2, BLACK);
        canvas.line((420, 320), (580, 320), 2, BLACK);
        let picture = of_pixels(&canvas.seen()).unwrap();
        let shapes = picture["shapes"].as_array().unwrap();
        assert_eq!(shapes.len(), 3, "{picture}");
        assert_eq!(shapes[0]["text"], "Zone");
        assert!(shapes[0].get("inside").is_none());
        assert_eq!(shapes[1]["text"], "A");
        assert_eq!(shapes[1]["inside"], "s1");
        assert_eq!(shapes[2]["inside"], "s1");
        let connectors = picture["connectors"].as_array().unwrap();
        assert_eq!(connectors.len(), 1, "{picture}");
        assert_eq!(connectors[0]["from"], "s2");
        assert_eq!(connectors[0]["to"], "s3");
        assert_eq!(connectors[0]["arrow"], "none");
    }

    #[test]
    fn a_dashed_line_across_the_outlines_of_two_frames_joins_the_shapes_in_them() {
        let mut canvas = Canvas::new(760, 300);
        canvas.outline([20, 20, 300, 280], BLACK);
        canvas.word("Left", (30, 28), 0, BLACK);
        canvas.outline([460, 20, 740, 280], BLACK);
        canvas.word("Right", (470, 28), 0, BLACK);
        canvas.outline([70, 120, 220, 190], BLACK);
        canvas.word("A", (140, 147), 1, BLACK);
        canvas.outline([540, 120, 690, 190], BLACK);
        canvas.word("B", (610, 147), 1, BLACK);
        // Dashes that leave the outlines of the frames in their gaps.
        for x in (222..538).step_by(20) {
            canvas.line((x, 155), ((x + 14).min(538), 155), 2, BLACK);
        }
        let picture = of_pixels(&canvas.seen()).unwrap();
        let shapes = picture["shapes"]
            .as_array()
            .unwrap_or_else(|| panic!("{picture}"));
        let named: Vec<&str> = shapes
            .iter()
            .map(|shape| shape["text"].as_str().unwrap_or(""))
            .collect();
        assert_eq!(named, ["Left", "A", "Right", "B"], "{picture}");
        let connectors = picture["connectors"].as_array().unwrap();
        assert_eq!(connectors.len(), 1, "{picture}");
        assert_eq!(connectors[0]["from"], "s2", "{picture}");
        assert_eq!(connectors[0]["to"], "s4", "{picture}");
        assert_eq!(connectors[0]["arrow"], "none", "{picture}");
    }

    #[test]
    fn a_frame_the_lines_of_its_shapes_part_is_a_shape_still() {
        // Two boxes in a frame, a line between them and one from each out
        // of the frame: the lines close off part of the frame's inside.
        let mut canvas = Canvas::new(700, 420);
        canvas.outline([20, 20, 380, 400], BLACK);
        canvas.word("Zone", (30, 28), 0, BLACK);
        canvas.outline([80, 80, 240, 150], BLACK);
        canvas.word("A", (155, 107), 1, BLACK);
        canvas.outline([80, 270, 240, 340], BLACK);
        canvas.word("B", (155, 297), 2, BLACK);
        canvas.outline([520, 80, 680, 150], BLACK);
        canvas.word("C", (595, 107), 1, BLACK);
        canvas.outline([520, 270, 680, 340], BLACK);
        canvas.word("D", (595, 297), 2, BLACK);
        canvas.line((160, 152), (160, 268), 2, BLACK);
        canvas.line((242, 115), (518, 115), 2, BLACK);
        canvas.line((242, 305), (518, 305), 2, BLACK);
        let picture = of_pixels(&canvas.seen()).unwrap();
        let shapes = picture["shapes"].as_array().unwrap();
        let zone = shapes
            .iter()
            .find(|shape| shape["text"] == "Zone")
            .unwrap_or_else(|| panic!("{picture}"));
        assert_eq!(zone["geometry"], "rect", "{picture}");
        assert_eq!(shapes.len(), 5, "{picture}");
        let name = |id: &serde_json::Value| {
            shapes
                .iter()
                .find(|shape| shape["id"] == *id)
                .map(|shape| shape["text"].as_str().unwrap().to_string())
                .unwrap()
        };
        let mut joined: Vec<(String, String)> = picture["connectors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (name(&c["from"]), name(&c["to"])))
            .collect();
        joined.sort();
        assert_eq!(
            joined,
            [
                ("A".to_string(), "B".to_string()),
                ("A".to_string(), "C".to_string()),
                ("B".to_string(), "D".to_string())
            ],
            "{picture}"
        );
    }

    #[test]
    fn a_field_is_a_list_to_choose_from_only_with_a_mark_at_its_end() {
        let mut canvas = Canvas::new(600, 260);
        canvas.word("Name", (40, 70), 0, BLACK);
        canvas.outline([200, 60, 500, 96], [122, 122, 122]);
        canvas.word("Dept", (40, 130), 1, BLACK);
        canvas.outline([200, 120, 500, 156], [122, 122, 122]);
        canvas.polygon(&[(474, 133), (488, 133), (481, 142)], BLACK);
        let picture = of_pixels(&canvas.seen()).unwrap();
        assert_eq!(picture["kind"], "screen", "{picture}");
        let kinds: Vec<(&str, &str)> = picture["controls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["kind"].as_str().unwrap(), c["label"].as_str().unwrap()))
            .collect();
        assert_eq!(kinds, [("input", "Name"), ("select", "Dept")], "{picture}");
    }

    #[test]
    fn a_box_filled_clear_of_its_outline_is_ticked_and_a_filled_square_is_none() {
        let mut canvas = Canvas::new(400, 200);
        canvas.outline([40, 40, 64, 64], BLACK);
        canvas.fill([47, 47, 57, 57], BLACK);
        canvas.word("Done", (80, 44), 0, BLACK);
        canvas.outline([40, 100, 64, 124], BLACK);
        canvas.word("Open", (80, 104), 1, BLACK);
        canvas.fill([40, 150, 64, 174], BLACK);
        canvas.word("Mark", (80, 154), 2, BLACK);
        let picture = of_pixels(&canvas.seen()).unwrap();
        let marks: Vec<(&str, bool)> = picture["marks"]
            .as_array()
            .unwrap_or_else(|| panic!("{picture}"))
            .iter()
            .map(|mark| {
                (
                    mark["text"].as_str().unwrap(),
                    mark["checked"].as_bool().unwrap(),
                )
            })
            .collect();
        assert_eq!(marks, [("Done", true), ("Open", false)], "{picture}");
    }

    #[test]
    fn a_line_that_forks_from_one_shape_to_a_row_of_shapes_joins_it_to_each() {
        // Who reports to whom: one box over three, a line down from it
        // that runs along and down to each.
        let mut canvas = Canvas::new(700, 260);
        canvas.outline([290, 20, 410, 70], BLACK);
        canvas.word("Head", (330, 37), 0, BLACK);
        for (n, x) in [60, 290, 520].into_iter().enumerate() {
            canvas.outline([x, 160, x + 120, 210], BLACK);
            canvas.word(["One", "Two", "Six"][n], (x + 45, 177), 1, BLACK);
            canvas.line((x + 60, 115), (x + 60, 158), 2, BLACK);
        }
        canvas.line((350, 72), (350, 115), 2, BLACK);
        canvas.line((120, 115), (580, 115), 2, BLACK);
        let picture = of_pixels(&canvas.seen()).unwrap();
        let joined: Vec<(&str, &str)> = picture["connectors"]
            .as_array()
            .unwrap_or_else(|| panic!("{picture}"))
            .iter()
            .map(|c| (c["from"].as_str().unwrap(), c["to"].as_str().unwrap()))
            .collect();
        assert_eq!(
            joined,
            [("s1", "s2"), ("s1", "s3"), ("s1", "s4")],
            "{picture}"
        );
    }

    #[test]
    fn cells_with_worn_corners_are_a_table_still() {
        // A table of three columns and rows as a scan shows it: where its
        // rules cross they are blotted, so no cell has square corners.
        let mut canvas = Canvas::new(520, 300);
        let (xs, ys) = ([40, 180, 320, 460], [40, 110, 180, 250]);
        for y in ys {
            canvas.line((xs[0], y), (xs[3], y), 2, BLACK);
        }
        for x in xs {
            canvas.line((x, ys[0]), (x, ys[3]), 2, BLACK);
        }
        for y in ys {
            for x in xs {
                for n in 0..7 {
                    // A blot wider at the crossing than away from it.
                    canvas.fill([x - 7 + n, y - n, x + 8 - n, y + 1 + n], BLACK);
                }
            }
        }
        for (row, y) in ys[..3].iter().enumerate() {
            for (column, x) in xs[..3].iter().enumerate() {
                canvas.word("cell", (x + 40, y + 28), row * 3 + column, BLACK);
            }
        }
        let picture = of_pixels(&canvas.seen()).unwrap();
        assert_eq!(picture["kind"], "table", "{picture}");
        assert!(picture.get("shapes").is_none(), "{picture}");
    }

    #[test]
    fn the_seam_between_bars_that_touch_is_no_line_of_a_chart() {
        // Two bars side by side at each of three categories, one column of
        // pixels between them of a colour between theirs, as a picture
        // scaled down shows bars that touch.
        let (blue, orange, seam) = ([68, 114, 196], [237, 125, 49], [152, 120, 122]);
        let mut canvas = Canvas::new(520, 340);
        canvas.line((80, 30), (80, 280), 2, BLACK);
        canvas.line((80, 280), (500, 280), 2, BLACK);
        for (n, text) in ["0", "50", "100"].iter().enumerate() {
            let y = 280 - 100 * n as i64;
            canvas.word(text, (70 - 10 * text.len() as i64, y - 8), n, BLACK);
        }
        let heights = [[120, 60], [200, 160], [80, 140]];
        for (n, name) in ["Q1", "Q2", "Q3"].iter().enumerate() {
            let x = 120 + 130 * n as i64;
            canvas.fill([x, 280 - heights[n][0], x + 39, 279], blue);
            canvas.fill([x + 41, 280 - heights[n][1], x + 80, 279], orange);
            let low = heights[n][0].min(heights[n][1]);
            canvas.fill([x + 40, 280 - low, x + 40, 279], seam);
            canvas.word(name, (x + 30, 292), 3, BLACK);
        }
        let picture = of_pixels(&canvas.seen()).unwrap();
        let chart = &picture["chart"];
        assert_eq!(chart["type"], "bar", "{picture}");
        assert_eq!(chart["series"].as_array().unwrap().len(), 2, "{picture}");
    }

    #[test]
    fn what_lines_close_off_between_shapes_is_no_shape() {
        // Two boxes one over the other, joined by a line at each side: the
        // ground between the lines is closed off, and is no shape.
        let mut canvas = Canvas::new(400, 400);
        canvas.outline([60, 40, 340, 110], BLACK);
        canvas.word("Request", (160, 66), 0, BLACK);
        canvas.outline([60, 280, 340, 350], BLACK);
        canvas.word("Reply", (170, 306), 1, BLACK);
        canvas.line((120, 112), (120, 278), 2, BLACK);
        canvas.head((120, 278), (0, 1), BLACK);
        canvas.line((280, 112), (280, 278), 2, BLACK);
        canvas.head((280, 112), (0, -1), BLACK);
        let picture = of_pixels(&canvas.seen()).unwrap();
        assert_eq!(picture["shapes"].as_array().unwrap().len(), 2, "{picture}");
        let joined: Vec<(&str, &str, &str)> = picture["connectors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["from"].as_str().unwrap(),
                    c["to"].as_str().unwrap(),
                    c["arrow"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            joined,
            [("s1", "s2", "to"), ("s2", "s1", "to")],
            "{picture}"
        );
    }
}
