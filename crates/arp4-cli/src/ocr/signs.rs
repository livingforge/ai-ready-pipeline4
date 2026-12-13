//! The signs that stand alone in the cells of a table: a circle for yes, a
//! cross for no, a dash for nothing. An engine reads them as the letters
//! they look like (0, O, X) or not at all: a circle is no letter the
//! models know, and a stroke by itself is no line of text to them. They
//! are told by their shapes instead, where they stand apart from all else
//! that is drawn.

/// How far from the shade around it what is drawn is.
const DRAWN: i32 = 56;
/// The most a sign measures, and the least its longer side does, in
/// heights of the text.
const SIZE: [f64; 2] = [1.2, 0.3];
/// How far to each side of a sign nothing else is drawn, and how far over
/// and under its middle, in heights of the text.
const APART: [f64; 2] = [0.75, 0.5];
/// What is drawn this long or this high, in heights of the text, is a line
/// the table rules, not something written beside a sign.
const RULE: [f64; 2] = [2.5, 2.0];

/// A sign and where it stands in the picture: `[x0, y0, x1, y1]`.
#[derive(Debug, PartialEq)]
pub(super) struct Sign {
    pub text: &'static str,
    pub bounds: [usize; 4],
}

/// The letters an engine reads a sign as.
pub(super) fn read_as(sign: &str) -> &'static str {
    match sign {
        "○" => "0OoQDCcGU〇○◯。°口ロＯ０ｏ@",
        "×" => "xX×✕✖✗✘╳メ乂*＊%ｘＸ",
        _ => "-‐‑‒–—―−ー－ｰ_─━~",
    }
}

/// What is drawn in a part of a picture, in lots that touch.
struct Drawn {
    /// Where the part lies in the picture, and how wide and high it is.
    left: usize,
    top: usize,
    wide: usize,
    high: usize,
    /// How far each pixel is from the shade around it.
    far: Vec<u8>,
    /// The lot each pixel is of, from one; none for what is not drawn.
    lot: Vec<u32>,
    /// Each lot: `[x0, y0, x1, y1]` within the part, and its pixels.
    lots: Vec<([usize; 4], usize)>,
}

/// What is drawn in the part `[x0, y0, x1, y1]` of a picture `width` wide
/// of opaque BGRA `pixels`, text `em` high: what is far from the shade
/// most of the picture has around it, so that a sign in a shaded row is
/// drawn on its shade.
fn drawn(width: usize, pixels: &[u8], [x0, y0, x1, y1]: [usize; 4], em: f64) -> Drawn {
    let (wide, high) = (x1 - x0, y1 - y0);
    let luma: Vec<u8> = (0..wide * high)
        .map(|i| {
            let p = &pixels[4 * ((y0 + i / wide) * width + x0 + i % wide)..];
            ((114 * u32::from(p[0]) + 587 * u32::from(p[1]) + 299 * u32::from(p[2])) / 1000) as u8
        })
        .collect();
    // The shade of each tile of two heights of the text.
    let tile = ((2.0 * em) as usize).max(16);
    let (across, down) = (wide.div_ceil(tile), high.div_ceil(tile));
    let mut grounds = vec![255u8; across * down];
    for (n, ground) in grounds.iter_mut().enumerate() {
        let (tx, ty) = (n % across * tile, n / across * tile);
        let mut shades = [0usize; 256];
        for y in ty..(ty + tile).min(high) {
            for x in tx..(tx + tile).min(wide) {
                shades[usize::from(luma[y * wide + x])] += 1;
            }
        }
        *ground = (0..256).max_by_key(|shade| shades[*shade]).unwrap_or(255) as u8;
    }
    let far: Vec<u8> = (0..wide * high)
        .map(|i| luma[i].abs_diff(grounds[i / wide / tile * across + i % wide / tile]))
        .collect();
    let mut lot = vec![0u32; wide * high];
    let mut lots = vec![];
    let mut next = vec![];
    for start in 0..wide * high {
        if i32::from(far[start]) < DRAWN || lot[start] != 0 {
            continue;
        }
        let n = lots.len() as u32 + 1;
        let (mut b, mut count) = ([usize::MAX, usize::MAX, 0, 0], 0);
        lot[start] = n;
        next.push(start);
        while let Some(i) = next.pop() {
            let (x, y) = (i % wide, i / wide);
            b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
            count += 1;
            for ny in y.saturating_sub(1)..(y + 2).min(high) {
                for nx in x.saturating_sub(1)..(x + 2).min(wide) {
                    let j = ny * wide + nx;
                    if i32::from(far[j]) >= DRAWN && lot[j] == 0 {
                        lot[j] = n;
                        next.push(j);
                    }
                }
            }
        }
        lots.push((b, count));
    }
    Drawn {
        left: x0,
        top: y0,
        wide,
        high,
        far,
        lot,
        lots,
    }
}

