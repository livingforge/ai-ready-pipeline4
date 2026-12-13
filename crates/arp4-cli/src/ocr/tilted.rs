//! Tables drawn slanted in a picture that is level: the picture of a table
//! pasted at an angle onto a page, a table scanned askew among text that is
//! straight. The picture as a whole is turned level by what most of it
//! draws ([`super::levelled`]), which leaves such a table slanted, and the
//! lines of a table are looked for along the rows and columns of pixels.
//!
//! A ruled table is one stroke of joined lines. The dark pixels that touch
//! are gathered, and a stroke that spans a wide area while covering little
//! of it is measured for the angle at which its rows and columns gather it
//! most. Turned by that angle, a table shows lines that reach across nearly
//! all of it, two or more each way, parting four cells or more; a diagram
//! of boxes joined by lines shows few that reach across it all. A table
//! found slanted is turned level where it stands, its words with it, and
//! what is found in it is told back where it stands in the picture given.

use super::{MAX_SLANT, MIN_SLANT, SLANT_GAIN};

/// A table drawn slanted: the box it covers, turned level about its middle.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tilt {
    /// The middle of the table, in the picture.
    pub centre: [f64; 2],
    /// Half its width and half its height, turned level.
    pub half: [f64; 2],
    /// How far it is slanted, in degrees as [`super::turned`] turns.
    pub angle: f64,
}

impl Tilt {
    /// Where the point `p` of the picture stands from the middle of the
    /// table turned level.
    fn level_of(&self, p: [f64; 2]) -> [f64; 2] {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let (dx, dy) = (p[0] - self.centre[0], p[1] - self.centre[1]);
        [dx * cos + dy * sin, dy * cos - dx * sin]
    }

    fn within(&self, [u, v]: [f64; 2]) -> bool {
        u.abs() <= self.half[0] && v.abs() <= self.half[1]
    }

    /// Where the point `p` of the picture stands once the table is turned
    /// level: none for a point beyond the table.
    pub fn levelled(&self, p: [f64; 2]) -> Option<[f64; 2]> {
        let at = self.level_of(p);
        self.within(at)
            .then(|| [self.centre[0] + at[0], self.centre[1] + at[1]])
    }

    /// Where the point `q` of the table turned level stands in the picture
    /// given: none for a point beyond the table.
    pub fn given(&self, q: [f64; 2]) -> Option<[f64; 2]> {
        let (u, v) = (q[0] - self.centre[0], q[1] - self.centre[1]);
        self.within([u, v]).then(|| {
            let (sin, cos) = self.angle.to_radians().sin_cos();
            [
                self.centre[0] + u * cos - v * sin,
                self.centre[1] + u * sin + v * cos,
            ]
        })
    }

    /// The pixels the table covers as it is drawn, and as it is turned
    /// level: `[x0, y0, x1, y1]`, within a picture of `width` by `height`.
    fn reach(&self, width: usize, height: usize, level: bool) -> [usize; 4] {
        let (sin, cos) = if level {
            (0.0, 1.0)
        } else {
            self.angle.to_radians().sin_cos()
        };
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let (u, v) = (u * self.half[0], v * self.half[1]);
            let (x, y) = (
                self.centre[0] + u * cos - v * sin,
                self.centre[1] + u * sin + v * cos,
            );
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        let clamp = |n: f64, most: usize| (n.max(0.0) as usize).min(most);
        [
            clamp(x0.floor(), width),
            clamp(y0.floor(), height),
            clamp(x1.ceil() + 1.0, width),
            clamp(y1.ceil() + 1.0, height),
        ]
    }
}

