//! The boxes and circles a picture has to be ticked: a small square or
//! round outline, with whether something is drawn in it and the words
//! beside it. A square a letter draws (the outline of a kanji) stands
//! among the letters of its word; a box to tick stands apart.
//!
//! The outlines are looked for among the strokes that touch, whatever
//! their colours: the soft edges of a circle part it into many areas.
use super::{
    Word,
    raster::{Lots, Regions, apart},
};
use serde_json::{Map, Value, json};

/// How far from the colour inside a box what is drawn in it is.
const INKED: i32 = 60;
/// The least and most a box measures, in heights of the text.
const SIZE: [f64; 2] = [0.7, 1.7];
/// The share of the inside of a square, and of a circle, drawn over from
/// which it is ticked.
const TICKED: [f64; 2] = [0.08, 0.12];

/// A box to tick: where it lies (`[x0, y0, x1, y1]`), whether it is round
/// and whether it is ticked.
pub(crate) struct Mark {
    pub bounds: [f64; 4],
    pub round: bool,
    pub ticked: bool,
    pub text: String,
}

/// The boxes to tick of a picture with the areas `regions` and the strokes
/// `lots`, the `words` read in it and text `em` high.
pub(crate) fn find(regions: &Regions<'_>, lots: &Lots, words: &[Word], em: f64) -> Vec<Mark> {
    let width = regions.width;
    let (least, most) = ((SIZE[0] * em) as usize, (SIZE[1] * em) as usize);
    let lot = &lots.of;
    let mut marks: Vec<Mark> = vec![];
    for (n, found) in lots.list.iter().enumerate() {
        let [x0, y0, x1, y1] = found.bounds;
        let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
        let drawn_in = found.colour;
        if w < least.max(7)
            || h < least.max(7)
            || w > most
            || h > most
            // As wide as high: letters that are boxes (日, 目) are higher.
            || w.abs_diff(h) > (w.max(h) / 10).max(1)
            || 4 * found.area > 3 * w * h
        {
            continue;
        }
        let of = |x: usize, y: usize| lot[y * width + x] as usize == n + 1;
        // How thick the outline is: the strokes from the middle of each
        // side inwards.
        let thick = {
            let (cx, cy) = (x0 + w / 2, y0 + h / 2);
            let mut runs = [
                (x0..=x1).take_while(|x| of(*x, cy)).count(),
                (x0..=x1).rev().take_while(|x| of(*x, cy)).count(),
                (y0..=y1).take_while(|y| of(cx, *y)).count(),
                (y0..=y1).rev().take_while(|y| of(cx, *y)).count(),
            ];
            runs.sort_unstable();
            runs[1].max(1)
        };
        if 4 * thick > w.min(h) {
            continue;
        }
        // Round: nothing at the corners, and the outline all around the
        // middle at the same distance.
        // The corners something is drawn at, as far in as `corner`.
        let cornered = |corner: usize| {
            [
                (x0, y0),
                (x1 + 1 - corner, y0),
                (x0, y1 + 1 - corner),
                (x1 + 1 - corner, y1 + 1 - corner),
            ]
            .iter()
            .filter(|(cx, cy)| (0..corner).any(|d| of(cx + d, cy + d)))
            .count()
        };
        // A square has its corners drawn, worn as they may be; the thick
        // outline of a small circle comes close to them, and no closer
        // than an eighth of it.
        let square = cornered((w.min(h) / 6).max(1)) >= 3;
        let empty = cornered((w.min(h) / 8).max(2)) == 0;
        let (mx, my) = ((x0 + x1) as f64 / 2.0, (y0 + y1) as f64 / 2.0);
        let around = (0..16)
            .filter(|n| {
                let turn = f64::from(*n) * std::f64::consts::TAU / 16.0;
                (0..=thick + 2).any(|inwards| {
                    let (rx, ry) = (
                        w as f64 / 2.0 - inwards as f64,
                        h as f64 / 2.0 - inwards as f64,
                    );
                    let (x, y) = (mx + rx * turn.cos(), my + ry * turn.sin());
                    x >= x0 as f64
                        && y >= y0 as f64
                        && x <= x1 as f64
                        && y <= y1 as f64
                        && of(x.round() as usize, y.round() as usize)
                })
            })
            .count();
        // Square: each side drawn most of its length.
        let sides = [
            (x0..=x1)
                .filter(|x| (0..=thick).any(|d| of(*x, y0 + d)))
                .count()
                * 10
                >= w * 8,
            (x0..=x1)
                .filter(|x| (0..=thick).any(|d| of(*x, y1 - d)))
                .count()
                * 10
                >= w * 8,
            (y0..=y1)
                .filter(|y| (0..=thick).any(|d| of(x0 + d, *y)))
                .count()
                * 10
                >= h * 8,
            (y0..=y1)
                .filter(|y| (0..=thick).any(|d| of(x1 - d, *y)))
                .count()
                * 10
                >= h * 8,
        ];
        let round = empty && around >= 15;
        // A box drawn sunk into the screen, as Windows draws its own: its
        // top and left dark, its foot and right light, its inside of
        // another colour than the screen.
        let sunk = sides[0] && sides[2] && !sides[1] && !sides[3];
        if !round && !sunk && !(sides.iter().all(|side| *side) && square) {
            continue;
        }
        // What is drawn inside: what is far from the colour most of the
        // inside has.
        let inset = thick + 1;
        if w <= 2 * inset + 2 || h <= 2 * inset + 2 {
            continue;
        }
        let inside = |x: usize, y: usize| {
            if !round {
                return true;
            }
            let (dx, dy) = (
                (x as f64 - mx) / (w as f64 / 2.0 - inset as f64),
                (y as f64 - my) / (h as f64 / 2.0 - inset as f64),
            );
            dx * dx + dy * dy <= 1.0
        };
        let mut shades = [0usize; 512];
        let key = |c: [u8; 3]| {
            (usize::from(c[0] >> 5) << 6) | (usize::from(c[1] >> 5) << 3) | usize::from(c[2] >> 5)
        };
        let mut within = vec![];
        for y in y0 + inset..=y1 - inset {
            for x in x0 + inset..=x1 - inset {
                if inside(x, y) {
                    let colour = regions.colour(y * width + x);
                    shades[key(colour)] += 1;
                    within.push(colour);
                }
            }
        }
        let most_of = (0..512).max_by_key(|shade| shades[*shade]).unwrap_or(0);
        let Some(plain) = within.iter().copied().find(|c| key(*c) == most_of) else {
            continue;
        };
        // A filled square or dot is no box to tick, unless the fill stands
        // clear of the outline all around: a box ticked by filling it.
        let (plain, filled) = if apart(plain, drawn_in) < INKED {
            let ring: Vec<[u8; 3]> = (y0 + inset..=y1 - inset)
                .flat_map(|y| (x0 + inset..=x1 - inset).map(move |x| (x, y)))
                .filter(|(x, y)| {
                    !round
                        && (*x == x0 + inset
                            || *x == x1 - inset
                            || *y == y0 + inset
                            || *y == y1 - inset)
                })
                .map(|(x, y)| regions.colour(y * width + x))
                .collect();
            let clear: Vec<[u8; 3]> = ring
                .iter()
                .copied()
                .filter(|c| apart(*c, drawn_in) >= INKED)
                .collect();
            if ring.is_empty() || 10 * clear.len() < 8 * ring.len() {
                continue;
            }
            (clear[clear.len() / 2], true)
        } else {
            (plain, false)
        };
        // Two dark sides are a box where what they hold is not the ground.
        if sunk && apart(plain, regions.ground_colour()) < 10 {
            continue;
        }
        let drawn = within.iter().filter(|c| apart(**c, plain) >= INKED).count();
        let ticked = filled || drawn as f64 >= TICKED[usize::from(round)] * within.len() as f64;
        let bounds = [x0 as f64, y0 as f64, x1 as f64 + 1.0, y1 as f64 + 1.0];
        // A box to tick stands apart; the outline of a letter (a kanji is
        // often a box with strokes in it) stands close among the letters
        // of its word, whether the word was read or not.
        let clear = (4 * w.max(h) / 10).max(4);
        let beside = |from: usize, to: usize| {
            (y0 + 1..y1)
                .flat_map(|y| (from..to).map(move |x| y * width + x))
                .any(|i| lot[i] != 0)
        };
        if beside(x0.saturating_sub(clear), x0) || beside(x1 + 1, (x1 + 1 + clear).min(width)) {
            continue;
        }
        marks.push(Mark {
            bounds,
            round,
            ticked,
            text: String::new(),
        });
    }
    marks.sort_by(|a, b| {
        ((a.bounds[1] / em) as i64)
            .cmp(&((b.bounds[1] / em) as i64))
            .then(a.bounds[0].total_cmp(&b.bounds[0]))
    });
    // The words beside each box: those after it on its row, up to a gap or
    // the next box.
    let rows: Vec<[f64; 4]> = marks.iter().map(|mark| mark.bounds).collect();
    for mark in &mut marks {
        let b = mark.bounds;
        let middle = |word: &&Word| {
            let y = word.rect[1] + word.rect[3] / 2.0;
            let high = (b[3] - b[1]).max(word.rect[3]);
            (y - (b[1] + b[3]) / 2.0).abs() <= 0.5 * high
        };
        let mut beside: Vec<&Word> = words
            .iter()
            .filter(middle)
            .filter(|word| word.rect[0] >= b[2] - 2.0)
            .collect();
        beside.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
        let mut end = b[2];
        let mut first = true;
        let mut named: Vec<&Word> = vec![];
        for word in beside {
            let gap = word.rect[0] - end;
            let boxed = rows.iter().any(|other| {
                other[0] > b[0]
                    && other[0] < word.rect[0] + word.rect[2] / 2.0
                    && (other[1] + other[3] - b[1] - b[3]).abs() <= b[3] - b[1]
            });
            if boxed || gap > if first { 1.5 * em } else { 1.2 * em } {
                break;
            }
            named.push(word);
            end = word.rect[0] + word.rect[2];
            first = false;
        }
        mark.text = super::text_of(&mut named, em);
    }
    // A circle with no words beside it is a sign in a cell (a circle for
    // yes), not something to tick: said to be unticked, it would say no.
    marks.retain(|mark| !mark.round || !mark.text.is_empty());
    marks
}

/// The record of the boxes to tick, its measures `scale` times what they
/// were found as.
pub(crate) fn record(marks: &[Mark], scale: f64) -> Vec<Value> {
    let measure = |n: f64| (n * scale).round() as i64;
    marks
        .iter()
        .map(|mark| {
            let b = &mark.bounds;
            let mut record = Map::new();
            record.insert(
                "kind".into(),
                json!(if mark.round { "radio" } else { "checkbox" }),
            );
            record.insert("checked".into(), json!(mark.ticked));
            record.insert(
                "box".into(),
                json!([
                    measure(b[0]),
                    measure(b[1]),
                    measure(b[2] - b[0]),
                    measure(b[3] - b[1])
                ]),
            );
            if !mark.text.is_empty() {
                record.insert("text".into(), json!(mark.text));
            }
            Value::Object(record)
        })
        .collect()
}