/// How thick what is filled in is, in heights of the line read there, and
/// in pixels at the least: the strokes of a letter are thinner, heavy ones
/// too.
const FILLED: (f64, usize) = (0.35, 4);

/// Whether what is drawn in the part `[x0, y0, x1, y1]` of the `wide` by
/// `high` pixels `on` is something filled in and no letter: the head of an
/// arrow, the mark at the end of a list to choose from. It is thick where
/// a letter is strokes: most of it lies where what is drawn is as long
/// across as down; or, small as it is, a square of it is drawn all over and it is drawn in
/// one piece along every row or every column, where the strokes of a
/// letter that thick part. A letter written on a filled ground is none:
/// the part stands in the ground, or the ground closes about the letter's
/// strokes.
fn solid(on: &[bool], wide: usize, high: usize, [x0, y0, x1, y1]: [usize; 4]) -> bool {
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let thick = ((FILLED.0 * (y1 - y0) as f64).ceil() as usize).max(FILLED.1);
    // How far what is drawn runs through a pixel, across and down.
    let run = |x: usize, y: usize, down: bool| {
        let at = |n: usize| {
            if down {
                on[n * wide + x]
            } else {
                on[y * wide + n]
            }
        };
        let (from, end) = if down { (y, high) } else { (x, wide) };
        let before = (0..from).rev().take_while(|n| at(*n)).count();
        let after = (from..end).take_while(|n| at(*n)).count();
        before + after
    };
    let (mut drawn, mut filled) = (0usize, 0usize);
    for y in y0..y1 {
        for x in x0..x1 {
            if on[y * wide + x] {
                drawn += 1;
                filled += usize::from(run(x, y, false) >= thick && run(x, y, true) >= thick);
            }
        }
    }
    // The rows, or the columns, drawn in more pieces than one, of those
    // drawn at all.
    let parted = |down: bool| {
        let (lines, along) = if down {
            (x0..x1, y0..y1)
        } else {
            (y0..y1, x0..x1)
        };
        let (mut held, mut parted) = (0usize, 0usize);
        for line in lines {
            let at = |n: usize| {
                if down {
                    on[n * wide + line]
                } else {
                    on[line * wide + n]
                }
            };
            let pieces = along
                .clone()
                .filter(|n| at(*n) && (*n == along.start || !at(*n - 1)))
                .count();
            held += usize::from(pieces > 0);
            parted += usize::from(pieces > 1);
        }
        10 * parted > held
    };
    // A square of it drawn all over, a little less than `thick` a side.
    let side = (thick - 1).max(3);
    let square = (y0..y1.saturating_sub(side - 1)).any(|y| {
        (x0..x1.saturating_sub(side - 1))
            .any(|x| (y..y + side).all(|y| (x..x + side).all(|x| on[y * wide + x])))
    });
    let whole = square && !(parted(false) && parted(true));
    if drawn == 0 || (2 * filled < drawn && !whole) {
        return false;
    }
    // The edge of the part: within a filled ground it is drawn along most
    // of its sides, where a head is cut through along one and stands on
    // its line along another.
    let edge: Vec<(usize, usize)> = (x0..x1)
        .flat_map(|x| [(x, y0), (x, y1 - 1)])
        .chain((y0..y1).flat_map(|y| [(x0, y), (x1 - 1, y)]))
        .collect();
    let side = |from: [usize; 2], to: [usize; 2]| {
        let along: Vec<bool> = (from[1]..=to[1])
            .flat_map(|y| (from[0]..=to[0]).map(move |x| on[y * wide + x]))
            .collect();
        2 * along.iter().filter(|on| **on).count() > along.len()
    };
    let sides = [
        side([x0, y0], [x1 - 1, y0]),
        side([x0, y1 - 1], [x1 - 1, y1 - 1]),
        side([x0, y0], [x0, y1 - 1]),
        side([x1 - 1, y0], [x1 - 1, y1 - 1]),
    ];
    if sides.iter().filter(|drawn| **drawn).count() >= 3 {
        return false;
    }
    // What is not drawn and the edge does not reach is closed about: the
    // strokes of a letter on the ground.
    let (w, h) = (x1 - x0, y1 - y0);
    let mut reached = vec![false; w * h];
    let mut next: Vec<(usize, usize)> = edge
        .into_iter()
        .filter(|(x, y)| !on[y * wide + x])
        .collect();
    while let Some((x, y)) = next.pop() {
        if std::mem::replace(&mut reached[(y - y0) * w + x - x0], true) {
            continue;
        }
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if (x0..x1).contains(&nx) && (y0..y1).contains(&ny) && !on[ny * wide + nx] {
                next.push((nx, ny));
            }
        }
    }
    let closed = (0..w * h)
        .filter(|i| !reached[*i] && !on[(y0 + i / w) * wide + x0 + i % w])
        .count();
    closed < 3
}