/// How much darker than the ground of a picture a pixel of a line is.
const DARK: i32 = 40;
/// How wide and high a stroke is, at least, in lines of text, to be
/// measured as a table: four lines of text wide and two high.
const LEAST_SIDES: [f64; 2] = [4.0, 2.0];
/// The most of its area a stroke covers to be a table's lines rather than
/// a filled area or a picture.
const MOST_COVERED: f64 = 0.3;
/// The share of a table's width or height a line reaches across, at least,
/// to be one of its rulings.
const ACROSS: f64 = 0.6;
/// The most pixels of a picture its tables are looked for in: each takes
/// five bytes while they are looked for.
const MOST_PIXELS: usize = 40_000_000;
/// The most pixels a stroke is measured for its angle by.
const MEASURED: usize = 100_000;
/// How far, in pixels, the box of a table reaches past its outer lines: the
/// lines drawn smooth spread into the pixels beside them.
const MARGIN: f64 = 2.0;

/// The ruled tables of a picture, level or slanted, and the strokes of
/// their lines.
pub(super) struct Tables {
    /// Each table, with how far it is slanted: 0 for one within
    /// [`MIN_SLANT`] of level.
    pub found: Vec<Tilt>,
    /// The stroke each pixel is of, as [`strokes`] gives it.
    labels: Vec<u32>,
    /// The strokes of the tables found, as `labels` names them.
    ruled: Vec<u32>,
}

impl Tables {
    /// The tables slanted by [`MIN_SLANT`] or more.
    pub fn slanted(&self) -> Vec<Tilt> {
        self.found
            .iter()
            .filter(|tilt| tilt.angle != 0.0)
            .copied()
            .collect()
    }

    /// The opaque BGRA `pixels` the tables were found in with the lines of
    /// the tables taken away: those pixels take the `ground`.
    pub fn without(&self, pixels: &[u8], ground: [u8; 3]) -> Vec<u8> {
        let mut out = pixels.to_vec();
        for (at, label) in self.labels.iter().enumerate() {
            if *label != 0 && self.ruled.contains(label) {
                out[at * 4..at * 4 + 3].copy_from_slice(&ground);
            }
        }
        out
    }
}

/// The ruled tables of a picture of `width` by `height` opaque BGRA
/// `pixels` whose lines of text are `em` high.
pub(super) fn tables(width: usize, height: usize, pixels: &[u8], em: f64) -> Tables {
    let mut tables = Tables {
        found: vec![],
        labels: vec![],
        ruled: vec![],
    };
    if width < 16
        || height < 16
        || width * height > MOST_PIXELS
        || pixels.len() < width * height * 4
        || em <= 0.0
    {
        return tables;
    }
    let dark = dark_pixels(width, height, pixels);
    let (labels, strokes) = strokes(width, height, &dark);
    for (n, stroke) in strokes.iter().enumerate() {
        let [x0, y0, x1, y1] = stroke.bounds;
        let (wide, high) = ((x1 - x0 + 1) as f64, (y1 - y0 + 1) as f64);
        if wide < LEAST_SIDES[0] * em
            || high < LEAST_SIDES[1] * em
            || stroke.count as f64 > MOST_COVERED * wide * high
            || (stroke.count as f64) < wide + high
        {
            continue;
        }
        // The pixels of the stroke from the middle of its box.
        let origin = [(x0 + x1 + 1) as f64 / 2.0, (y0 + y1 + 1) as f64 / 2.0];
        let label = n as u32 + 1;
        let mut points = Vec::with_capacity(stroke.count);
        for y in y0..=y1 {
            for x in x0..=x1 {
                if labels[y * width + x] == label {
                    points.push([x as f64 + 0.5 - origin[0], y as f64 + 0.5 - origin[1]]);
                }
            }
        }
        if let Some(tilt) = measured(&points, origin) {
            tables.found.push(tilt);
            tables.ruled.push(label);
        }
    }
    tables.labels = labels;
    tables
}

/// The tables drawn slanted in a picture of `width` by `height` opaque
/// BGRA `pixels` whose lines of text are `em` high: none where every table
/// is level, or within [`MIN_SLANT`] of it.
pub(super) fn find(width: usize, height: usize, pixels: &[u8], em: f64) -> Vec<Tilt> {
    tables(width, height, pixels, em).slanted()
}

