//! What an enhanced metafile draws: the outlines, lines and strings of its
//! records, as Windows would draw them, without drawing them. A picture
//! pasted from Excel, PowerPoint or Visio is kept as such records: its
//! boxes and lines are given, not to be made out among pixels.
//!
//! The records of GDI are read: polygons, lines, rectangles, ellipses,
//! paths and text, placed by the window, the viewport and the world
//! transform as they stand at each. A metafile drawn by GDI+ records
//! alone, or with glyph numbers for text, gives nothing here.
use super::{
    graph::Label,
    records::{Drawn, Outline, Stroke},
};
use std::collections::BTreeMap;

/// A transform: `[a, b, c, d, e, f]` taking `(x, y)` to
/// `(a x + c y + e, b x + d y + f)`.
type Matrix = [f64; 6];

const SAME: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `first`, then `second`.
fn then(first: Matrix, second: Matrix) -> Matrix {
    [
        second[0] * first[0] + second[2] * first[1],
        second[1] * first[0] + second[3] * first[1],
        second[0] * first[2] + second[2] * first[3],
        second[1] * first[2] + second[3] * first[3],
        second[0] * first[4] + second[2] * first[5] + second[4],
        second[1] * first[4] + second[3] * first[5] + second[5],
    ]
}

/// What a pen, a brush or a font is, as far as it matters here: the colour
/// a pen draws or a brush fills with (none for a null one), the height of
/// a font.
#[derive(Clone, Copy)]
enum Object {
    Pen(Option<[u8; 3]>),
    Brush(Option<[u8; 3]>),
    Font(f64),
}

/// The state records draw in.
#[derive(Clone)]
struct State {
    world: Matrix,
    window: [f64; 4],
    viewport: [f64; 4],
    scaled: bool,
    pen: Option<[u8; 3]>,
    brush: Option<[u8; 3]>,
    font: f64,
    align: u32,
    at: [f64; 2],
}

impl State {
    /// Where a point of a record lies on the device.
    fn put(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let w = self.world;
        let (x, y) = (w[0] * x + w[2] * y + w[4], w[1] * x + w[3] * y + w[5]);
        if !self.scaled {
            return [x, y];
        }
        let scale = |n: f64, origin: f64, extent: f64, to_origin: f64, to_extent: f64| {
            if extent == 0.0 {
                n
            } else {
                (n - origin) * to_extent / extent + to_origin
            }
        };
        [
            scale(
                x,
                self.window[0],
                self.window[2],
                self.viewport[0],
                self.viewport[2],
            ),
            scale(
                y,
                self.window[1],
                self.window[3],
                self.viewport[1],
                self.viewport[3],
            ),
        ]
    }
}

/// A figure of a path: its points, and whether it is closed.
type Figure = (Vec<[f64; 2]>, bool);

fn colour(reference: u32) -> [u8; 3] {
    [
        reference as u8,
        (reference >> 8) as u8,
        (reference >> 16) as u8,
    ]
}

