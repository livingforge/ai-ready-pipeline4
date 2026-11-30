//! Reading the text of a picture with the PP-OCRv5 models: one finds the
//! lines of text, the other reads each line and tells where along it each
//! letter stands. The models are two files kept beside the executable
//! (`third-party/ppocr` in the source); where they are missing there is no
//! such reading.
//!
//! They are run here, by code of this program alone (`tract`): no library
//! is loaded to run them, and nothing is reported to anyone.
use super::Lines;
use anyhow::{Context, Result, anyhow, ensure};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use tract_onnx::prelude::{
    Datum, Framework, InferenceFact, InferenceModelExt, IntoRunnable, Tensor, TypedRunnableModel,
    tvec,
};

/// The folder of the models beside the executable.
const FOLDER: &str = "ocr";
/// The files in it.
const DETECTOR: &str = "PP-OCRv5_mobile_det.onnx";
const READER: &str = "PP-OCRv5_mobile_rec.onnx";

/// The shorter side a picture is shown the detector at, at least, and the
/// longer at most; both sides in multiples of this step.
const SIDES: [f32; 2] = [736.0, 1920.0];
const STEP: f32 = 32.0;
/// How sure the detector is of a pixel of text, and of a line, at least.
const TEXT: [f32; 2] = [0.3, 0.5];
/// How much a line the detector finds is grown: by its area over the way
/// around it, this many times.
const GROWN: f32 = 1.6;
/// How high a line is shown the reader, how wide at most, and the step its
/// width is rounded up by: a model is made ready for each size it is shown.
const HIGH: usize = 48;
const WIDEST: usize = 3200;
const WIDTHS: usize = 32;
/// How sure the reader is of a line's letters, at least.
const SURE: f32 = 0.5;
/// The most sizes each model is kept ready for.
const READY: [usize; 2] = [4, 96];

/// A model as its file gives it, and ready to run for each size of picture
/// it has been shown.
struct Model {
    proto: tract_onnx::pb::ModelProto,
    ready: BTreeMap<[usize; 2], Arc<TypedRunnableModel>>,
    most: usize,
}

impl Model {
    fn of(path: &PathBuf, most: usize) -> Result<Self> {
        let proto = tract_onnx::onnx()
            .proto_model_for_path(path)
            .map_err(|error| anyhow!("{} could not be read: {error:#}", path.display()))?;
        Ok(Self {
            proto,
            ready: BTreeMap::new(),
            most,
        })
    }

    /// What the model makes of a picture `to[0]` wide and `to[1]` high,
    /// given as its planes.
    fn run(&mut self, to: [usize; 2], planes: Vec<f32>) -> Result<Vec<f32>> {
        if !self.ready.contains_key(&to) {
            if self.ready.len() >= self.most {
                self.ready.clear();
            }
            // The sizes the file notes for what the model gives are those
            // of no picture in particular: they are left out.
            let ready = tract_onnx::onnx()
                .with_ignore_output_shapes(true)
                .with_ignore_value_info(true)
                .model_for_proto_model(&self.proto)
                .and_then(|model| {
                    model.with_input_fact(
                        0,
                        InferenceFact::dt_shape(f32::datum_type(), tvec!(1, 3, to[1], to[0])),
                    )
                })
                .and_then(|model| model.into_optimized())
                .and_then(|model| model.into_runnable())
                .map_err(|error| anyhow!("the model could not be made ready: {error:#}"))?;
            self.ready.insert(to, ready);
        }
        let input = Tensor::from_shape(&[1, 3, to[1], to[0]], &planes)
            .map_err(|error| anyhow!("{error:#}"))?;
        let given = self.ready[&to]
            .run(tvec!(input.into()))
            .map_err(|error| anyhow!("the model failed: {error:#}"))?;
        let values = given[0]
            .to_plain_array_view::<f32>()
            .map_err(|error| anyhow!("{error:#}"))?;
        Ok(values.iter().copied().collect())
    }
}

struct Engine {
    detector: Model,
    reader: Model,
    /// The letter of each class the reader tells: none for the first.
    letters: Vec<String>,
}

/// Where the models are kept: the folder `ARP4_OCR_DIR` names, else the
/// folder `ocr` beside the executable.
fn folder() -> Result<PathBuf> {
    if let Some(named) = std::env::var_os("ARP4_OCR_DIR") {
        return Ok(PathBuf::from(named));
    }
    let executable = std::env::current_exe().context("the executable's path")?;
    Ok(executable
        .parent()
        .context("the executable's folder")?
        .join(FOLDER))
}