/// Whether what is drawn where a line of one letter was read (`rect`: `[x,
/// y, width, height]`) in a picture of `width` by `height` opaque BGRA
/// `pixels` is filled in, and so no letter ([`solid`]).
pub(super) fn filled(width: usize, height: usize, pixels: &[u8], rect: &[f64; 4]) -> bool {
    if pixels.len() < width * height * 4 || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return false;
    }
    let em = rect[3];
    // With what is around it, to tell the shade it is drawn on.
    let around = 2.0 * em;
    let part = [
        (rect[0] - around).max(0.0) as usize,
        (rect[1] - around).max(0.0) as usize,
        ((rect[0] + rect[2] + around).ceil() as usize).min(width),
        ((rect[1] + rect[3] + around).ceil() as usize).min(height),
    ];
    if part[2] <= part[0] || part[3] <= part[1] {
        return false;
    }
    let drawn = drawn(width, pixels, part, em);
    let on: Vec<bool> = drawn
        .far
        .iter()
        .map(|far| i32::from(*far) >= DRAWN)
        .collect();
    let within = [
        (rect[0].max(0.0) as usize).saturating_sub(part[0]),
        (rect[1].max(0.0) as usize).saturating_sub(part[1]),
        ((rect[0] + rect[2]).ceil() as usize).min(part[2]) - part[0],
        ((rect[1] + rect[3]).ceil() as usize).min(part[3]) - part[1],
    ];
    solid(&on, drawn.wide, drawn.high, within)
}

/// The signs that stand alone in the parts `within` (`[x0, y0, x1, y1]`,
/// the tables) of a picture of `width` by `height` opaque BGRA `pixels`
/// with text `em` high: what is drawn there as large as a letter with
/// nothing beside it but the lines of the table, in the shape of a circle,
/// a cross or a dash.
pub(super) fn find(
    width: usize,
    height: usize,
    pixels: &[u8],
    em: f64,
    within: &[[f64; 4]],
) -> Vec<Sign> {
    let mut signs: Vec<Sign> = vec![];
    if pixels.len() < width * height * 4 {
        return signs;
    }
    for area in within {
        // The table with what stands beside it: a sign stands apart from
        // that too.
        let part = [
            (area[0] - em).max(0.0) as usize,
            (area[1] - em).max(0.0) as usize,
            ((area[2] + em).max(0.0).ceil() as usize).min(width),
            ((area[3] + em).max(0.0).ceil() as usize).min(height),
        ];
        if part[2] <= part[0] || part[3] <= part[1] {
            continue;
        }
        let drawn = drawn(width, pixels, part, em);
        let most = (SIZE[0] * em).ceil() as usize;
        let least = (SIZE[1] * em).max(5.0) as usize;
        for (n, (b, _)) in drawn.lots.iter().enumerate() {
            let (w, h) = (b[2] - b[0], b[3] - b[1]);
            if w > most || h > most || w.max(h) < least {
                continue;
            }
            let bounds = [
                drawn.left + b[0],
                drawn.top + b[1],
                drawn.left + b[2],
                drawn.top + b[3],
            ];
            let middle = |sign: &Sign| {
                (
                    (sign.bounds[0] + sign.bounds[2]) / 2,
                    (sign.bounds[1] + sign.bounds[3]) / 2,
                )
            };
            // In the table itself, and not found in a table before.
            let (mx, my) = ((bounds[0] + bounds[2]) / 2, (bounds[1] + bounds[3]) / 2);
            if (mx as f64) < area[0]
                || (mx as f64) > area[2]
                || (my as f64) < area[1]
                || (my as f64) > area[3]
                || signs.iter().any(|sign| middle(sign) == (mx, my))
            {
                continue;
            }
            if !alone(&drawn, n, em) {
                continue;
            }
            if let Some(text) = told(&drawn, n, em) {
                signs.push(Sign { text, bounds });
            }
        }
    }
    signs.sort_by_key(|sign| (sign.bounds[1], sign.bounds[0]));
    signs
}

