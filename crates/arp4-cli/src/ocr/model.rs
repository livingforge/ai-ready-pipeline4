//! Reading the text of a picture with the PP-OCRv6 models: one finds the
//! lines of text, the other reads each line and tells where along it each
//! letter stands. The models are two files kept beside the executable
//! (`third-party/ppocr` in the source); where they are missing there is no
//! such reading.
//!
//! They are run here, by code of this program alone (`tract`): no library
//! is loaded to run them, and nothing is reported to anyone.
use super::{Lines, kept::Kept};
use anyhow::{Context, Result, anyhow, ensure};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};
use tract_linalg::multithread::{Executor, multithread_tract_scope};
use tract_onnx::prelude::{
    Datum, Framework, InferenceFact, InferenceModelExt, IntoRunnable, Tensor, ToDim,
    TypedRunnableModel, tvec,
};

/// The folder of the models beside the executable.
const FOLDER: &str = "ocr";
/// The files in it.
const DETECTOR: &str = "PP-OCRv6_small_det.onnx";
const READER: &str = "PP-OCRv6_small_rec.onnx";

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
/// width is rounded up by.
const HIGH: usize = 48;
const WIDEST: usize = 3200;
const WIDTHS: usize = 32;
/// How sure the reader is of a line's letters, at least.
const SURE: f32 = 0.5;
/// How sure it is of a line of one letter: it reads the head of an arrow,
/// a box to tick or the mark of a list as a letter (V, A, K, 中), less sure
/// of it than of a letter written, of which it is all but certain. A digit
/// and a letter a sign is read as (O, x) stay as lines of more letters do:
/// the scale of a chart begins at a faint 0, and a sign is told by its
/// shape ([`super::signs`]).
const ALONE: f32 = 0.9;
/// How many times as long as it is high a line the detector finds is, at
/// least, to tell which way the lines of a picture run.
const LONG: usize = 3;
/// How many such lines tell that a picture lies on its side or stands on
/// its head, how many of them are read both ways, and how many letters the
/// reader is sure of the way it is turned to, at least.
const TURN_LINES: [usize; 2] = [3, 8];
const TURN_LETTERS: usize = 12;
/// How many times as long as high the lines read for it are, about.
const TURN_LENGTH: usize = 8;
/// The most sizes of picture the detector is kept ready for.
const READY: usize = 4;
/// The most lines read at once, and the most threads the detector shares
/// one picture out among: beyond them a page is read little sooner.
const LINES: usize = 8;
const PARTS: usize = 4;
/// How many kanji that Japanese does not write a picture holds at least,
/// and what share of its kanji, to be read as it is: a picture of Chinese.
const FOREIGN: (usize, f64) = (3, 0.15);

/// The sizes of picture a model is made ready for.
#[derive(Clone, Copy)]
enum Sizes {
    /// Each size it is shown by itself, at most this many kept: a model
    /// whose layers do not fit one another at a size not yet known.
    Each(usize),
    /// Every width at once, of pictures this high. A model made ready
    /// holds its weights anew, so one for each width of line a process
    /// meets would be some gigabytes of them.
    Wide(usize),
}

/// A model as its file gives it, and ready to run for the sizes of picture
/// it has been shown.
struct Model {
    proto: tract_onnx::pb::ModelProto,
    ready: Mutex<BTreeMap<[usize; 2], Arc<TypedRunnableModel>>>,
    sizes: Sizes,
}

impl Model {
    fn of(path: &PathBuf, sizes: Sizes) -> Result<Self> {
        let proto = tract_onnx::onnx()
            .proto_model_for_path(path)
            .map_err(|error| anyhow!("{} could not be read: {error:#}", path.display()))?;
        Ok(Self {
            proto,
            ready: Mutex::default(),
            sizes,
        })
    }

    /// What the model makes of a picture `to[0]` wide and `to[1]` high,
    /// given as its planes.
    fn run(&self, to: [usize; 2], planes: Vec<f32>) -> Result<Vec<f32>> {
        let input = Tensor::from_shape(&[1, 3, to[1], to[0]], &planes)
            .map_err(|error| anyhow!("{error:#}"))?;
        let given = self
            .ready_for(to)?
            .run(tvec!(input.into()))
            .map_err(|error| anyhow!("the model failed: {error:#}"))?;
        let values = given[0]
            .to_plain_array_view::<f32>()
            .map_err(|error| anyhow!("{error:#}"))?;
        Ok(values.iter().copied().collect())
    }