/// The models, loaded on first use; the reason they are not at hand where
/// they are not.
fn engine() -> &'static Result<Mutex<Engine>, String> {
    static ENGINE: OnceLock<Result<Mutex<Engine>, String>> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let load = || -> Result<Engine> {
            let folder = folder()?;
            let file = |name: &str| -> Result<PathBuf> {
                let path = folder.join(name);
                ensure!(path.is_file(), "{} is missing", path.display());
                Ok(path)
            };
            let detector = Model::of(&file(DETECTOR)?, READY[0])?;
            let reader = Model::of(&file(READER)?, READY[1])?;
            // The letters the reader writes are kept in the model: nothing
            // first, then its own, then a space.
            let written = reader
                .proto
                .metadata_props
                .iter()
                .find(|kept| kept.key == "character")
                .context("the reading model names no letters")?;
            let mut letters = vec![String::new()];
            letters.extend(written.value.split('\n').map(str::to_owned));
            letters.push(" ".to_owned());
            Ok(Engine {
                detector,
                reader,
                letters,
            })
        };
        load().map(Mutex::new).map_err(|error| format!("{error:#}"))
    })
}

/// A part of a picture of opaque BGRA pixels resized, as the planes of a
/// tensor: each value `(v / 255 - 0.5) / 0.5`.
fn planes(width: usize, pixels: &[u8], [x0, y0, x1, y1]: [usize; 4], to: [usize; 2]) -> Vec<f32> {
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    let mut out = vec![0f32; 3 * to[0] * to[1]];
    for y in 0..to[1] {
        let fy = ((y as f32 + 0.5) * h / to[1] as f32 - 0.5).clamp(0.0, h - 1.0);
        let (ya, yb, ty) = (fy as usize, (fy as usize + 1).min(y1 - y0 - 1), fy.fract());
        for x in 0..to[0] {
            let fx = ((x as f32 + 0.5) * w / to[0] as f32 - 0.5).clamp(0.0, w - 1.0);
            let (xa, xb, tx) = (fx as usize, (fx as usize + 1).min(x1 - x0 - 1), fx.fract());
            for c in 0..3 {
                let at =
                    |x: usize, y: usize| f32::from(pixels[((y0 + y) * width + x0 + x) * 4 + c]);
                let top = at(xa, ya) * (1.0 - tx) + at(xb, ya) * tx;
                let foot = at(xa, yb) * (1.0 - tx) + at(xb, yb) * tx;
                out[c * to[0] * to[1] + y * to[0] + x] =
                    ((top * (1.0 - ty) + foot * ty) / 255.0 - 0.5) / 0.5;
            }
        }
    }
    out
}