/// Whether the lot `n` stands alone: nothing else is drawn beside it on
/// its row but the lines of the table and a speck of a scan.
fn alone(drawn: &Drawn, n: usize, em: f64) -> bool {
    let b = drawn.lots[n].0;
    let (beside, over) = (
        (APART[0] * em).ceil() as usize,
        (APART[1] * em).ceil() as usize,
    );
    let middle = (b[1] + b[3]) / 2;
    let rows = middle.saturating_sub(over).min(b[1])..(middle + over + 1).max(b[3]).min(drawn.high);
    let columns = b[0].saturating_sub(beside)..(b[2] + beside).min(drawn.wide);
    rows.flat_map(|y| columns.clone().map(move |x| y * drawn.wide + x))
        .map(|i| drawn.lot[i] as usize)
        .filter(|other| *other != 0 && *other != n + 1)
        .all(|other| {
            let (b, count) = drawn.lots[other - 1];
            count <= 2
                || (b[2] - b[0]) as f64 >= RULE[0] * em
                || (b[3] - b[1]) as f64 >= RULE[1] * em
        })
}

/// The sign the lot `n` draws, if it draws one. A blurred sign is drawn
/// thicker than it is, to closing a circle and filling the arms of a
/// cross: its shape is looked at as far from the ground as it is drawn at
/// all, and then at the darker of its pixels alone.
fn told(drawn: &Drawn, n: usize, em: f64) -> Option<&'static str> {
    let b = drawn.lots[n].0;
    let of = |x: usize, y: usize| drawn.lot[y * drawn.wide + x] as usize == n + 1;
    let far = |x: usize, y: usize| i32::from(drawn.far[y * drawn.wide + x]);
    let most = (b[1]..b[3])
        .flat_map(|y| (b[0]..b[2]).map(move |x| (x, y)))
        .filter(|(x, y)| of(*x, *y))
        .map(|(x, y)| far(x, y))
        .max()?;
    [DRAWN, 35 * most / 100, most / 2, 65 * most / 100]
        .into_iter()
        .filter(|least| *least >= DRAWN)
        .find_map(|least| {
            // The pixels drawn that dark, and the box they fill.
            let inked = |x: usize, y: usize| of(x, y) && far(x, y) >= least;
            let mut tight = [usize::MAX, usize::MAX, 0, 0];
            for y in b[1]..b[3] {
                for x in b[0]..b[2] {
                    if inked(x, y) {
                        tight = [
                            tight[0].min(x),
                            tight[1].min(y),
                            tight[2].max(x + 1),
                            tight[3].max(y + 1),
                        ];
                    }
                }
            }
            if tight[0] >= tight[2] {
                return None;
            }
            let (w, h) = (tight[2] - tight[0], tight[3] - tight[1]);
            let grid: Vec<bool> = (0..w * h)
                .map(|i| inked(tight[0] + i % w, tight[1] + i / w))
                .collect();
            shape(&grid, w, h, em)
        })
}

/// The sign the pixels `grid` draw in a box they fill, `w` by `h`.
fn shape(grid: &[bool], w: usize, h: usize, em: f64) -> Option<&'static str> {
    let count = grid.iter().filter(|inked| **inked).count();
    // A dash: a level stroke drawn from end to end, as long as a letter
    // is wide.
    let longest = (0..h)
        .map(|y| grid[y * w..][..w].iter().filter(|inked| **inked).count())
        .max()
        .unwrap_or(0);
    if (w as f64) >= (0.35 * em).max(5.0)
        && (h as f64) <= (0.25 * em).max(3.0)
        && w >= 3 * h
        && 10 * longest >= 9 * w
        && 2 * count >= w * h
    {
        return Some("－");
    }
    // A circle and a cross are as wide as high: the letters like them
    // (0, O, X) are higher.
    if w.min(h) < 5 || w.abs_diff(h) > ((0.12 * w.max(h) as f64).round() as usize).max(1) {
        return None;
    }
    if ring(grid, w, h) {
        return Some("○");
    }
    cross(grid, w, h, count).then_some("×")
}