    /// The model ready for a picture `to[0]` wide and `to[1]` high. It is
    /// made ready once: who needs the same meanwhile waits for it.
    fn ready_for(&self, to: [usize; 2]) -> Result<Arc<TypedRunnableModel>> {
        // What is made ready: the size itself, or every width of its height.
        let made = match self.sizes {
            Sizes::Each(_) => to,
            Sizes::Wide(high) => {
                ensure!(to[1] == high, "the model reads pictures {high} high");
                [0, high]
            }
        };
        let mut kept = self.ready.lock().unwrap_or_else(PoisonError::into_inner);
        if !kept.contains_key(&made) {
            if let Sizes::Each(most) = self.sizes
                && kept.len() >= most
            {
                kept.clear();
            }
            // The sizes the file notes for what the model gives are those
            // of no picture in particular: they are left out.
            let ready = tract_onnx::onnx()
                .with_ignore_output_shapes(true)
                .with_ignore_value_info(true)
                .model_for_proto_model(&self.proto)
                .and_then(|model| {
                    let wide = match self.sizes {
                        Sizes::Each(_) => to[0].to_dim(),
                        Sizes::Wide(_) => model.symbols.sym("W").to_dim(),
                    };
                    model.with_input_fact(
                        0,
                        InferenceFact::dt_shape(
                            f32::datum_type(),
                            tvec!(1.to_dim(), 3.to_dim(), to[1].to_dim(), wide),
                        ),
                    )
                })
                .and_then(|model| model.into_optimized())
                .and_then(|model| model.into_runnable())
                .map_err(|error| anyhow!("the model could not be made ready: {error:#}"))?;
            kept.insert(made, ready);
        }
        Ok(kept[&made].clone())
    }
}

struct Engine {
    detector: Model,
    reader: Model,
    /// The letter of each class the reader tells: none for the first.
    letters: Vec<String>,
    /// How much each class counts in a picture of Japanese ([`japanese`]),
    /// and the letter it is there.
    japanese: Vec<f32>,
    written: Vec<String>,
    /// The threads the lines are read on, a line a thread, for every picture
    /// of the process.
    threads: rayon::ThreadPool,
    /// The threads the detector shares one picture out among. They are not
    /// those of the lines: each layer of the model would wait for the lines
    /// being read to end.
    shared: Mutex<Executor>,
}

/// A line as the reader tells it: its letters as they are, and as they are
/// where the picture is Japanese. Each letter with where it starts and ends
/// along the line.
type Told = [Vec<(String, f64, f64)>; 2];

fn kanji(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

fn kana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヺ')
}

/// Whether a letter by itself is taken as surely as the letters of a longer
/// line are ([`ALONE`]): a digit, or what a circle or a cross is read as.
fn kept_alone(letter: &str) -> bool {
    letter.chars().all(|c| c.is_numeric())
        || ["○", "×"]
            .iter()
            .any(|sign| super::signs::read_as(sign).contains(letter))
}

/// Whether a kanji is one no Japanese character set holds (JIS X 0208 with
/// the additions of Windows).
fn foreign(c: char) -> bool {
    let mut written = [0u8; 4];
    let (written, _, unknown) = encoding_rs::SHIFT_JIS.encode(c.encode_utf8(&mut written));
    kanji(c) && (unknown || written.len() != 2)
}

/// The letter a class of the reader is in a picture of Japanese, and how
/// much it counts there. The reader was taught Chinese as well and tells the
/// Chinese form of a kanji for the Japanese one that looks like it (单 for
/// 単, 內 for 内, 额 for 額): such a form is the Japanese kanji it stands
/// for, and an old form the form written today ([`super::forms`]). A kanji
/// no Japanese character set holds that stands for no one Japanese kanji
/// counts nothing, so the next letter the reader is sure of is taken.
fn japanese(letter: &str) -> (String, f32) {
    let mut letters = letter.chars();
    let (Some(c), None) = (letters.next(), letters.next()) else {
        return (letter.to_owned(), 1.0);
    };
    let c = super::forms::japanese(c);
    (c.to_string(), if foreign(c) { 0.0 } else { 1.0 })
}

