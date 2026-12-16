//! How the words of a picture are marked: written in a colour other than
//! the rest, over a marker's colour, struck through or underlined. Read
//! from the pixels of each word's box and of the line of text it is of.
use super::{
    Word,
    raster::{Lots, Regions, apart, chroma, hex},
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// How far from what a word is written on its strokes are.
const INKED: i32 = 60;
/// How far from grey a colour words are written or marked in is.
const COLOURED: i32 = 70;
/// How far from grey a marker's colour is.
const MARKED: i32 = 40;
/// How far apart two colours of one emphasis may be.
const SAME: i32 = 48;
/// How far past its line of text, in heights of the text, a line through
/// or under words may run: one that runs further rules something.
const PAST: f64 = 0.7;
/// Words that are a line themselves: a line through one says nothing.
const DASHES: &str = "一ー―－-—–_=二三≡~〜";
/// Filled marks an engine reads as letters: the mark of a legend, a
/// bullet.
const SYMBOLS: &str = "■□●○◆◇▲△▼▽★☆◎・";

/// How a word looks.
#[derive(Clone, Copy, Default, PartialEq)]
struct Look {
    colour: Option<[u8; 3]>,
    marker: Option<[u8; 3]>,
    strike: bool,
    underline: bool,
}

impl Look {
    fn plain(&self) -> bool {
        *self == Self::default()
    }

    /// Whether two words are marked alike.
    fn like(&self, other: &Self) -> bool {
        let same = |a: Option<[u8; 3]>, b: Option<[u8; 3]>| match (a, b) {
            (Some(a), Some(b)) => apart(a, b) <= SAME,
            (None, None) => true,
            _ => false,
        };
        same(self.colour, other.colour)
            && same(self.marker, other.marker)
            && self.strike == other.strike
            && self.underline == other.underline
    }
}

/// A word as it is seen: its box in whole pixels, the colour it is
/// written on and the colour of its strokes, where it has any.
type Seen = ([i64; 4], [u8; 3], Option<[u8; 3]>);

/// The box of a word in whole pixels, within the picture:
/// `[x0, y0, x1, y1]`, the last ones not included.
fn pixels(regions: &Regions<'_>, rect: &[f64; 4]) -> [i64; 4] {
    [
        (rect[0].floor() as i64).clamp(0, regions.width as i64),
        (rect[1].floor() as i64).clamp(0, regions.height as i64),
        ((rect[0] + rect[2]).ceil() as i64).clamp(0, regions.width as i64),
        ((rect[1] + rect[3]).ceil() as i64).clamp(0, regions.height as i64),
    ]
}

/// The colour most of a box has, and the colour of what is furthest from
/// it there: what a word is written on and its strokes.
fn colours(
    regions: &Regions<'_>,
    [x0, y0, x1, y1]: [i64; 4],
    on: Option<[u8; 3]>,
) -> Option<([u8; 3], Option<[u8; 3]>)> {
    // The ground is the shade most of the box has among the colours most
    // of it is near: a picture saved with loss scatters a marker's colour
    // over several shades, while the strokes of a dense letter stay of
    // one, which then has more pixels than any shade of the marker. The
    // colours near one another are gathered by quarters of each channel,
    // and by quarters set half a quarter off as well.
    let part = |channel: u8, off: u8| u16::from(channel.saturating_add(off) >> 6);
    let quarter =
        |c: [u8; 3], off: u8| (part(c[0], off) << 4) | (part(c[1], off) << 2) | part(c[2], off);
    let mut near: [BTreeMap<u16, u32>; 2] = Default::default();
    for y in y0..y1 {
        for x in x0..x1 {
            let c = regions.colour(y as usize * regions.width + x as usize);
            for (near, off) in near.iter_mut().zip([0, 32]) {
                *near.entry(quarter(c, off)).or_default() += 1;
            }
        }
    }
    let (off, most) = near
        .iter()
        .zip([0u8, 32])
        .filter_map(|(near, off)| {
            near.iter()
                .max_by_key(|(_, count)| **count)
                .map(|(key, count)| (*count, off, *key))
        })
        .max()
        .map(|(_, off, key)| (off, key))?;
    let mut shades: BTreeMap<u16, (u32, [u32; 3])> = BTreeMap::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let c = regions.colour(y as usize * regions.width + x as usize);
            if quarter(c, off) != most {
                continue;
            }
            let key =
                (u16::from(c[0] >> 4) << 8) | (u16::from(c[1] >> 4) << 4) | u16::from(c[2] >> 4);
            let shade = shades.entry(key).or_default();
            shade.0 += 1;
            for (sum, channel) in shade.1.iter_mut().zip(c) {
                *sum += u32::from(channel);
            }
        }
    }
    let (count, sum) = shades.values().max_by_key(|shade| shade.0)?;
    // Or the colour the word is known to be written `on`.
    let ground = on.unwrap_or([0, 1, 2].map(|i| ((sum[i] + count / 2) / count) as u8));
    let mut furthest = 0;
    for y in y0..y1 {
        for x in x0..x1 {
            let c = regions.colour(y as usize * regions.width + x as usize);
            furthest = furthest.max(apart(c, ground));
        }
    }
    if furthest < INKED {
        return Some((ground, None));
    }
    // Of what is furthest, the colour most of it has: the edge of a mark
    // beside the word is far from the ground too, but little of it. The
    // colours are gathered by quarters of each channel, and by quarters
    // set half a quarter off as well: a colour that lies where two
    // quarters meet (C0 of FF) falls on both sides of it once softened.
    let gathered = |off: u8| {
        let mut inks: BTreeMap<u16, (u32, [u32; 3])> = BTreeMap::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let c = regions.colour(y as usize * regions.width + x as usize);
                if 10 * apart(c, ground) >= 9 * furthest {
                    let part = |channel: u8| u16::from(channel.saturating_add(off) >> 6);
                    let key = (part(c[0]) << 4) | (part(c[1]) << 2) | part(c[2]);
                    let ink = inks.entry(key).or_default();
                    ink.0 += 1;
                    for (sum, channel) in ink.1.iter_mut().zip(c) {
                        *sum += u32::from(channel);
                    }
                }
            }
        }
        let all: u32 = inks.values().map(|ink| ink.0).sum();
        inks.into_values()
            .max_by_key(|ink| ink.0)
            .map(|(inked, sum)| (inked, sum, all))
    };
    let (inked, sum, all) = [gathered(0)?, gathered(32)?]
        .into_iter()
        .max_by_key(|(inked, ..)| *inked)?;
    let (inked, sum) = (&inked, &sum);
    // Letters drawn with their edges softened have strokes of many
    // colours and none most of them: thin strokes are all edge, each pixel
    // part ink and part ground. Their colour is the one all of them lead
    // to from the ground, as far that way as a colour goes. The edges a
    // screen softens a colour each (red on one side of a stroke, blue on
    // the other) lead together to the ground's opposite, no colour to tell
    // of; the thin strokes of letters written in a colour lead to it.
    if 10 * inked < 6 * all || *inked < 8 {
        let mut towards = [0i64; 3];
        for y in y0..y1 {
            for x in x0..x1 {
                let c = regions.colour(y as usize * regions.width + x as usize);
                if 2 * apart(c, ground) >= INKED {
                    for i in 0..3 {
                        towards[i] += i64::from(c[i]) - i64::from(ground[i]);
                    }
                }
            }
        }
        let reach = (0..3)
            .filter(|i| towards[*i] != 0)
            .map(|i| {
                let room = if towards[i] < 0 {
                    ground[i]
                } else {
                    255 - ground[i]
                };
                f64::from(room) / towards[i].abs() as f64
            })
            .fold(f64::MAX, f64::min);
        let ink = if reach == f64::MAX {
            [if u32::from(ground[0]) + u32::from(ground[1]) + u32::from(ground[2]) > 384 {
                0
            } else {
                255
            }; 3]
        } else {
            [0, 1, 2].map(|i| {
                (f64::from(ground[i]) + towards[i] as f64 * reach)
                    .round()
                    .clamp(0.0, 255.0) as u8
            })
        };
        return Some((ground, Some(ink)));
    }
    let ink = [0, 1, 2].map(|i| ((sum[i] + inked / 2) / inked) as u8);
    Some((ground, Some(ink)))
}