/// Whether the pixels draw a circle: one stroke all around a middle that
/// is not drawn on, with nothing at the corners of its box.
fn ring(grid: &[bool], w: usize, h: usize) -> bool {
    if w.min(h) < 6 {
        return false;
    }
    // What is not drawn on and is reached from the edge of the box lies
    // outside the stroke; the rest of it is held within.
    let mut outside = vec![false; w * h];
    let mut next: Vec<usize> = (0..w * h)
        .filter(|i| (i % w == 0 || i % w == w - 1 || i / w == 0 || i / w == h - 1) && !grid[*i])
        .collect();
    for i in &next {
        outside[*i] = true;
    }
    while let Some(i) = next.pop() {
        let (x, y) = (i % w, i / w);
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w && ny < h && !grid[ny * w + nx] && !outside[ny * w + nx] {
                outside[ny * w + nx] = true;
                next.push(ny * w + nx);
            }
        }
    }
    let held = (0..w * h).filter(|i| !grid[*i] && !outside[*i]).count();
    let middle = (h / 2) * w + w / 2;
    if grid[middle] || outside[middle] || 100 * held < 15 * w * h {
        return false;
    }
    // All of it around the middle: a circle within a circle holds more.
    let mut around = vec![false; w * h];
    around[middle] = true;
    next.push(middle);
    let mut reached = 0;
    while let Some(i) = next.pop() {
        reached += 1;
        let (x, y) = (i % w, i / w);
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w && ny < h && !grid[ny * w + nx] && !around[ny * w + nx] {
                around[ny * w + nx] = true;
                next.push(ny * w + nx);
            }
        }
    }
    if reached != held {
        return false;
    }
    // How far from the middle a pixel lies, in halves of the box: a
    // circle reaches one, the corners of a square more, and nothing is
    // drawn near the middle of a circle.
    let rim = 1.0 + 1.0 / w.min(h) as f64;
    (0..w * h).filter(|i| grid[*i]).all(|i| {
        let dx = ((i % w) as f64 + 0.5 - w as f64 / 2.0) / (w as f64 / 2.0);
        let dy = ((i / w) as f64 + 0.5 - h as f64 / 2.0) / (h as f64 / 2.0);
        let from = (dx * dx + dy * dy).sqrt();
        from <= rim && from >= 0.35
    })
}

/// Whether the pixels draw a cross: two strokes from corner to corner, and
/// nothing between them at the middle of each side.
fn cross(grid: &[bool], w: usize, h: usize, count: usize) -> bool {
    let at = |x: usize, y: usize| ((x as f64 + 0.5) / w as f64, (y as f64 + 0.5) / h as f64);
    // Nearly all that is drawn lies along one of the two strokes.
    let along = (0..w * h)
        .filter(|i| grid[*i])
        .filter(|i| {
            let (u, v) = at(i % w, i / w);
            (u - v).abs().min((u + v - 1.0).abs()) <= 0.22
        })
        .count();
    if 10 * along < 9 * count {
        return false;
    }
    // Each stroke is drawn most of its length.
    let steps = w.max(h);
    let drawn = |rising: bool| {
        (0..steps)
            .filter(|step| {
                let t = (*step as f64 + 0.5) / steps as f64;
                let (x, y) = (
                    (t * w as f64) as usize,
                    ((if rising { 1.0 - t } else { t }) * h as f64) as usize,
                );
                (x.saturating_sub(1)..(x + 2).min(w))
                    .any(|x| (y.saturating_sub(1)..(y + 2).min(h)).any(|y| grid[y * w + x]))
            })
            .count()
    };
    if 10 * drawn(false) < 8 * steps || 10 * drawn(true) < 8 * steps {
        return false;
    }
    // Between the strokes, at the middle of each side, nothing is drawn
    // but the soft edge of a stroke.
    let between = (0..w * h)
        .filter(|i| grid[*i])
        .filter(|i| {
            let (u, v) = at(i % w, i / w);
            let (across, down) = ((u - 0.5).abs(), (v - 0.5).abs());
            (across < 0.17 && down > 0.3) || (down < 0.17 && across > 0.3)
        })
        .count();
    20 * between <= count
}