/// Which of the two tellings of a picture's lines is its reading: the one
/// for Japanese, unless the picture is Chinese — it holds no kana, and
/// kanji Japanese does not write are a share of its kanji.
fn reading(lines: &[Told]) -> usize {
    let letters = || {
        lines
            .iter()
            .flat_map(|line| &line[0])
            .flat_map(|(letter, ..)| letter.chars())
    };
    if letters().any(kana) {
        return 1;
    }
    let all = letters().filter(|c| kanji(*c)).count();
    let foreign = letters().filter(|c| foreign(*c)).count();
    usize::from(!(foreign >= FOREIGN.0 && foreign as f64 >= FOREIGN.1 * all as f64))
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

/// What names the models, for what they read to be kept by: none where one
/// is missing. The models are loaded once, and so is this.
fn named() -> Option<&'static str> {
    static STAMP: OnceLock<Option<String>> = OnceLock::new();
    STAMP
        .get_or_init(|| {
            let folder = folder().ok()?;
            super::kept::stamp(&[folder.join(DETECTOR), folder.join(READER)])
        })
        .as_deref()
}

/// The models, loaded on first use; the reason they are not at hand where
/// they are not.
fn engine() -> Result<&'static Engine> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    let loaded = ENGINE.get_or_init(|| {
        let load = || -> Result<Engine> {
            let folder = folder()?;
            let file = |name: &str| -> Result<PathBuf> {
                let path = folder.join(name);
                ensure!(path.is_file(), "{} is missing", path.display());
                Ok(path)
            };
            let detector = Model::of(&file(DETECTOR)?, Sizes::Each(READY))?;
            let reader = Model::of(&file(READER)?, Sizes::Wide(HIGH))?;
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
            let (written, japanese) = letters.iter().map(|letter| japanese(letter)).unzip();
            Ok(Engine {
                detector,
                reader,
                letters,
                japanese,
                written,
                threads: rayon::ThreadPoolBuilder::new()
                    .num_threads(threads(LINES))
                    .thread_name(|n| format!("ocr-line-{n}"))
                    .build()?,
                shared: Mutex::new(Executor::multithread_with_name(
                    threads(PARTS),
                    "ocr-picture",
                )),
            })
        };
        load().map_err(|error| format!("{error:#}"))
    });
    loaded.as_ref().map_err(|error| anyhow!("{error}"))
}

/// Makes the models ready on a thread of their own, once a process, while
/// the engine of Windows reads the first picture they are to read: they are
/// not waited for until then. The detector is made ready for a picture of
/// `size`, where that is known. Where the models are not at hand nothing is
/// done, and the picture tells why when it is read.
pub(super) fn ahead(size: Option<(u32, u32)>) {
    static BEGUN: std::sync::Once = std::sync::Once::new();
    BEGUN.call_once(|| {
        // One that cannot be started leaves them to the first picture.
        let _ = std::thread::Builder::new()
            .name("ocr-ahead".into())
            .spawn(move || {
                let Ok(engine) = engine() else {
                    return;
                };
                std::thread::scope(|scope| {
                    if let Some((width, height)) = size {
                        let to = shown_at(width as usize, height as usize);
                        scope.spawn(move || engine.detector.ready_for(to).is_ok());
                    }
                    let _ = engine.reader.ready_for([WIDTHS, HIGH]);
                });
            });
    });
}

/// The width and height a picture is shown the detector at.
fn shown_at(width: usize, height: usize) -> [usize; 2] {
    let (short, long) = (width.min(height) as f32, width.max(height) as f32);
    let ratio = (SIDES[0] / short).max(1.0).min(SIDES[1] / long);
    [width, height].map(|side| (((side as f32 * ratio) / STEP).round() * STEP).max(STEP) as usize)
}