/// What a metafile draws, in the pixels of a picture of `size` drawn from
/// it; none for what is no enhanced metafile.
pub(crate) fn read(bytes: &[u8], size: [f64; 2]) -> Option<Drawn> {
    let u32_at = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let i32_at = |at: usize| u32_at(at).map(|n| n as i32);
    let i16_at = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
    };
    let f32_at = |at: usize| u32_at(at).map(f32::from_bits);
    if u32_at(0)? != 1 || bytes.get(40..44)? != b" EMF" {
        return None;
    }
    // The frame, in device units: what the picture is drawn to fill.
    let frame: Vec<f64> = (0..4)
        .filter_map(|i| i32_at(24 + 4 * i))
        .map(f64::from)
        .collect();
    let bounds: Vec<f64> = (0..4)
        .filter_map(|i| i32_at(8 + 4 * i))
        .map(f64::from)
        .collect();
    let (device, millimetres) = (
        [f64::from(i32_at(72)?), f64::from(i32_at(76)?)],
        [f64::from(i32_at(80)?), f64::from(i32_at(84)?)],
    );
    let framed =
        millimetres[0] > 0.0 && millimetres[1] > 0.0 && frame[2] > frame[0] && frame[3] > frame[1];
    let area = if framed {
        [
            frame[0] / 100.0 * device[0] / millimetres[0],
            frame[1] / 100.0 * device[1] / millimetres[1],
            frame[2] / 100.0 * device[0] / millimetres[0],
            frame[3] / 100.0 * device[1] / millimetres[1],
        ]
    } else {
        [bounds[0], bounds[1], bounds[2] + 1.0, bounds[3] + 1.0]
    };
    if area[2] <= area[0] || area[3] <= area[1] {
        return None;
    }
    let pixel = |[x, y]: [f64; 2]| {
        [
            (x - area[0]) / (area[2] - area[0]) * size[0],
            (y - area[1]) / (area[3] - area[1]) * size[1],
        ]
    };

    let mut state = State {
        world: SAME,
        window: [0.0, 0.0, 1.0, 1.0],
        viewport: [0.0, 0.0, 1.0, 1.0],
        scaled: false,
        pen: Some([0, 0, 0]),
        brush: Some([255, 255, 255]),
        font: 12.0,
        align: 0,
        at: [0.0, 0.0],
    };
    let mut saved: Vec<State> = vec![];
    let mut objects: BTreeMap<u32, Object> = BTreeMap::new();
    let mut drawn = Drawn::default();
    // The path being made, in device units: its figures, each with whether
    // it is closed.
    let mut path: Option<Vec<Figure>> = None;
    let mut made: Vec<Figure> = vec![];
    let mut lines = 0;

    /// Points along the curves through `points`: each three after the
    /// first are two control points and an end.
    fn curved(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
        let Some(first) = points.first() else {
            return vec![];
        };
        let mut out = vec![*first];
        let mut from = *first;
        for group in points[1..].as_chunks::<3>().0 {
            for step in 1..=8 {
                let t = f64::from(step) / 8.0;
                let u = 1.0 - t;
                out.push([0, 1].map(|i| {
                    u * u * u * from[i]
                        + 3.0 * u * u * t * group[0][i]
                        + 3.0 * u * t * t * group[1][i]
                        + t * t * t * group[2][i]
                }));
            }
            from = group[2];
        }
        out
    }

    let mut at = 0;
    while let (Some(kind), Some(length)) = (u32_at(at), u32_at(at + 4)) {
        let length = length as usize;
        if length < 8 || at + length > bytes.len() {
            break;
        }
        let body = at + 8;
        let point32 = |offset: usize| -> Option<[f64; 2]> {
            Some([f64::from(i32_at(offset)?), f64::from(i32_at(offset + 4)?)])
        };
        // The points of a record of many: 32 bits or 16 a number.
        let points = |from: usize, count: usize, short: bool| -> Vec<[f64; 2]> {
            let step = if short { 4 } else { 8 };
            if count > (at + length).saturating_sub(from) / step {
                return vec![];
            }
            (0..count)
                .filter_map(|n| {
                    if short {
                        Some([
                            f64::from(i16_at(from + 4 * n)?),
                            f64::from(i16_at(from + 4 * n + 2)?),
                        ])
                    } else {
                        point32(from + 8 * n)
                    }
                })
                .collect()
        };
        let placed = |state: &State, points: &[[f64; 2]]| -> Vec<[f64; 2]> {
            points.iter().map(|p| state.put(*p)).collect()
        };
        // A figure drawn at once: an outline when closed, else a line.
        let figure = |state: &State,
                      path: &mut Option<Vec<Figure>>,
                      drawn: &mut Drawn,
                      points: Vec<[f64; 2]>,
                      closed: bool,
                      geometry: Option<&'static str>| {
            if points.len() < 2 {
                return;
            }
            if let Some(path) = path {
                path.push((points, closed));
            } else if closed {
                if state.brush.is_some() || state.pen.is_some() {
                    drawn.outlines.push(Outline {
                        points: points.into_iter().map(pixel).collect(),
                        fill: state.brush,
                        line: state.pen,
                        geometry,
                    });
                }
            } else if state.pen.is_some() {
                drawn.strokes.push(Stroke {
                    points: points.into_iter().map(pixel).collect(),
                    heads: [false, false],
                });
            }
        };
        // A line on from where the pen is.
        let onward = |state: &mut State,
                      path: &mut Option<Vec<Figure>>,
                      drawn: &mut Drawn,
                      device: Vec<[f64; 2]>,
                      to: [f64; 2]| {
            if let Some(path) = path {
                match path.last_mut() {
                    Some((points, false)) => points.extend(device),
                    _ => {
                        let mut points = vec![state.put(state.at)];
                        points.extend(device);
                        path.push((points, false));
                    }
                }
            } else if state.pen.is_some() {
                let mut points = vec![pixel(state.put(state.at))];
                points.extend(device.into_iter().map(pixel));
                drawn.strokes.push(Stroke {
                    points,
                    heads: [false, false],
                });
            }
            state.at = to;
        };
        match kind {
            // Window and viewport.
            9..=12 => {
                if let Some(p) = point32(body) {
                    let (area, first) = match kind {
                        9 => (&mut state.window, 2),
                        10 => (&mut state.window, 0),
                        11 => (&mut state.viewport, 2),
                        _ => (&mut state.viewport, 0),
                    };
                    area[first] = p[0];
                    area[first + 1] = p[1];
                }
            }
            // The mapping mode: with extents (isotropic 7, anisotropic 8)
            // or a pixel a unit.
            17 => state.scaled = matches!(u32_at(body), Some(7 | 8)),
            22 => state.align = u32_at(body).unwrap_or(0),
            27 => {
                if let Some(p) = point32(body) {
                    state.at = p;
                    if let Some(path) = &mut path {
                        path.push((vec![state.put(p)], false));
                    }
                }
            }
            33 => saved.push(state.clone()),
            34 => {
                // Back as many as it says: -1 the last saved.
                let back = i32_at(body).unwrap_or(-1);
                let keep = if back < 0 {
                    saved.len().saturating_sub(back.unsigned_abs() as usize)
                } else {
                    (back as usize).saturating_sub(1)
                };
                if keep < saved.len() {
                    state = saved[keep].clone();
                    saved.truncate(keep);
                }
            }
            35 | 36 => {
                let given: Vec<f64> = (0..6)
                    .filter_map(|i| f32_at(body + 4 * i))
                    .map(f64::from)
                    .collect();
                if let [a, b, c, d, e, f] = given[..] {
                    let given = [a, b, c, d, e, f];
                    state.world = match (kind, u32_at(body + 24)) {
                        (35, _) | (36, Some(4)) => given,
                        (36, Some(1)) => SAME,
                        // Before the world transform, or after it.
                        (36, Some(2)) => then(given, state.world),
                        (36, Some(3)) => then(state.world, given),
                        _ => state.world,
                    };
                }
            }
            37 => {
                if let Some(handle) = u32_at(body) {
                    let object = if handle & 0x8000_0000 != 0 {
                        match handle & 0x7fff_ffff {
                            0 => Some(Object::Brush(Some([255, 255, 255]))),
                            1 => Some(Object::Brush(Some([192, 192, 192]))),
                            2 => Some(Object::Brush(Some([128, 128, 128]))),
                            3 => Some(Object::Brush(Some([64, 64, 64]))),
                            4 => Some(Object::Brush(Some([0, 0, 0]))),
                            5 => Some(Object::Brush(None)),
                            6 => Some(Object::Pen(Some([255, 255, 255]))),
                            7 => Some(Object::Pen(Some([0, 0, 0]))),
                            8 => Some(Object::Pen(None)),
                            _ => None,
                        }
                    } else {
                        objects.get(&handle).copied()
                    };
                    match object {
                        Some(Object::Pen(pen)) => state.pen = pen,
                        Some(Object::Brush(brush)) => state.brush = brush,
                        Some(Object::Font(height)) => state.font = height,
                        None => {}
                    }
                }
            }
            // A pen: its style (5 none), its width, its colour.
            38 => {
                if let (Some(handle), Some(style), Some(reference)) =
                    (u32_at(body), u32_at(body + 4), u32_at(body + 16))
                {
                    let pen = (style & 0xf != 5).then(|| colour(reference));
                    objects.insert(handle, Object::Pen(pen));
                }
            }
            95 => {
                if let (Some(handle), Some(style), Some(reference)) =
                    (u32_at(body), u32_at(body + 20), u32_at(body + 32))
                {
                    let pen = (style & 0xf != 5).then(|| colour(reference));
                    objects.insert(handle, Object::Pen(pen));
                }
            }
            // A brush: its style (1 none), its colour.
            39 => {
                if let (Some(handle), Some(style), Some(reference)) =
                    (u32_at(body), u32_at(body + 4), u32_at(body + 8))
                {
                    let brush = (style != 1).then(|| colour(reference));
                    objects.insert(handle, Object::Brush(brush));
                }
            }
            40 => {
                if let Some(handle) = u32_at(body) {
                    objects.remove(&handle);
                }
            }
            82 => {
                if let (Some(handle), Some(height)) = (u32_at(body), i32_at(body + 4)) {
                    objects.insert(handle, Object::Font(f64::from(height).abs()));
                }
            }
            // An ellipse, a rectangle, one with rounded corners: its box.
            42..=44 => {
                if let (Some(from), Some(to)) = (point32(body), point32(body + 8)) {
                    let level = state.world[1].abs() < 1e-9 && state.world[2].abs() < 1e-9;
                    let (points, geometry): (Vec<[f64; 2]>, _) = if kind == 42 {
                        let (cx, cy) = ((from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0);
                        let (rx, ry) = ((to[0] - from[0]) / 2.0, (to[1] - from[1]) / 2.0);
                        (
                            (0..32)
                                .map(|n| {
                                    let t = f64::from(n) * std::f64::consts::TAU / 32.0;
                                    [cx + rx * t.cos(), cy + ry * t.sin()]
                                })
                                .collect(),
                            "ellipse",
                        )
                    } else {
                        (
                            vec![from, [to[0], from[1]], to, [from[0], to[1]]],
                            if kind == 44 { "roundRect" } else { "rect" },
                        )
                    };
                    let points = placed(&state, &points);
                    figure(
                        &state,
                        &mut path,
                        &mut drawn,
                        points,
                        true,
                        level.then_some(geometry),
                    );
                }
            }
            54 => {
                if let Some(p) = point32(body) {
                    let device = vec![state.put(p)];
                    onward(&mut state, &mut path, &mut drawn, device, p);
                }
            }
            // Curves, a polygon, a line, through points of 32 or 16 bits.
            2 | 3 | 4 | 5 | 6 | 85 | 86 | 87 | 88 | 89 => {
                let short = kind >= 85;
                let count = u32_at(body + 16).unwrap_or(0) as usize;
                let given = points(body + 20, count, short);
                let base = if short { kind - 83 } else { kind };
                match base {
                    2 => {
                        let device = placed(&state, &curved(&given));
                        figure(&state, &mut path, &mut drawn, device, false, None);
                    }
                    3 => {
                        let device = placed(&state, &given);
                        figure(&state, &mut path, &mut drawn, device, true, None);
                    }
                    4 => {
                        let device = placed(&state, &given);
                        figure(&state, &mut path, &mut drawn, device, false, None);
                    }
                    5 | 6 => {
                        if let Some(to) = given.last().copied() {
                            let through = if base == 5 {
                                let mut all = vec![state.at];
                                all.extend(given);
                                curved(&all).split_off(1)
                            } else {
                                given
                            };
                            let device = placed(&state, &through);
                            onward(&mut state, &mut path, &mut drawn, device, to);
                        }
                    }
                    _ => {}
                }
            }
            // Several lines or polygons in one record.
            7 | 8 | 90 | 91 => {
                let short = kind >= 90;
                let several = u32_at(body + 16).unwrap_or(0) as usize;
                let total = u32_at(body + 20).unwrap_or(0) as usize;
                if several <= length / 4 {
                    let counts: Vec<usize> = (0..several)
                        .filter_map(|n| u32_at(body + 24 + 4 * n))
                        .map(|n| n as usize)
                        .collect();
                    let all = points(body + 24 + 4 * several, total, short);
                    let mut from = 0;
                    for count in counts {
                        if from + count > all.len() {
                            break;
                        }
                        let device = placed(&state, &all[from..from + count]);
                        let closed = matches!(kind, 8 | 91);
                        figure(&state, &mut path, &mut drawn, device, closed, None);
                        from += count;
                    }
                }
            }
            59 => path = Some(vec![]),
            60 => made = path.take().unwrap_or_default(),
            61 => {
                if let Some((_, closed)) = path.as_mut().and_then(|path| path.last_mut()) {
                    *closed = true;
                }
            }
            66 => {
                path = None;
                made.clear();
            }
            // The path filled (62), filled and drawn (63) or drawn (64).
            62..=64 => {
                for (points, closed) in std::mem::take(&mut made) {
                    if points.len() < 2 {
                        continue;
                    }
                    let points: Vec<[f64; 2]> = points.into_iter().map(pixel).collect();
                    if kind != 64 || closed {
                        let fill = if kind == 64 { None } else { state.brush };
                        let line = if kind == 62 { None } else { state.pen };
                        if (fill.is_some() || line.is_some()) && points.len() >= 3 {
                            drawn.outlines.push(Outline {
                                points,
                                fill,
                                line,
                                geometry: None,
                            });
                        }
                    } else if state.pen.is_some() {
                        drawn.strokes.push(Stroke {
                            points,
                            heads: [false, false],
                        });
                    }
                }
            }
            // A string of 16-bit letters: where it starts, how many
            // letters, where they stand in the record, how it is written
            // (16: glyph numbers, not letters) and how far each letter is
            // from the next.
            84 => {
                let text = (|| {
                    let reference = point32(body + 28)?;
                    let count = u32_at(body + 36)? as usize;
                    let offset = u32_at(body + 40)? as usize;
                    let options = u32_at(body + 44)?;
                    let spacing = u32_at(body + 64)? as usize;
                    if options & 0x10 != 0 || count == 0 || offset + 2 * count > length {
                        return None;
                    }
                    let units: Vec<u16> = (0..count)
                        .filter_map(|n| i16_at(at + offset + 2 * n))
                        .map(|n| n as u16)
                        .collect();
                    let text = String::from_utf16_lossy(&units);
                    let width = if spacing != 0 && spacing + 4 * count <= length {
                        (0..count)
                            .filter_map(|n| u32_at(at + spacing + 4 * n))
                            .map(f64::from)
                            .sum()
                    } else {
                        text.chars()
                            .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
                            .sum::<f64>()
                            * state.font
                    };
                    Some((reference, text, width))
                })();
                if let Some((reference, text, width)) = text
                    && !text.trim().is_empty()
                {
                    // From where the pen is, where the alignment says so.
                    let [x, y] = if state.align & 1 != 0 {
                        state.at
                    } else {
                        reference
                    };
                    let left = match state.align & 6 {
                        6 => x - width / 2.0,
                        2 => x - width,
                        _ => x,
                    };
                    let top = match state.align & 24 {
                        24 => y - 0.8 * state.font,
                        8 => y - state.font,
                        _ => y,
                    };
                    let corners = [
                        [left, top],
                        [left + width, top],
                        [left, top + state.font],
                        [left + width, top + state.font],
                    ]
                    .map(|p| pixel(state.put(p)));
                    lines += 1;
                    drawn.labels.push(Label {
                        text: text.trim().to_owned(),
                        bounds: corners.iter().fold(
                            [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
                            |b, p| {
                                [
                                    b[0].min(p[0]),
                                    b[1].min(p[1]),
                                    b[2].max(p[0]),
                                    b[3].max(p[1]),
                                ]
                            },
                        ),
                        line: lines,
                    });
                }
            }
            // The end of the metafile.
            14 => break,
            _ => {}
        }
        at += length;
    }
    Some(drawn)
}