#[cfg(test)]
mod tests {
    use super::{Sign, find, shape, solid};

    #[test]
    fn what_is_filled_in_is_no_letter() {
        let told = |drawn: &[&str], part: [usize; 4]| {
            let (grid, w, h) = grid(drawn);
            solid(&grid, w, h, part)
        };
        // The mark of a list to choose from, and the half of it a line of
        // one letter was read at.
        let mark = [
            "..............",
            ".############.",
            "..##########..",
            "...########...",
            "....######....",
            ".....####.....",
            "......##......",
            "..............",
        ];
        assert!(told(&mark, [0, 0, 14, 8]));
        assert!(told(&mark, [7, 0, 14, 8]));
        // A small head on its line, at the line it runs to.
        let head = [
            "....##....",
            "....##....",
            "#########.",
            ".#######..",
            "..#####...",
            "...###....",
            "....#.....",
            "##########",
            "##########",
        ];
        assert!(told(&head, [4, 0, 9, 9]));
        // Letters of one piece along their rows, of strokes all the same.
        let t = [
            "##########",
            "##########",
            "....##....",
            "....##....",
            "....##....",
            "....##....",
            "....##....",
            "....##....",
            "....##....",
            "....##....",
        ];
        assert!(!told(&t, [0, 0, 10, 10]));
        // The head of an arrow on its line, which runs on to a shape.
        let arrow = [
            "......#......#",
            "......##.....#",
            "......###....#",
            "......####...#",
            "##############",
            "##############",
            "......####...#",
            "......###....#",
            "......##.....#",
            "......#......#",
        ];
        assert!(told(&arrow, [5, 0, 11, 10]));
        // The letters such marks are read as: strokes.
        let v = [
            "##......##",
            "##......##",
            ".##....##.",
            ".##....##.",
            "..##..##..",
            "..##..##..",
            "...####...",
            "...####...",
            "....##....",
            "....##....",
        ];
        assert!(!told(&v, [0, 0, 10, 10]));
        let d = [
            "#######...",
            "##....##..",
            "##.....##.",
            "##.....##.",
            "##.....##.",
            "##.....##.",
            "##.....##.",
            "##.....##.",
            "##....##..",
            "#######...",
        ];
        assert!(!told(&d, [0, 0, 10, 10]));
        // A letter on a filled ground: the part within the ground, and the
        // ground within the part.
        let ground = [
            "..............",
            ".############.",
            ".############.",
            ".###......###.",
            ".###.####.###.",
            ".###.####.###.",
            ".###......###.",
            ".###.########.",
            ".###.########.",
            ".############.",
            ".############.",
            "..............",
        ];
        assert!(!told(&ground, [2, 2, 12, 10]));
        assert!(!told(&ground, [0, 0, 14, 12]));
        // Nothing drawn.
        assert!(!told(&["....", "....", "....", "...."], [0, 0, 4, 4]));
    }

    /// The pixels the rows of `drawn` draw with `#`.
    fn grid(drawn: &[&str]) -> (Vec<bool>, usize, usize) {
        let w = drawn[0].len();
        (
            drawn
                .iter()
                .flat_map(|row| row.bytes().map(|c| c == b'#'))
                .collect(),
            w,
            drawn.len(),
        )
    }