/// The table the stroke of `points` (from `origin`, its middle in the
/// picture) draws, with how far it is slanted: none where it draws no
/// table.
fn measured(points: &[[f64; 2]], origin: [f64; 2]) -> Option<Tilt> {
    let every = points.len().div_ceil(MEASURED).max(1);
    let some: Vec<[f64; 2]> = points.iter().step_by(every).copied().collect();
    let reach = some
        .iter()
        .map(|[x, y]| x.abs() + y.abs())
        .fold(0.0, f64::max)
        .ceil() as usize
        + 2;
    let best = |angles: &mut dyn Iterator<Item = f64>| {
        angles
            .map(|angle| (gathered(&some, angle, reach), angle))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .expect("an angle")
    };
    let quarters = (MAX_SLANT * 4.0) as i32;
    let (_, coarse) = best(&mut (-quarters..=quarters).map(|quarter| f64::from(quarter) / 4.0));
    let (most, angle) = best(&mut (-5..=5).map(|part| coarse + f64::from(part) / 20.0));
    // Level, where it is within the least slant or gathers little more
    // than as it stands.
    let angle = if angle.abs() < MIN_SLANT || most < SLANT_GAIN * gathered(&some, 0.0, reach) {
        0.0
    } else {
        angle
    };
    // The stroke turned level: where each pixel stands along and across.
    let (sin, cos) = angle.to_radians().sin_cos();
    let level: Vec<[f64; 2]> = points
        .iter()
        .map(|[x, y]| [x * cos + y * sin, y * cos - x * sin])
        .collect();
    let (mut u0, mut v0, mut u1, mut v1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for [u, v] in &level {
        (u0, v0, u1, v1) = (u0.min(*u), v0.min(*v), u1.max(*u), v1.max(*v));
    }
    let rows = rulings(
        level.iter().map(|[u, v]| [u - u0, v - v0]),
        [u1 - u0, v1 - v0],
    );
    let columns = rulings(
        level.iter().map(|[u, v]| [v - v0, u - u0]),
        [v1 - v0, u1 - u0],
    );
    if rows < 2 || columns < 2 || (rows - 1) * (columns - 1) < 4 {
        return None;
    }
    let middle = [(u0 + u1) / 2.0, (v0 + v1) / 2.0];
    Some(Tilt {
        centre: [
            origin[0] + middle[0] * cos - middle[1] * sin,
            origin[1] + middle[0] * sin + middle[1] * cos,
        ],
        half: [(u1 - u0) / 2.0 + MARGIN, (v1 - v0) / 2.0 + MARGIN],
        angle,
    })
}

/// How much the rows and the columns gather the `points` (each from the
/// middle of their stroke, no further than `reach` along either side) with
/// them turned level from `angle`: each point shared between the two rows
/// it lies in and the two columns, the rows and columns smoothed, so that
/// one is no sharper for lying on whole pixels.
fn gathered(points: &[[f64; 2]], angle: f64, reach: usize) -> f64 {
    let (sin, cos) = angle.to_radians().sin_cos();
    let mut rows = vec![0.0f64; 2 * reach + 3];
    let mut columns = vec![0.0f64; 2 * reach + 3];
    let add = |lines: &mut Vec<f64>, at: f64| {
        let at = at + reach as f64;
        let low = at.floor();
        let part = at - low;
        lines[low as usize] += 1.0 - part;
        lines[low as usize + 1] += part;
    };
    for [dx, dy] in points {
        add(&mut rows, dy * cos - dx * sin);
        add(&mut columns, dx * cos + dy * sin);
    }
    let sharp = |lines: &[f64]| -> f64 {
        lines
            .windows(3)
            .map(|three| {
                let smooth = 0.25 * three[0] + 0.5 * three[1] + 0.25 * three[2];
                smooth * smooth
            })
            .sum()
    };
    sharp(&rows) + sharp(&columns)
}

/// How many lines reach across a stroke turned level, whose pixels stand
/// at `places` (along it and across it, from its first pixel each way, the
/// last at `span`): rows of pixels that, with those beside them, run on
/// unbroken for [`ACROSS`] of its length or more. Lines of boxes set side
/// by side are broken where the boxes are apart. Rows of one line, or of a
/// line drawn double, are one.
fn rulings(places: impl Iterator<Item = [f64; 2]>, span: [f64; 2]) -> usize {
    let (long, across) = (span[0].ceil() as usize + 1, span[1].ceil() as usize + 3);
    let mut drawn = vec![false; long * across];
    for [along, at] in places {
        let (along, at) = (
            (along.round() as usize).min(long - 1),
            (at.round() as usize + 1).min(across - 1),
        );
        drawn[at * long + along] = true;
    }
    let least = ACROSS * span[0];
    let mut lines = 0;
    let mut last = None;
    for i in 1..across - 1 {
        // The longest run along the row, over gaps of a pixel or two.
        let (mut run, mut most, mut gap) = (0usize, 0usize, 0usize);
        for along in 0..long {
            if (i - 1..=i + 1).any(|row| drawn[row * long + along]) {
                run += gap + 1;
                gap = 0;
                most = most.max(run);
            } else if run > 0 && gap < 2 {
                gap += 1;
            } else {
                (run, gap) = (0, 0);
            }
        }
        if most as f64 >= least {
            if last.is_none_or(|at| i > at + 2) {
                lines += 1;
            }
            last = Some(i);
        }
    }
    lines
}

/// Whether each pixel of a picture is drawn on: darker than the shade most
/// of the picture has, or lighter on a dark ground, by [`DARK`].
fn dark_pixels(width: usize, height: usize, pixels: &[u8]) -> Vec<bool> {
    let luma = |p: &[u8; 4]| {
        ((114 * u32::from(p[0]) + 587 * u32::from(p[1]) + 299 * u32::from(p[2])) / 1000) as i32
    };
    let all = &pixels.as_chunks::<4>().0[..width * height];
    let mut shades = [0usize; 256];
    for p in all {
        shades[luma(p) as usize] += 1;
    }
    let ground = (0..256).max_by_key(|shade| shades[*shade]).unwrap_or(255) as i32;
    all.iter()
        .map(|p| {
            if ground >= 128 {
                luma(p) < ground - DARK
            } else {
                luma(p) > ground + DARK
            }
        })
        .collect()
}

/// The pixels of one stroke: those drawn on that touch, side by side or at
/// a corner.
struct Stroke {
    /// `[x0, y0, x1, y1]`, the last pixels within.
    bounds: [usize; 4],
    count: usize,
}

/// The strokes of the pixels `dark` marks, and the stroke each pixel is of:
/// its index in them and one, 0 for a pixel not drawn on.
fn strokes(width: usize, height: usize, dark: &[bool]) -> (Vec<u32>, Vec<Stroke>) {
    let mut labels = vec![0u32; width * height];
    let mut strokes = vec![];
    let mut stack = vec![];
    for start in 0..width * height {
        if !dark[start] || labels[start] != 0 {
            continue;
        }
        let label = strokes.len() as u32 + 1;
        let mut stroke = Stroke {
            bounds: [start % width, start / width, start % width, start / width],
            count: 0,
        };
        labels[start] = label;
        stack.push(start);
        while let Some(at) = stack.pop() {
            let (x, y) = (at % width, at / width);
            stroke.count += 1;
            let b = &mut stroke.bounds;
            *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
            for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                    let next = ny * width + nx;
                    if dark[next] && labels[next] == 0 {
                        labels[next] = label;
                        stack.push(next);
                    }
                }
            }
        }
        strokes.push(stroke);
    }
    (labels, strokes)
}