impl Engine {
    /// The boxes of the lines of text in a picture (`[x0, y0, x1, y1]`),
    /// from the top down.
    fn lines(&mut self, width: usize, height: usize, pixels: &[u8]) -> Result<Vec<[usize; 4]>> {
        let (short, long) = (width.min(height) as f32, width.max(height) as f32);
        let ratio = (SIDES[0] / short).max(1.0).min(SIDES[1] / long);
        let to = [width, height]
            .map(|side| (((side as f32 * ratio) / STEP).round() * STEP).max(STEP) as usize);
        let map = self
            .detector
            .run(to, planes(width, pixels, [0, 0, width, height], to))?;
        let (w, h) = (to[0], to[1]);
        ensure!(
            map.len() >= w * h,
            "the detector gave another picture than it took"
        );
        // The pixels of text, grown by one, in lots that touch.
        let on = |x: usize, y: usize| map[y * w + x] > TEXT[0];
        let mut grown = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                grown[y * w + x] = on(x, y)
                    || (x > 0 && on(x - 1, y))
                    || (y > 0 && on(x, y - 1))
                    || (x > 0 && y > 0 && on(x - 1, y - 1));
            }
        }
        let mut seen = vec![false; w * h];
        let mut found = vec![];
        let mut next = vec![];
        for start in 0..w * h {
            if !grown[start] || seen[start] {
                continue;
            }
            let (mut b, mut sum, mut count) = ([usize::MAX, usize::MAX, 0, 0], 0.0, 0usize);
            seen[start] = true;
            next.push(start);
            while let Some(i) = next.pop() {
                let (x, y) = (i % w, i / w);
                b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
                sum += map[i];
                count += 1;
                for (nx, ny) in [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ] {
                    if nx < w && ny < h && grown[ny * w + nx] && !seen[ny * w + nx] {
                        seen[ny * w + nx] = true;
                        next.push(ny * w + nx);
                    }
                }
            }
            let (wide, high) = ((b[2] - b[0] + 1) as f32, (b[3] - b[1] + 1) as f32);
            if sum / (count as f32) < TEXT[1] || wide.min(high) < 3.0 {
                continue;
            }
            let grow = wide * high * GROWN / (2.0 * (wide + high));
            let back =
                |n: f32, scale: f32, most: usize| ((n / scale).round().max(0.0) as usize).min(most);
            let (sx, sy) = (w as f32 / width as f32, h as f32 / height as f32);
            found.push([
                back(b[0] as f32 - grow, sx, width),
                back(b[1] as f32 - grow, sy, height),
                back(b[2] as f32 + 1.0 + grow, sx, width),
                back(b[3] as f32 + 1.0 + grow, sy, height),
            ]);
        }
        found.retain(|b| b[2] > b[0] + 2 && b[3] > b[1] + 2);
        found.sort_by_key(|b| (b[1], b[0]));
        Ok(found)
    }

    /// The letters of the line of text in the box `b` of a picture, each
    /// with where it starts and ends along the line; none where the reader
    /// is not sure of them.
    fn letters(
        &mut self,
        width: usize,
        pixels: &[u8],
        b: [usize; 4],
    ) -> Result<Vec<(String, f64, f64)>> {
        let (w, h) = (b[2] - b[0], b[3] - b[1]);
        let wide = ((HIGH as f32 * w as f32 / h as f32).ceil() as usize).clamp(16, WIDEST);
        // As wide as the next step, the rest of it nothing: the reader is
        // made ready for few widths.
        let padded = wide.div_ceil(WIDTHS) * WIDTHS;
        let shown = planes(width, pixels, b, [wide, HIGH]);
        let mut input = vec![0f32; 3 * HIGH * padded];
        for plane in 0..3 {
            for row in 0..HIGH {
                input[(plane * HIGH + row) * padded..][..wide]
                    .copy_from_slice(&shown[(plane * HIGH + row) * wide..][..wide]);
            }
        }
        let values = self.reader.run([padded, HIGH], input)?;
        let classes = self.letters.len();
        let all = values.len() / classes;
        // The steps the line itself takes, not what it was widened by.
        let steps = (all * wide).div_ceil(padded).min(all);
        ensure!(
            all > 0 && values.len() == all * classes,
            "the reader tells other letters than it names"
        );
        // At each step along the line the reader tells a letter or none;
        // a letter told at steps one after the other is one letter.
        let at = |step: usize| b[0] as f64 + step as f64 / steps as f64 * w as f64;
        let mut found: Vec<(String, f64, f64)> = vec![];
        let (mut last, mut sure) = (0, 0.0);
        for step in 0..steps {
            let row = &values[step * classes..(step + 1) * classes];
            let (class, most) = row.iter().enumerate().fold((0, f32::MIN), |best, (i, v)| {
                if *v > best.1 { (i, *v) } else { best }
            });
            if class != 0 && class != last {
                found.push((self.letters[class].clone(), at(step), at(step + 1)));
                sure += most;
            } else if class != 0
                && let Some(letter) = found.last_mut()
            {
                letter.2 = at(step + 1);
            }
            last = class;
        }
        if found.is_empty() || sure / (found.len() as f32) < SURE {
            return Ok(vec![]);
        }
        Ok(found)
    }
}

/// Gives each letter the stretch of the line it is written on. The reader
/// tells a letter at a step or two inside it, so the letters as told are
/// slivers, and the last of a line ends about its middle: a word the engine
/// of Windows read there would stand outside the line, and stay beside the
/// reading that takes the line's place. A letter reaches to the next one,
/// or as far as the letters of the line stand apart where the next is
/// farther (after a space) or there is none, and no farther than `end`. A
/// letter by itself is as wide as the line is `high`: what the detector
/// boxes about a mark of the picture it takes for a letter is wider.
fn spread(letters: &mut [(String, f64, f64)], end: f64, high: f64) {
    let mut apart: Vec<f64> = letters
        .windows(2)
        .map(|pair| pair[1].1 - pair[0].1)
        .collect();
    apart.sort_by(f64::total_cmp);
    let pitch = apart.get(apart.len() / 2).copied();
    for i in 0..letters.len() {
        let from = letters[i].1;
        let next = letters.get(i + 1).map(|letter| letter.1);
        let to = match (next, pitch) {
            (Some(next), Some(pitch)) if next - from <= 1.6 * pitch => next,
            (_, Some(pitch)) => (from + pitch).min(end),
            (_, None) => (from + high).min(end),
        };
        letters[i].2 = letters[i].2.max(to);
    }
}

/// Whether a letter is written without spaces, a word by itself as the
/// engine of Windows gives Japanese.
fn alone(letter: &str) -> bool {
    letter
        .chars()
        .next()
        .is_some_and(crate::document_source::page_layout::unspaced)
}