    fn told(drawn: &[&str]) -> Option<&'static str> {
        let (grid, w, h) = grid(drawn);
        shape(&grid, w, h, 14.0)
    }

    #[test]
    fn a_circle_a_cross_and_a_dash_are_told_by_their_shapes() {
        // As a font draws them in small text.
        assert_eq!(
            told(&[
                "...##...", ".#####..", "##...##.", "##....##", "##....##", "##....#.", ".######.",
                "..####..",
            ]),
            Some("○")
        );
        assert_eq!(
            told(&["##..##", "#####.", ".###..", ".####.", "##.###", "#...##"]),
            Some("×")
        );
        assert_eq!(
            told(&[
                "##.....##",
                "###...###",
                ".#######.",
                "..#####..",
                "...####..",
                "..######.",
                ".###.####",
                "###...###",
                ".#.....#.",
            ]),
            Some("×")
        );
        assert_eq!(told(&[".........#.", "###########"]), Some("－"));
    }

    #[test]
    fn letters_like_the_signs_are_none() {
        // A zero is higher than wide.
        assert_eq!(
            told(&[
                ".###.", "##.##", "#...#", "#...#", "#...#", "#...#", "##.##", ".###.",
            ]),
            None
        );
        // A square has corners, and a dot no middle left free.
        assert_eq!(
            told(&[
                "########", "#......#", "#......#", "#......#", "#......#", "#......#", "#......#",
                "########",
            ]),
            None
        );
        assert_eq!(
            told(&[
                "..####..", ".######.", "########", "########", "########", "########", ".######.",
                "..####..",
            ]),
            None
        );
        // A circle within a circle is another sign.
        assert_eq!(
            told(&[
                "...#####...",
                "..#.....#..",
                ".#..###..#.",
                "#..#...#..#",
                "#.#.....#.#",
                "#.#.....#.#",
                "#.#.....#.#",
                "#..#...#..#",
                ".#..###..#.",
                "..#.....#..",
                "...#####...",
            ]),
            None
        );
        // A plus and a star are drawn between the strokes of a cross.
        assert_eq!(
            told(&[
                "...#...", "...#...", "...#...", "#######", "...#...", "...#...", "...#...",
            ]),
            None
        );
        assert_eq!(
            told(&[
                "#..#..#", ".#.#.#.", "..###..", "#######", "..###..", ".#.#.#.", "#..#..#",
            ]),
            None
        );
        // A stroke downwards is no dash, nor is a short one.
        assert_eq!(
            told(&["##", "##", "##", "##", "##", "##", "##", "##"]),
            None
        );
        assert_eq!(told(&["###", "###"]), None);
    }

    /// A white picture with the black pixels `drawn` draws with `#`, each
    /// set of rows with its top left corner at `(x, y)`.
    fn picture(width: usize, height: usize, drawn: &[(usize, usize, &[&str])]) -> Vec<u8> {
        let mut pixels = vec![255u8; width * height * 4];
        for (x, y, rows) in drawn {
            for (dy, row) in rows.iter().enumerate() {
                for (dx, c) in row.bytes().enumerate() {
                    if c == b'#' {
                        pixels[((y + dy) * width + x + dx) * 4..][..3].fill(0);
                    }
                }
            }
        }
        pixels
    }

    const CIRCLE: [&str; 8] = [
        "..####..", ".#....#.", "#......#", "#......#", "#......#", "#......#", ".#....#.",
        "..####..",
    ];
    const CROSS: [&str; 7] = [
        "#.....#", ".#...#.", "..#.#..", "...#...", "..#.#..", ".#...#.", "#.....#",
    ];

    #[test]
    fn a_sign_stands_alone_in_its_table() {
        let line = ["#".repeat(160)];
        let line: Vec<&str> = line.iter().map(String::as_str).collect();
        let pixels = picture(
            200,
            120,
            &[
                // The lines of the table over and under the row.
                (20, 30, &line),
                (20, 60, &line),
                // A circle and a dash alone, each in its cell.
                (40, 41, &CIRCLE),
                (100, 44, &["########", "########"]),
                // A cross with a stroke of a letter close beside it.
                (40, 81, &CROSS),
                (
                    52,
                    80,
                    &["##", "##", "##", "##", "##", "##", "##", "##", "##"],
                ),
                // A circle outside the table.
                (40, 104, &CIRCLE),
            ],
        );
        assert_eq!(
            find(200, 120, &pixels, 14.0, &[[20.0, 30.0, 180.0, 95.0]]),
            [
                Sign {
                    text: "○",
                    bounds: [40, 41, 48, 49]
                },
                Sign {
                    text: "－",
                    bounds: [100, 44, 108, 46]
                },
            ]
        );
    }

    #[test]
    fn a_sign_on_a_shaded_row_is_drawn_on_its_shade() {
        let mut pixels = picture(200, 80, &[(60, 30, &CROSS)]);
        // The row shaded, the cross on it.
        for y in 20..50 {
            for x in 0..200 {
                let p = &mut pixels[(y * 200 + x) * 4..][..3];
                if p[0] == 255 {
                    p.fill(180);
                }
            }
        }
        assert_eq!(
            find(200, 80, &pixels, 14.0, &[[0.0, 0.0, 200.0, 80.0]]),
            [Sign {
                text: "×",
                bounds: [60, 30, 67, 37]
            }]
        );
    }
}