/// The picture of `width` by `height` opaque BGRA `pixels` with each of the
/// `tilts` turned level where it stands: what the table covered as drawn
/// takes the `ground`, and the table is drawn level over it.
pub(super) fn level(
    width: usize,
    height: usize,
    pixels: &[u8],
    tilts: &[Tilt],
    ground: [u8; 3],
) -> Vec<u8> {
    let mut out = pixels.to_vec();
    for tilt in tilts {
        let [x0, y0, x1, y1] = tilt.reach(width, height, false);
        for y in y0..y1 {
            for x in x0..x1 {
                if tilt.within(tilt.level_of([x as f64 + 0.5, y as f64 + 0.5])) {
                    out[(y * width + x) * 4..][..3].copy_from_slice(&ground);
                }
            }
        }
        let [x0, y0, x1, y1] = tilt.reach(width, height, true);
        for y in y0..y1 {
            for x in x0..x1 {
                if let Some(from) = tilt.given([x as f64 + 0.5, y as f64 + 0.5]) {
                    let shade = super::sampled(
                        width,
                        height,
                        pixels,
                        [from[0] - 0.5, from[1] - 0.5],
                        ground,
                    );
                    out[(y * width + x) * 4..][..3].copy_from_slice(&shade);
                }
            }
        }
    }
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::{Tilt, find, level};

    /// A white picture of `width` by `height` with the lines of a table of
    /// `columns` by `rows` cells, each `cell` wide and high, drawn about
    /// `centre` and `angle` degrees off level as [`super::super::turned`]
    /// turns, and short level strokes standing for the letters of a text.
    pub(in crate::ocr) fn table_picture(
        (width, height): (usize, usize),
        centre: [f64; 2],
        (columns, rows): (usize, usize),
        cell: [f64; 2],
        angle: f64,
    ) -> Vec<u8> {
        let mut pixels = vec![255u8; width * height * 4];
        let (sin, cos) = angle.to_radians().sin_cos();
        let half = [columns as f64 * cell[0] / 2.0, rows as f64 * cell[1] / 2.0];
        for y in 0..height {
            for x in 0..width {
                let (dx, dy) = (x as f64 + 0.5 - centre[0], y as f64 + 0.5 - centre[1]);
                let (u, v) = (dx * cos + dy * sin + half[0], dy * cos - dx * sin + half[1]);
                if !(-1.0..=2.0 * half[0] + 1.0).contains(&u)
                    || !(-1.0..=2.0 * half[1] + 1.0).contains(&v)
                {
                    continue;
                }
                let near = |at: f64, step: f64| {
                    let off = at.rem_euclid(step);
                    off < 1.0 || off > step - 1.0
                };
                if near(u, cell[0]) || near(v, cell[1]) {
                    pixels[(y * width + x) * 4..][..3].fill(0);
                }
            }
        }
        // Letters of a line of text along the top: strokes 8 high apart.
        for n in 0..30 {
            for y in 10..18 {
                for x in 10 + 12 * n..16 + 12 * n {
                    if x < width {
                        pixels[(y * width + x) * 4..][..3].fill(0);
                    }
                }
            }
        }
        pixels
    }

    #[test]
    fn a_table_drawn_slanted_is_found_with_its_angle_and_box() {
        for angle in [2.0, -3.5, 5.0] {
            let pixels = table_picture((700, 500), [350.0, 280.0], (4, 5), [120.0, 50.0], angle);
            let tilts = find(700, 500, &pixels, 12.0);
            assert_eq!(tilts.len(), 1, "{angle}: {tilts:?}");
            let tilt = tilts[0];
            assert!((tilt.angle - angle).abs() <= 0.1, "{angle}: {tilt:?}");
            assert!((tilt.centre[0] - 350.0).abs() <= 2.0, "{angle}: {tilt:?}");
            assert!((tilt.centre[1] - 280.0).abs() <= 2.0, "{angle}: {tilt:?}");
            assert!((tilt.half[0] - 242.0).abs() <= 3.0, "{angle}: {tilt:?}");
            assert!((tilt.half[1] - 127.0).abs() <= 3.0, "{angle}: {tilt:?}");
        }
    }

    #[test]
    fn a_level_table_and_lines_that_draw_no_table_are_left() {
        let pixels = table_picture((700, 500), [350.0, 280.0], (4, 5), [120.0, 50.0], 0.0);
        assert!(find(700, 500, &pixels, 12.0).is_empty());
        let pixels = table_picture((700, 500), [350.0, 280.0], (4, 5), [120.0, 50.0], 0.2);
        assert!(find(700, 500, &pixels, 12.0).is_empty());
        // Two boxes joined by a line, slanted: a diagram, not a table.
        let (width, height) = (700usize, 400usize);
        let mut pixels = vec![255u8; width * height * 4];
        let (sin, cos) = 3.0f64.to_radians().sin_cos();
        for y in 0..height {
            for x in 0..width {
                let (dx, dy) = (x as f64 - 350.0, y as f64 - 200.0);
                let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
                let outline = |u0: f64, u1: f64| {
                    let inside = (u0 - 1.0..=u1 + 1.0).contains(&u) && (-61.0..=61.0).contains(&v);
                    inside
                        && ((u - u0).abs() < 1.0
                            || (u - u1).abs() < 1.0
                            || (v + 60.0).abs() < 1.0
                            || (v - 60.0).abs() < 1.0)
                };
                let joining = (-100.0..=100.0).contains(&u) && v.abs() < 1.0;
                if outline(-300.0, -100.0) || outline(100.0, 300.0) || joining {
                    pixels[(y * width + x) * 4..][..3].fill(0);
                }
            }
        }
        assert!(find(width, height, &pixels, 12.0).is_empty());
    }

    #[test]
    fn a_table_turned_level_is_ruled_along_the_rows_and_columns_of_pixels() {
        let (width, height) = (700usize, 500usize);
        let pixels = table_picture((width, height), [350.0, 280.0], (4, 5), [120.0, 50.0], 2.5);
        // Slanted, no line of the table is found along a row of pixels. A
        // line two pixels thick is found along each: those within two
        // pixels of each other are one.
        let level_rules = |pixels: &[u8]| {
            let mut at: Vec<f64> = super::super::pixel_rules(width, height, pixels, 12.0)
                .into_iter()
                .filter(|rule| rule.level && rule.to - rule.from > 400.0)
                .map(|rule| rule.at)
                .collect();
            at.sort_by(f64::total_cmp);
            at.iter()
                .enumerate()
                .filter(|(i, a)| *i == 0 || **a - at[i - 1] > 2.0)
                .count()
        };
        assert_eq!(level_rules(&pixels), 0);
        let tilts = find(width, height, &pixels, 12.0);
        let levelled = level(width, height, &pixels, &tilts, [255, 255, 255]);
        assert_eq!(level_rules(&levelled), 6);
        // The text beside the table stays as it is drawn.
        assert_eq!(levelled[(14 * width + 12) * 4], 0);
        assert!(find(width, height, &levelled, 12.0).is_empty());
    }

    #[test]
    fn a_point_of_a_table_turned_level_is_told_back_where_it_stands() {
        let tilt = Tilt {
            centre: [300.0, 200.0],
            half: [100.0, 50.0],
            angle: 4.0,
        };
        let drawn = [380.0, 230.0];
        let level = tilt.levelled(drawn).unwrap();
        let back = tilt.given(level).unwrap();
        assert!((back[0] - drawn[0]).abs() < 1e-9 && (back[1] - drawn[1]).abs() < 1e-9);
        assert!(tilt.levelled([450.0, 200.0]).is_none());
        assert!(tilt.given([300.0, 260.0]).is_none());
    }
}