/// How many threads the models run on, `most` at most: half of what the
/// processors run at once, as two on one processor take each other's time.
fn threads(most: usize) -> usize {
    let all = std::thread::available_parallelism().map_or(1, usize::from);
    (all / 2).clamp(1, most)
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
    /// from the top down. A picture looked at while no other is, is shared
    /// out among threads; one beside it is looked at on this thread alone.
    /// What is found is the same: the model's sums are split between rows,
    /// never within one.
    fn lines(&self, width: usize, height: usize, pixels: &[u8]) -> Result<Vec<[usize; 4]>> {
        let to = shown_at(width, height);
        let shown = planes(width, pixels, [0, 0, width, height], to);
        let shared = self.shared.try_lock();
        let threads = shared
            .as_ref()
            .map_or(Executor::SingleThread, |threads| (**threads).clone());
        let map = multithread_tract_scope(threads, || self.detector.run(to, shown))?;
        drop(shared);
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

    /// What `read` gives of each of the lines in `boxes`, in their order:
    /// each line on a thread of its own, the longest first, so that no
    /// thread is left with one when the others are done.
    fn together<T: Send>(
        &self,
        boxes: &[[usize; 4]],
        read: impl Fn(&[usize; 4]) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        let mut order: Vec<usize> = (0..boxes.len()).collect();
        let long = |b: &[usize; 4]| (b[2] - b[0]).max(b[3] - b[1]) / (b[2] - b[0]).min(b[3] - b[1]);
        order.sort_by_key(|&i| std::cmp::Reverse(long(&boxes[i])));
        let mut told = self.threads.install(|| {
            // Given out one by one in their order, not in halves.
            order
                .into_iter()
                .par_bridge()
                .map(|i| Ok((i, read(&boxes[i])?)))
                .collect::<Result<Vec<_>>>()
        })?;
        told.sort_unstable_by_key(|(i, _)| *i);
        Ok(told.into_iter().map(|(_, line)| line).collect())
    }

    /// The letters of the line of text in the box `b` of a picture, each
    /// with where it starts and ends along the line; none where the reader
    /// is not sure of them. Told both ways: as they are, and as the letters
    /// of Japanese.
    fn letters(&self, width: usize, pixels: &[u8], b: [usize; 4]) -> Result<Told> {
        let (w, h) = (b[2] - b[0], b[3] - b[1]);
        let wide = ((HIGH as f32 * w as f32 / h as f32).ceil() as usize).clamp(16, WIDEST);
        // As wide as the next step, the rest of it nothing.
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
        let told = |counts: Option<&[f32]>| {
            // The letters as the reader names them, or as Japanese writes
            // them: there two classes may be one letter.
            let names = if counts.is_some() {
                &self.written
            } else {
                &self.letters
            };
            let mut found: Vec<(String, f64, f64)> = vec![];
            let (mut last, mut sure) = (0, 0.0);
            for step in 0..steps {
                let row = &values[step * classes..(step + 1) * classes];
                let most = |from: usize, counts: Option<&[f32]>| {
                    let told = row.iter().enumerate().skip(from);
                    told.fold((0, f32::MIN), |best, (i, v)| {
                        let v = counts.map_or(*v, |counts| *v * counts[i]);
                        if v > best.1 { (i, v) } else { best }
                    })
                    .0
                };
                // Where the reader tells a letter, the letter of Japanese
                // it is most sure of is taken, not no letter in its place.
                let class = match most(0, None) {
                    0 => 0,
                    _ if counts.is_some() => most(1, counts),
                    class => class,
                };
                if class != 0 && names[class] != names[last] {
                    found.push((names[class].clone(), at(step), at(step + 1)));
                    sure += row[class];
                } else if class != 0
                    && let Some(letter) = found.last_mut()
                {
                    letter.2 = at(step + 1);
                }
                last = class;
            }
            let least = match found.as_slice() {
                [(letter, ..)] if !kept_alone(letter) => ALONE,
                _ => SURE,
            };
            if found.is_empty() || sure / (found.len() as f32) < least {
                found.clear();
            }
            found
        };
        Ok([told(None), told(Some(&self.japanese))])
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
/// boxes about a mark of the picture it takes for a letter is wider. The
/// first of a line begins half as far before where it is told, and no
/// farther back than `start`, which may lie on a box to tick the detector
/// took into the line: the PP-OCRv6 reader tells a letter about its middle,
/// and the first letter the engine of Windows read would stand before the
/// line as its last would after it.
fn spread(letters: &mut [(String, f64, f64)], start: f64, end: f64, high: f64) {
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
    if let Some(first) = letters.first_mut() {
        let before = pitch.unwrap_or(high) / 2.0;
        first.1 = first.1.min((first.1 - before).max(start));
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

/// A picture of `width` by `height` opaque BGRA pixels turned `quarters`
/// quarter turns clockwise: its width, its height and its pixels.
pub(super) fn turned(
    width: usize,
    height: usize,
    pixels: &[u8],
    quarters: usize,
) -> (usize, usize, Vec<u8>) {
    let (to_width, to_height) = match quarters % 2 {
        0 => (width, height),
        _ => (height, width),
    };
    let mut out = vec![0u8; to_width * to_height * 4];
    for y in 0..to_height {
        for x in 0..to_width {
            // Where the pixel stands in the picture as it was given.
            let (from_x, from_y) = match quarters % 4 {
                1 => (y, height - 1 - x),
                2 => (width - 1 - x, height - 1 - y),
                3 => (width - 1 - y, x),
                _ => (x, y),
            };
            let (to, from) = ((y * to_width + x) * 4, (from_y * width + from_x) * 4);
            out[to..to + 4].copy_from_slice(&pixels[from..from + 4]);
        }
    }
    (to_width, to_height, out)
}

/// The boxes of the lines of text found in a picture.
pub(super) type Boxes = Vec<[usize; 4]>;

/// How many quarter turns clockwise stand a picture of opaque BGRA pixels
/// upright, and the boxes of its lines as it is given: 0 for a picture that
/// is upright, or of which the models cannot tell. A page scanned on its side
/// shows its lines of text as tall as lines are long; some of them are read
/// turned both ways, and the picture is turned the way the reader is sure of
/// far more letters. Lines that lie level are read as they are and stood on
/// their heads alike. A text written downwards, whose lines are tall too,
/// reads neither way turned and stays as it is.
pub(super) fn quarters(
    kept: &Kept,
    width: usize,
    height: usize,
    pixels: &[u8],
) -> Result<(usize, Boxes)> {
    let by = || Some(format!("quarters\n{}", named()?));
    kept.or_read(by, (width, height, pixels), || look(width, height, pixels))
}

/// [`quarters`], of a picture not looked at before.
fn look(width: usize, height: usize, pixels: &[u8]) -> Result<(usize, Boxes)> {
    ensure!(
        width >= 8 && height >= 8 && pixels.len() >= width * height * 4,
        "the picture is too small to read"
    );
    let engine = engine()?;
    let boxes = engine.lines(width, height, pixels)?;
    let sides = |b: &[usize; 4]| (b[2] - b[0], b[3] - b[1]);
    let (mut level, mut upended): (Boxes, Boxes) = (vec![], vec![]);
    for &b in &boxes {
        let (wide, high) = sides(&b);
        if wide >= LONG * high {
            level.push(b);
        } else if high >= LONG * wide {
            upended.push(b);
        }
    }
    let lying = upended.len() >= TURN_LINES[0] && upended.len() > 2 * level.len();
    let (mut lines, ways) = if lying {
        (upended, [1, 3])
    } else {
        (level, [0, 2])
    };
    if lines.len() < TURN_LINES[0] {
        return Ok((0, boxes));
    }
    // Lines of some letters, not the longest: a line across a page takes
    // the reader as long as many short ones.
    lines.sort_by_key(|b| {
        let (wide, high) = sides(b);
        (wide.max(high) / wide.min(high).max(1)).abs_diff(TURN_LENGTH)
    });
    lines.truncate(TURN_LINES[1]);
    let told = engine.together(&lines, |b| {
        let (wide, high) = sides(b);
        let mut line = Vec::with_capacity(wide * high * 4);
        for y in b[1]..b[3] {
            line.extend_from_slice(&pixels[(y * width + b[0]) * 4..(y * width + b[2]) * 4]);
        }
        let mut sure = [0usize; 2];
        for (way, sure) in ways.into_iter().zip(&mut sure) {
            let (w, h, turned) = turned(wide, high, &line, way);
            let told = engine.letters(w, &turned, [0, 0, w, h])?;
            *sure = told.iter().map(Vec::len).max().unwrap_or(0);
        }
        Ok(sure)
    })?;
    let sure = told
        .iter()
        .fold([0, 0], |all, line| [all[0] + line[0], all[1] + line[1]]);
    // As it stands (a level picture), or turned a quarter one way; and
    // turned the other way.
    let turn = if lying && sure[0] >= sure[1] {
        (sure[0], sure[1], ways[0])
    } else {
        (sure[1], sure[0], ways[1])
    };
    let (best, other, way) = turn;
    let quarters = if way != 0 && best >= TURN_LETTERS && best >= 2 * other.max(1) {
        way
    } else {
        0
    };
    Ok((quarters, boxes))
}

/// The words the models read in a picture of opaque BGRA pixels, a line of
/// text a line, each word where it stands in the picture. The `boxes` of
/// its lines are looked for where they are not at hand ([`quarters`]).
pub(super) fn read(
    kept: &Kept,
    width: usize,
    height: usize,
    pixels: &[u8],
    boxes: Option<Boxes>,
) -> Result<Lines> {
    let by = || Some(format!("words\n{}\n{boxes:?}", named()?));
    let (lines, _) = kept.or_read_words(by, (width, height, pixels), || {
        anyhow::Ok((read_words(width, height, pixels, boxes.clone())?, 0.0))
    })?;
    Ok(lines)
}

/// [`read`], of a picture not read before.
fn read_words(width: usize, height: usize, pixels: &[u8], boxes: Option<Boxes>) -> Result<Lines> {
    ensure!(
        width >= 8 && height >= 8 && pixels.len() >= width * height * 4,
        "the picture is too small to read"
    );
    let engine = engine()?;
    let boxes = match boxes {
        Some(boxes) => boxes,
        None => engine.lines(width, height, pixels)?,
    };
    let told = engine.together(&boxes, |b| engine.letters(width, pixels, *b))?;
    let which = reading(&told);
    let mut lines = vec![];
    for (b, mut told) in boxes.into_iter().zip(told) {
        let mut letters = std::mem::take(&mut told[which]);
        // The box the detector gives is grown past the letters: a tenth
        // of it above and below is no letter, nor at its ends.
        let margin = 0.1 * (b[3] - b[1]) as f64;
        spread(
            &mut letters,
            b[0] as f64 + margin,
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
    use super::{japanese, kept_alone, planes, reading, spread, words};

    #[test]
    fn a_letter_of_the_reader_is_the_letter_japanese_writes() {
        // The Chinese forms of 単, 内, 額 and 説, and old forms.
        for (told, written) in [
            ("单", "単"),
            ("內", "内"),
            ("额", "額"),
            ("说", "説"),
            ("惠", "恵"),
            ("單", "単"),
        ] {
            assert_eq!(japanese(told), (written.to_owned(), 1.0), "{told}");
        }
        // A foreign form that stands for several kanji counts nothing.
        assert_eq!(japanese("发"), ("发".to_owned(), 0.0));
        // Japanese kanji and letters that are no kanji, as they are.
        for letter in ["単", "恵", "机", "カ", "A", "①", "✓", "…", "", "ab"] {
            assert_eq!(japanese(letter), (letter.to_owned(), 1.0), "{letter}");
        }
    }

    #[test]
    fn digits_and_what_signs_are_read_as_are_taken_alone_as_other_lines_are() {
        for letter in ["0", "7", "９", "O", "x", "×", "○"] {
            assert!(kept_alone(letter), "{letter}");
        }
        for letter in ["V", "A", "K", "中", "区", "√", "あ"] {
            assert!(!kept_alone(letter), "{letter}");
        }
    }

    #[test]
    fn a_picture_is_japanese_unless_it_holds_no_kana_and_kanji_japanese_lacks() {
        let line = |text: &str| {
            let letters: Vec<_> = text.chars().map(|c| (c.to_string(), 0.0, 1.0)).collect();
            [letters.clone(), letters]
        };
        // One Chinese form in a label of kanji alone is a misreading.
        assert_eq!(reading(&[line("金额")]), 1);
        assert_eq!(reading(&[line("单价"), line("りんご")]), 1);
        // Chinese: several such kanji, a share of all, and no kana.
        assert_eq!(reading(&[line("这个说明书的内容"), line("单价金额")]), 0);
        assert_eq!(reading(&[]), 1);
    }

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
        spread(&mut line, 4.0, 150.0, 20.0);
        let ends: Vec<f64> = line.iter().map(|(_, _, to)| *to).collect();
        // Each to the next; before the gap and at the end as far as the
        // letters stand apart.
        assert_eq!(ends, [30.0, 50.0, 70.0, 90.0, 140.0]);
        // The first from where the line begins, the others as told.
        let starts: Vec<f64> = line.iter().map(|(_, from, _)| *from).collect();
        assert_eq!(starts, [4.0, 30.0, 50.0, 70.0, 120.0]);
        // No farther than the line, and a letter by itself to its end.
        let mut short = vec![letter("可", 10.0), letter("否", 30.0)];
        spread(&mut short, -40.0, 42.0, 20.0);
        assert_eq!(short[1].2, 42.0);
        // No farther back than half as far as the letters stand apart.
        assert_eq!(short[0].1, 0.0);
        // A letter by itself as wide as the line is high, within the line.
        let mut one = vec![letter("可", 10.0)];
        spread(&mut one, 0.0, 60.0, 20.0);
        assert_eq!((one[0].1, one[0].2), (0.0, 30.0));
        let mut one = vec![letter("可", 10.0)];
        spread(&mut one, 12.0, 22.0, 20.0);
        assert_eq!((one[0].1, one[0].2), (10.0, 22.0));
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