/// How the words of a picture are marked: for each run of words of a line
/// of text marked alike, its text, its box and its marks. Measures are
/// given `scale` times what they are found as; `em` is the height of the
/// text.
pub(crate) fn find(
    regions: &Regions<'_>,
    lots: &Lots,
    words: &[Word],
    em: f64,
    scale: f64,
) -> Vec<Value> {
    let (width, height) = (regions.width as i64, regions.height as i64);
    // The words of each line of text from left to right, the lines from the
    // top down: those an engine reads are numbered as it comes to them,
    // and the lines another engine adds come last.
    let mut numbered: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, word) in words.iter().enumerate() {
        numbered.entry(word.line).or_default().push(i);
    }
    let mut lines: Vec<Vec<usize>> = numbered.into_values().collect();
    for line in &mut lines {
        line.sort_by(|a, b| words[*a].rect[0].total_cmp(&words[*b].rect[0]));
    }
    let middle = |line: &Vec<usize>| {
        let (top, foot) = line
            .iter()
            .map(|i| &words[*i].rect)
            .fold((f64::MAX, f64::MIN), |(top, foot), r| {
                (top.min(r[1]), foot.max(r[1] + r[3]))
            });
        (top + foot) / 2.0
    };
    lines.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    let mut seen: Vec<Option<Seen>> = words
        .iter()
        .map(|word| {
            let b = pixels(regions, &word.rect);
            if b[2] - b[0] < 2 || b[3] - b[1] < 2 {
                return None;
            }
            colours(regions, b, None).map(|(ground, ink)| (b, ground, ink))
        })
        .collect();
    // The colour most words are written in.
    let mut written: Vec<[u8; 3]> = seen.iter().flatten().filter_map(|s| s.2).collect();
    written.sort_by_key(|c| (c[0] >> 5, c[1] >> 5, c[2] >> 5));
    let usual = written
        .chunk_by(|a, b| (a[0] >> 5, a[1] >> 5, a[2] >> 5) == (b[0] >> 5, b[1] >> 5, b[2] >> 5))
        .max_by_key(|run| run.len())
        .map(|run| run[run.len() / 2]);
    // A dense letter has more pixels of its strokes than of what it is
    // written on, and seems written on the colour words are written in:
    // where a quarter of its box is of the colour the word beside it is
    // written on, it is written on that.
    for line in &lines {
        for n in 0..line.len() {
            let Some((b, ground, _)) = seen[line[n]] else {
                continue;
            };
            let beside = [n.checked_sub(1), Some(n + 1)]
                .into_iter()
                .flatten()
                .filter_map(|m| line.get(m))
                .filter_map(|i| seen[*i])
                .map(|(_, other, _)| other)
                .find(|other| {
                    let near = (b[1]..b[3])
                        .flat_map(|y| {
                            (b[0]..b[2]).map(move |x| y as usize * regions.width + x as usize)
                        })
                        .filter(|i| apart(regions.colour(*i), *other) <= SAME / 2)
                        .count() as i64;
                    usual.is_some_and(|usual| apart(ground, usual) <= SAME)
                        && apart(ground, *other) > SAME
                        && 4 * near >= (b[2] - b[0]) * (b[3] - b[1])
                });
            if let Some(other) = beside
                && let Some((ground, ink)) = colours(regions, b, Some(other))
            {
                seen[line[n]] = Some((b, ground, ink));
            }
        }
    }
    let inked = |x: i64, y: i64, ground: [u8; 3]| {
        x >= 0
            && y >= 0
            && x < width
            && y < height
            && apart(
                regions.colour(y as usize * regions.width + x as usize),
                ground,
            ) >= INKED
    };
    let mut looks: Vec<Look> = vec![Look::default(); words.len()];
    for line in &lines {
        let around = line.iter().filter_map(|i| seen[*i]).map(|s| s.0).fold(
            [i64::MAX, i64::MAX, i64::MIN, i64::MIN],
            |a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            },
        );
        let past = (PAST * em) as i64;
        for i in line {
            let Some((b, ground, ink)) = seen[*i] else {
                continue;
            };
            // A filled mark read as a letter is no word to tell of.
            if SYMBOLS.contains(words[*i].text.trim()) {
                continue;
            }
            let look = &mut looks[*i];
            let (w, h) = (b[2] - b[0], b[3] - b[1]);
            // Written in a colour other than the rest. A mark a pixel or
            // two high has no colour to tell: drawn with its edges
            // softened a colour each, it is all edge.
            if let Some(ink) = ink
                && (h as f64) >= 0.4 * em
                && chroma(ink) >= COLOURED
                && usual.is_some_and(|usual| apart(ink, usual) > SAME)
            {
                look.colour = Some(ink);
            }
            // Over a marker: a colour that ends a little above and below
            // the word, as the fill of a shape or a cell does not.
            // A speck read as a letter is on no marker: it is the colour
            // it is drawn in.
            let lettered = (w as f64) >= 0.5 * em && (h as f64) >= 0.5 * em;
            if chroma(ground) >= MARKED && ink.is_some() && lettered {
                let beyond = (0.7 * h as f64) as i64 + 1;
                let ends = |y: i64| {
                    let apart_at = |x: i64| {
                        x < 0
                            || y < 0
                            || x >= width
                            || y >= height
                            || apart(
                                regions.colour(y as usize * regions.width + x as usize),
                                ground,
                            ) >= 25
                    };
                    [b[0] + w / 4, b[0] + w / 2, b[0] + 3 * w / 4]
                        .iter()
                        .filter(|x| apart_at(**x))
                        .count()
                        >= 2
                };
                if ends(b[1] - beyond) && ends(b[3] + beyond) {
                    look.marker = Some(ground);
                }
            }
            // A line under the word: thin strokes by themselves along its
            // foot, as wide as the word. A stroke along the foot of a
            // letter is one with the letter's other strokes; a dash is
            // such strokes itself.
            if DASHES.contains(words[*i].text.trim())
                || (h as f64) < 0.5 * em
                || (w as f64) < 0.5 * em
            {
                continue;
            }
            let thin = ((0.25 * em) as usize).max(3);
            let mut under: Vec<u32> = (b[3] - (0.15 * h as f64) as i64
                ..(b[3] + (0.4 * h as f64) as i64 + 1).min(height))
                .flat_map(|y| (b[0]..b[2]).map(move |x| y as usize * regions.width + x as usize))
                .map(|i| lots.of[i])
                .filter(|lot| *lot != 0)
                .collect();
            under.sort_unstable();
            under.dedup();
            look.underline = under.iter().any(|lot| {
                let l = lots.list[*lot as usize - 1].bounds.map(|n| n as i64);
                // The foot of a letter may be strokes by themselves too (登):
                // under a word of one letter, a line runs on past it.
                let on = (0.2 * em) as i64 + 1;
                l[3] - l[1] < thin as i64
                    && (words[*i].text.chars().count() > 1
                        || l[0] <= b[0] - on
                        || l[2] >= b[2] + on)
                    && l[1] >= b[1] + h / 2
                    && l[0] <= b[0] + w / 10 + 1
                    && l[2] >= b[2] - w / 10 - 2
                    && l[0] >= around[0] - past
                    && l[2] <= around[2] + past
            });
        }
        // A line through words: a row of strokes all the way across each
        // and across the gaps between them. The strokes of letters cross
        // a letter or two the same way (kanji are full of level strokes
        // that meet those of the next): a line is one across a word of
        // several letters, or across three words and more.
        let boxes: Vec<Option<([i64; 4], [u8; 3])>> = line
            .iter()
            .map(|i| seen[*i].map(|(b, ground, _)| (b, ground)))
            .collect();
        let crossed = |n: usize, y: i64| {
            boxes[n].is_some_and(|(b, ground)| {
                (y - 1..=y + 1).any(|y| {
                    (b[0]..b[2]).filter(|x| inked(*x, y, ground)).count() as i64 + 1 >= b[2] - b[0]
                })
            })
        };
        // From one word's edge to the next's, and two pixels into each:
        // letters leave that clear.
        let bridged = |n: usize, y: i64| {
            let (Some((a, ground)), Some((b, _))) = (boxes[n], boxes[n + 1]) else {
                return false;
            };
            let (from, to) = (a[2].min(b[0]) - 2, a[2].max(b[0]) + 2);
            to - from <= (0.6 * em) as i64 + 4
                && (from..to).all(|x| (y - 1..=y + 1).any(|y| inked(x, y, ground)))
        };
        // One letter in a colour among letters of another is the edges a
        // screen softens with colours, as often as it is a letter written
        // so: a colour is told of a word of several letters, or of letters
        // side by side.
        for n in 0..line.len() {
            let Some(colour) = looks[line[n]].colour else {
                continue;
            };
            let beside = |step: i64| {
                usize::try_from(n as i64 + step)
                    .ok()
                    .and_then(|n| line.get(n))
                    .and_then(|i| looks[*i].colour)
                    .is_some_and(|other| apart(other, colour) <= SAME)
            };
            if words[line[n]].text.chars().count() < 2 && !beside(-1) && !beside(1) {
                looks[line[n]].colour = None;
            }
        }
        // A marker ends with the words it marks; the fill of a cell or a
        // shape runs on past them. Of the words in a row over one colour,
        // the colour past the first and the last tells which.
        let mut n = 0;
        while n < line.len() {
            let Some(colour) = looks[line[n]].marker else {
                n += 1;
                continue;
            };
            let mut end = n + 1;
            while end < line.len()
                && looks[line[end]]
                    .marker
                    .is_some_and(|other| apart(other, colour) <= SAME)
            {
                end += 1;
            }
            if let (Some((first, ..)), Some((last, ..))) = (seen[line[n]], seen[line[end - 1]]) {
                // Along the row over the letters, where no stroke is.
                let y = (first[1].min(last[1]) - 1).max(0);
                let runs_on = |from: i64, step: i64| {
                    (1..=((0.25 * em) as i64).max(3) + 1).all(|n| {
                        let x = from + step * n;
                        x >= 0
                            && x < width
                            && apart(
                                regions.colour(y as usize * regions.width + x as usize),
                                colour,
                            ) < 25
                    })
                };
                if runs_on(around[0], -1) || runs_on(around[2] - 1, 1) {
                    for i in &line[n..end] {
                        looks[*i].marker = None;
                    }
                }
            }
            n = end;
        }
        let high = around[3] - around[1];
        // Words one over the other are no line a line is struck through.
        let tallest = line
            .iter()
            .filter_map(|i| seen[*i])
            .map(|s| s.0[3] - s.0[1])
            .max()
            .unwrap_or(0);
        if 5 * high > 11 * tallest {
            continue;
        }
        for y in around[1] + (0.3 * high as f64) as i64..=around[1] + (0.7 * high as f64) as i64 {
            let mut n = 0;
            while n < line.len() {
                if !crossed(n, y) {
                    n += 1;
                    continue;
                }
                let mut end = n + 1;
                while end < line.len() && crossed(end, y) && bridged(end - 1, y) {
                    end += 1;
                }
                let lettered = |i: &usize| !DASHES.contains(words[*i].text.trim());
                let several = line[n..end].iter().any(|i| {
                    // A word as large as words are: a speck read as letters
                    // is all one stroke.
                    lettered(i)
                        && words[*i].text.chars().count() > 1
                        && words[*i].rect[2] >= em
                        && words[*i].rect[3] >= 0.6 * em
                });
                let (Some((first, ground)), Some((last, _))) = (boxes[n], boxes[end - 1]) else {
                    n = end;
                    continue;
                };
                // A line that runs far past the text rules something.
                let along = |x: i64| (y - 1..=y + 1).any(|y| inked(x, y, ground));
                let mut left = first[0];
                while left > 0 && first[0] - left <= past && along(left - 1) {
                    left -= 1;
                }
                let mut right = last[2];
                while right < width && right - last[2] <= past && along(right) {
                    right += 1;
                }
                let ruled = left < around[0] - past || right > around[2] + past;
                if !ruled && (several || line[n..end].iter().filter(|i| lettered(i)).count() >= 3) {
                    for i in &line[n..end] {
                        looks[*i].strike = true;
                    }
                }
                n = end;
            }
        }
    }
    // A narrow letter, a digit or a letter at the end of what is marked
    // shows too little of the mark to tell it alone: it is marked as the
    // word beside it is where it is written the same way, over the same
    // colour, or the line through or under that word runs on across it.
    for line in &lines {
        loop {
            let mut spread = None;
            'words: for n in 0..line.len() {
                let Some((b, ground, ink)) = seen[line[n]] else {
                    continue;
                };
                if SYMBOLS.contains(words[line[n]].text.trim()) {
                    continue;
                }
                let w = b[2] - b[0];
                // The rows a line runs all the way along the word: the
                // strokes of a letter leave a pixel free somewhere.
                let lined = |b: [i64; 4], ground: [u8; 3], from: i64, to: i64| -> Vec<i64> {
                    (from..to)
                        .filter(|y| {
                            (b[0]..b[2]).filter(|x| inked(*x, *y, ground)).count() as i64 + 1
                                >= b[2] - b[0]
                        })
                        .collect()
                };
                for other in [n.checked_sub(1), Some(n + 1)].into_iter().flatten() {
                    let Some(Some((o, other_ground, _))) = line.get(other).map(|i| seen[*i]) else {
                        continue;
                    };
                    if (b[0].max(o[0]) - b[2].min(o[2])) as f64 > 0.6 * em {
                        continue;
                    }
                    let (mine, theirs) = (looks[line[n]], looks[line[other]]);
                    let mut look = mine;
                    if mine.colour.is_none()
                        && let (Some(colour), Some(ink)) = (theirs.colour, ink)
                        && apart(colour, ink) <= SAME
                    {
                        look.colour = Some(colour);
                    }
                    if mine.marker.is_none()
                        && let Some(marker) = theirs.marker
                        && apart(marker, ground) <= SAME / 2
                    {
                        look.marker = Some(marker);
                    }
                    let h = b[3] - b[1];
                    // The line runs on from the one word to the other: across
                    // the gap between them too, which the level strokes of
                    // a letter (those of a kanji look like a line through
                    // it) do not reach.
                    let (near, far) = (b[2].min(o[2]) - 2, b[0].max(o[0]) + 2);
                    let shared = |from: i64, to: i64| {
                        let here = lined(b, ground, from, to);
                        let there = lined(o, other_ground, from, to);
                        w >= 2
                            && here.iter().any(|y| {
                                there.contains(y)
                                    && (near..far)
                                        .all(|x| (y - 1..=y + 1).any(|y| inked(x, y, ground)))
                            })
                    };
                    if !mine.strike
                        && theirs.strike
                        && shared(
                            b[1] + (0.25 * h as f64) as i64,
                            b[1] + (0.75 * h as f64) as i64 + 1,
                        )
                    {
                        look.strike = true;
                    }
                    if !mine.underline
                        && theirs.underline
                        && shared(
                            o[3] - (0.15 * h as f64) as i64,
                            (o[3] + (0.4 * h as f64) as i64 + 1).min(height),
                        )
                    {
                        look.underline = true;
                    }
                    if look != mine {
                        spread = Some((line[n], look));
                        break 'words;
                    }
                }
            }
            match spread {
                Some((word, look)) => looks[word] = look,
                None => break,
            }
        }
    }
    let measure = |n: f64| (n * scale).round() as i64;
    let mut found = vec![];
    for line in &lines {
        let mut n = 0;
        while n < line.len() {
            let look = looks[line[n]];
            let mut end = n + 1;
            while end < line.len() && looks[line[end]].like(&look) {
                end += 1;
            }
            if !look.plain() {
                let mut run: Vec<&Word> = line[n..end].iter().map(|i| &words[*i]).collect();
                let text = super::text_of(&mut run, em);
                let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for word in run {
                    let r = &word.rect;
                    bounds = [
                        bounds[0].min(r[0]),
                        bounds[1].min(r[1]),
                        bounds[2].max(r[0] + r[2]),
                        bounds[3].max(r[1] + r[3]),
                    ];
                }
                let mut record = Map::new();
                record.insert("text".into(), json!(text));
                record.insert(
                    "box".into(),
                    json!([
                        measure(bounds[0]),
                        measure(bounds[1]),
                        measure(bounds[2] - bounds[0]),
                        measure(bounds[3] - bounds[1])
                    ]),
                );
                if let Some(colour) = look.colour {
                    record.insert("color".into(), json!(hex(colour)));
                }
                if let Some(marker) = look.marker {
                    record.insert("highlight".into(), json!(hex(marker)));
                }
                if look.strike {
                    record.insert("strike".into(), json!(true));
                }
                if look.underline {
                    record.insert("underline".into(), json!(true));
                }
                found.push(Value::Object(record));
            }
            n = end;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::canvas::{BLACK, Canvas};

    const RED: [u8; 3] = [220, 0, 0];
    const YELLOW: [u8; 3] = [255, 230, 0];

    /// What is told of the words of `canvas`, its text 16 pixels high.
    fn marked(canvas: &Canvas, scale: f64) -> Vec<Value> {
        let regions = Regions::of(canvas.width, canvas.height, &canvas.pixels, 5);
        let lots = Lots::of(&regions, 60);
        find(&regions, &lots, &canvas.words, 16.0, scale)
    }

    #[test]
    fn looks_are_alike_where_their_colours_are_close_and_their_lines_the_same() {
        let look = |colour: Option<[u8; 3]>, strike: bool| Look {
            colour,
            marker: None,
            strike,
            underline: false,
        };
        assert!(Look::default().plain());
        assert!(!look(Some(RED), false).plain());
        assert!(look(Some(RED), false).like(&look(Some([220, 48, 0]), false)));
        assert!(!look(Some(RED), false).like(&look(Some([220, 49, 0]), false)));
        assert!(!look(Some(RED), false).like(&look(None, false)));
        assert!(!look(None, true).like(&look(None, false)));
        assert!(look(None, true).like(&look(None, true)));
    }

    #[test]
    fn the_box_of_a_word_is_whole_pixels_within_the_picture() {
        let pixels = vec![255; 100 * 50 * 4];
        let regions = Regions::of(100, 50, &pixels, 3);
        assert_eq!(
            pixels_of(&regions, [10.4, 5.6, 20.2, 10.0]),
            [10, 5, 31, 16]
        );
        assert_eq!(
            pixels_of(&regions, [-5.0, 40.0, 200.0, 30.0]),
            [0, 40, 100, 50]
        );
    }

    fn pixels_of(regions: &Regions<'_>, rect: [f64; 4]) -> [i64; 4] {
        pixels(regions, &rect)
    }

    #[test]
    fn words_written_as_the_rest_are_not_told_of() {
        let mut canvas = Canvas::new(400, 120);
        for (n, text) in ["plain", "black", "words"].iter().enumerate() {
            canvas.word(text, (20 + 70 * n as i64, 50), 0, BLACK);
        }
        assert!(marked(&canvas, 1.0).is_empty());
    }

    #[test]
    fn words_in_another_colour_side_by_side_are_one_run() {
        let mut canvas = Canvas::new(500, 120);
        canvas.word("some", (20, 50), 0, BLACK);
        canvas.word("plain", (70, 50), 0, BLACK);
        canvas.word("red", (130, 50), 0, RED);
        canvas.word("text", (170, 50), 0, RED);
        canvas.word("here", (220, 50), 0, BLACK);
        let found = marked(&canvas, 2.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["text"], "red text");
        assert_eq!(found[0]["color"], "DC0000");
        // Measured at twice what it is found as.
        assert_eq!(found[0]["box"], json!([260, 100, 160, 32]));
        assert!(found[0].get("highlight").is_none());
    }

    #[test]
    fn one_letter_in_a_colour_alone_is_no_word_written_so() {
        // A letter in a colour among others is as often the edges a screen
        // softens with colours; two such letters side by side are written so.
        let mut canvas = Canvas::new(500, 120);
        for (n, text) in ["black", "words", "here"].iter().enumerate() {
            canvas.word(text, (20 + 70 * n as i64, 20), 0, BLACK);
        }
        canvas.word("R", (240, 20), 0, RED);
        canvas.word("x", (270, 20), 0, BLACK);
        assert!(marked(&canvas, 1.0).is_empty());
        canvas.word("R", (20, 70), 1, RED);
        canvas.word("G", (35, 70), 1, RED);
        let found = marked(&canvas, 1.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["text"], "R G");
    }

    #[test]
    fn a_filled_mark_read_as_a_letter_is_no_word_to_tell_of() {
        // The mark of a legend in the colour of the words beside it.
        let mut canvas = Canvas::new(500, 120);
        for (n, text) in ["black", "words", "here"].iter().enumerate() {
            canvas.word(text, (20 + 70 * n as i64, 20), 0, BLACK);
        }
        canvas.fill([20, 72, 29, 83], RED);
        canvas.words.push(Word {
            text: "■".into(),
            rect: [20.0, 70.0, 10.0, 16.0],
            line: 1,
        });
        canvas.word("Sales", (40, 70), 1, RED);
        let found = marked(&canvas, 1.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["text"], "Sales");
        assert_eq!(found[0]["box"], json!([40, 70, 50, 16]));
    }

    #[test]
    fn a_colour_that_ends_a_little_past_the_words_is_a_marker() {
        let mut canvas = Canvas::new(400, 120);
        canvas.fill([88, 48, 212, 67], YELLOW);
        canvas.word("marked", (90, 50), 0, BLACK);
        canvas.word("words", (160, 50), 0, BLACK);
        let found = marked(&canvas, 1.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["text"], "marked words");
        assert_eq!(found[0]["highlight"], "FFE600");
        assert!(found[0].get("color").is_none());
    }

    #[test]
    fn a_fill_that_runs_on_past_the_words_is_no_marker() {
        // A fill as tight above and below as a marker's, but running on
        // far to each side: that of a cell or a shape.
        let mut canvas = Canvas::new(400, 120);
        canvas.fill([40, 48, 260, 67], YELLOW);
        canvas.word("marked", (90, 50), 0, BLACK);
        canvas.word("words", (160, 50), 0, BLACK);
        assert!(marked(&canvas, 1.0).is_empty());
        // As is one that runs on above and below.
        let mut canvas = Canvas::new(400, 120);
        canvas.fill([88, 20, 212, 100], YELLOW);
        canvas.word("marked", (90, 50), 0, BLACK);
        canvas.word("words", (160, 50), 0, BLACK);
        assert!(marked(&canvas, 1.0).is_empty());
    }

    #[test]
    fn a_line_through_a_word_strikes_it_and_one_far_past_the_text_rules_it() {
        let mut canvas = Canvas::new(400, 120);
        canvas.word("struck", (40, 50), 0, BLACK);
        canvas.word("plain", (200, 50), 0, BLACK);
        canvas.line((40, 58), (99, 58), 2, BLACK);
        let found = marked(&canvas, 1.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["text"], "struck");
        assert_eq!(found[0]["strike"], true);
        assert!(found[0].get("underline").is_none());
        // Run on twelve pixels to the left, past what a line through words
        // runs past them, it rules something.
        let mut canvas = Canvas::new(400, 120);
        canvas.word("struck", (40, 50), 0, BLACK);
        canvas.word("plain", (200, 50), 0, BLACK);
        canvas.line((28, 58), (99, 58), 2, BLACK);
        assert!(marked(&canvas, 1.0).is_empty());
    }

    #[test]
    fn a_thin_line_along_the_foot_of_a_word_underlines_it() {
        let mut canvas = Canvas::new(400, 120);
        canvas.word("under", (40, 50), 0, BLACK);
        canvas.word("plain", (120, 50), 0, BLACK);
        canvas.line((40, 68), (89, 68), 2, BLACK);
        let found = marked(&canvas, 1.0);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["text"], "under");
        assert_eq!(found[0]["underline"], true);
        assert!(found[0].get("strike").is_none());
        // A rule under the words running far past them is no underline.
        let mut canvas = Canvas::new(400, 120);
        canvas.word("under", (40, 50), 0, BLACK);
        canvas.word("plain", (120, 50), 0, BLACK);
        canvas.line((40, 68), (380, 68), 2, BLACK);
        assert!(marked(&canvas, 1.0).is_empty());
    }

    #[test]
    fn a_line_under_a_word_of_one_letter_runs_on_past_it() {
        // The foot of a letter may be strokes by themselves: under a word
        // of one letter only a line longer than it is an underline.
        let underlined = |from: i64, to: i64| {
            let mut canvas = Canvas::new(200, 120);
            canvas.word("A", (40, 50), 0, BLACK);
            canvas.line((from, 68), (to, 68), 2, BLACK);
            marked(&canvas, 1.0)
        };
        assert!(underlined(40, 49).is_empty());
        let found = underlined(35, 54);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["underline"], true);
    }
}