/// The words of a line from its letters: a letter written without spaces
/// is a word, others are words between spaces. Each stands as high as the
/// line, from `top` to `foot`.
fn words(letters: Vec<(String, f64, f64)>, top: f64, foot: f64) -> Vec<(String, [f64; 4])> {
    let mut found: Vec<(String, [f64; 4])> = vec![];
    let mut open = false;
    for (letter, from, to) in letters {
        if letter.trim().is_empty() {
            open = false;
            continue;
        }
        let joins = open && !alone(&letter);
        match found.last_mut() {
            Some((word, rect)) if joins => {
                word.push_str(&letter);
                rect[2] = to - rect[0];
            }
            _ => found.push((letter.clone(), [from, top, to - from, foot - top])),
        }
        open = !alone(&letter);
    }
    found
}

/// The words the models read in a picture of opaque BGRA pixels, a line of
/// text a line, each word where it stands in the picture.
pub(super) fn read(width: usize, height: usize, pixels: &[u8]) -> Result<Lines> {
    ensure!(
        width >= 8 && height >= 8 && pixels.len() >= width * height * 4,
        "the picture is too small to read"
    );
    let engine = engine().as_ref().map_err(|error| anyhow!("{error}"))?;
    let mut engine = engine
        .lock()
        .map_err(|_| anyhow!("the models failed on another picture"))?;
    let mut lines = vec![];
    for b in engine.lines(width, height, pixels)? {
        let mut letters = engine.letters(width, pixels, b)?;
        // The box the detector gives is grown past the letters: a tenth
        // of it above and below is no letter, nor at its ends.
        let margin = 0.1 * (b[3] - b[1]) as f64;
        spread(
            &mut letters,
            b[2] as f64 - margin,
            (b[3] - b[1]) as f64 - 2.0 * margin,
        );
        let line = words(letters, b[1] as f64 + margin, b[3] as f64 - margin);
        if !line.is_empty() {
            lines.push(line);
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::{planes, spread, words};

    #[test]
    fn letters_are_words_as_they_are_written() {
        let letter = |text: &str, from: f64| (text.to_owned(), from, from + 10.0);
        let line = words(
            vec![
                letter("受", 0.0),
                letter("注", 10.0),
                letter("D", 20.0),
                letter("B", 30.0),
                letter(" ", 40.0),
                letter("v", 50.0),
                letter("2", 60.0),
                letter("版", 70.0),
            ],
            5.0,
            25.0,
        );
        let texts: Vec<&str> = line.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(texts, ["受", "注", "DB", "v2", "版"]);
        assert_eq!(line[2].1, [20.0, 5.0, 20.0, 20.0]);
        assert_eq!(line[4].1, [70.0, 5.0, 10.0, 20.0]);
    }

    #[test]
    fn letters_told_as_slivers_stand_as_wide_as_they_are_written() {
        let letter = |text: &str, from: f64| (text.to_owned(), from, from + 5.0);
        // Letters 20 apart, a space before the last word, the line ending at 150.
        let mut line = vec![
            letter("在", 10.0),
            letter("庫", 30.0),
            letter("確", 50.0),
            letter("認", 70.0),
            letter("済", 120.0),
        ];
        spread(&mut line, 150.0, 20.0);
        let ends: Vec<f64> = line.iter().map(|(_, _, to)| *to).collect();
        // Each to the next; before the gap and at the end as far as the
        // letters stand apart.
        assert_eq!(ends, [30.0, 50.0, 70.0, 90.0, 140.0]);
        // No farther than the line, and a letter by itself to its end.
        let mut short = vec![letter("可", 10.0), letter("否", 30.0)];
        spread(&mut short, 42.0, 20.0);
        assert_eq!(short[1].2, 42.0);
        // A letter by itself as wide as the line is high, within the line.
        let mut one = vec![letter("可", 10.0)];
        spread(&mut one, 60.0, 20.0);
        assert_eq!(one[0].2, 30.0);
        let mut one = vec![letter("可", 10.0)];
        spread(&mut one, 22.0, 20.0);
        assert_eq!(one[0].2, 22.0);
    }

    #[test]
    fn a_part_is_resized_to_planes_of_values_about_nothing() {
        // Two pixels, black and white, twice as wide: blue, green, red.
        let pixels = [0, 0, 0, 255, 255, 255, 255, 255];
        let given = planes(2, &pixels, [0, 0, 2, 1], [4, 1]);
        assert_eq!(given.len(), 12);
        assert_eq!(given[0], -1.0);
        assert_eq!(given[3], 1.0);
        assert!(given[1] < given[2]);
    }
}
