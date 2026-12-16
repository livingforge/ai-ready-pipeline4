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

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Option<[u8; 3]> = Some([255, 0, 0]);
    const BLUE: Option<[u8; 3]> = Some([0, 0, 255]);
    const BLACK: Option<[u8; 3]> = Some([0, 0, 0]);
    const WHITE: Option<[u8; 3]> = Some([255, 255, 255]);

    fn ints(values: &[i32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn record(kind: u32, body: &[u8]) -> Vec<u8> {
        let mut bytes = kind.to_le_bytes().to_vec();
        bytes.extend(u32::try_from(8 + body.len()).unwrap().to_le_bytes());
        bytes.extend(body);
        bytes
    }

    /// A header with the bounds `bounds`, the frame `frame` (hundredths of a
    /// millimetre) and a device `device` pixels and `millimetres` large.
    fn header(
        bounds: [i32; 4],
        frame: [i32; 4],
        device: [i32; 2],
        millimetres: [i32; 2],
    ) -> Vec<u8> {
        let mut body = ints(&bounds);
        body.extend(ints(&frame));
        body.extend(b" EMF");
        body.resize(64, 0);
        body.extend(ints(&device));
        body.extend(ints(&millimetres));
        record(1, &body)
    }

    fn ended(mut bytes: Vec<u8>, records: &[Vec<u8>]) -> Vec<u8> {
        for r in records {
            bytes.extend(r);
        }
        bytes.extend(record(14, &[0; 12]));
        bytes
    }

    /// A metafile of `records` whose bounds are 100 units square, unframed.
    fn metafile(records: &[Vec<u8>]) -> Vec<u8> {
        ended(header([0, 0, 99, 99], [0; 4], [0, 0], [0, 0]), records)
    }

    /// What `records` draw in a picture a pixel a unit.
    fn draw(records: &[Vec<u8>]) -> Drawn {
        read(&metafile(records), [100.0, 100.0]).unwrap()
    }

    fn rect(kind: u32, [l, t, r, b]: [i32; 4]) -> Vec<u8> {
        record(kind, &ints(&[l, t, r, b]))
    }

    fn select(handle: u32) -> Vec<u8> {
        record(37, &handle.to_le_bytes())
    }

    fn pen(handle: i32, style: i32, reference: i32) -> Vec<u8> {
        record(38, &ints(&[handle, style, 1, 0, reference]))
    }

    fn brush(handle: i32, style: i32, reference: i32) -> Vec<u8> {
        record(39, &ints(&[handle, style, reference, 0]))
    }

    fn move_to(x: i32, y: i32) -> Vec<u8> {
        record(27, &ints(&[x, y]))
    }

    fn line_to(x: i32, y: i32) -> Vec<u8> {
        record(54, &ints(&[x, y]))
    }

    /// A record of `count` points of 16 bits, `points` given.
    fn short_points(kind: u32, count: i32, points: &[[i16; 2]]) -> Vec<u8> {
        let mut body = ints(&[0, 0, 0, 0, count]);
        body.extend(points.iter().flatten().flat_map(|n| n.to_le_bytes()));
        record(kind, &body)
    }

    fn world(kind: u32, m: [f32; 6], mode: u32) -> Vec<u8> {
        let mut body: Vec<u8> = m.iter().flat_map(|n| n.to_le_bytes()).collect();
        body.extend(mode.to_le_bytes());
        record(kind, &body)
    }

    /// A string of 16-bit letters at `at`, with the advances `advances`
    /// where any are given.
    fn text(at: [i32; 2], text: &str, options: i32, advances: &[i32]) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut string: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        string.resize(string.len().next_multiple_of(4), 0);
        let offset = 8 + 68;
        let spacing = if advances.is_empty() {
            0
        } else {
            offset + string.len()
        };
        let mut body = vec![0; 28];
        body.extend(ints(&[
            at[0],
            at[1],
            i32::try_from(units.len()).unwrap(),
            i32::try_from(offset).unwrap(),
            options,
            0,
            0,
            0,
            0,
            i32::try_from(spacing).unwrap(),
        ]));
        body.extend(string);
        body.extend(ints(advances));
        record(84, &body)
    }

    fn bounds(points: &[[f64; 2]]) -> [f64; 4] {
        points
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
                [
                    b[0].min(p[0]),
                    b[1].min(p[1]),
                    b[2].max(p[0]),
                    b[3].max(p[1]),
                ]
            })
    }

    fn close(a: [f64; 4], b: [f64; 4]) -> bool {
        (0..4).all(|i| (a[i] - b[i]).abs() < 1e-9)
    }

    type Colour = Option<[u8; 3]>;

    fn paints(drawn: &Drawn) -> Vec<(Colour, Colour)> {
        drawn.outlines.iter().map(|o| (o.fill, o.line)).collect()
    }

    #[test]
    fn what_is_no_enhanced_metafile_gives_nothing() {
        assert!(read(&[], [100.0, 100.0]).is_none());
        let good = metafile(&[]);
        assert!(read(&good, [100.0, 100.0]).is_some());
        let mut unsigned = good.clone();
        unsigned[40..44].copy_from_slice(b" WMF");
        assert!(read(&unsigned, [100.0, 100.0]).is_none());
        let mut other = good.clone();
        other[0] = 2;
        assert!(read(&other, [100.0, 100.0]).is_none());
        // A header cut short of the device it was made on.
        assert!(read(&good[..60], [100.0, 100.0]).is_none());
        // Bounds of no area, and no frame to fall back on.
        let empty = header([0, 0, -1, 5], [0; 4], [0, 0], [0, 0]);
        assert!(read(&empty, [100.0, 100.0]).is_none());
    }

    #[test]
    fn boxes_are_white_with_a_black_outline_and_scaled_to_the_picture() {
        let records = [
            rect(43, [10, 20, 30, 40]),
            rect(44, [0, 0, 10, 10]),
            rect(42, [0, 0, 20, 10]),
        ];
        let drawn = read(&metafile(&records), [200.0, 50.0]).unwrap();
        let shapes: Vec<_> = drawn
            .outlines
            .iter()
            .map(|o| (o.geometry, o.fill, o.line, o.points.len()))
            .collect();
        assert_eq!(
            shapes,
            [
                (Some("rect"), WHITE, BLACK, 4),
                (Some("roundRect"), WHITE, BLACK, 4),
                (Some("ellipse"), WHITE, BLACK, 32)
            ]
        );
        assert_eq!(
            drawn.outlines[0].points,
            [[20.0, 10.0], [60.0, 10.0], [60.0, 20.0], [20.0, 20.0]]
        );
        // The ellipse keeps to its box.
        let b = bounds(&drawn.outlines[2].points);
        assert!(close(b, [0.0, 0.0, 40.0, 5.0]), "{b:?}");
    }

    /// The frame, in hundredths of a millimetre, says what the picture
    /// fills: a device of 1000 pixels in 100 millimetres has 10 a
    /// millimetre, so a frame from 10 mm to 20 mm is units 100 to 200.
    #[test]
    fn the_frame_in_hundredths_of_a_millimetre_places_the_picture() {
        let framed = ended(
            header(
                [0, 0, 9, 9],
                [1000, 0, 2000, 1000],
                [1000, 1000],
                [100, 100],
            ),
            &[rect(43, [110, 20, 130, 40])],
        );
        let drawn = read(&framed, [100.0, 100.0]).unwrap();
        assert_eq!(
            drawn.outlines[0].points,
            [[10.0, 20.0], [30.0, 20.0], [30.0, 40.0], [10.0, 40.0]]
        );
        // A frame of no area: the bounds, their last unit included.
        let unframed = ended(
            header([100, 0, 199, 99], [5, 5, 5, 5], [1000, 1000], [100, 100]),
            &[rect(43, [110, 20, 130, 40])],
        );
        let drawn = read(&unframed, [100.0, 100.0]).unwrap();
        assert_eq!(drawn.outlines[0].points[0], [10.0, 20.0]);
    }

    #[test]
    fn pens_and_brushes_paint_what_is_drawn_after_they_are_selected() {
        let drawn = draw(&[
            // The stock null brush, then the stock null pen.
            select(0x8000_0005),
            rect(43, [0, 0, 10, 10]),
            select(0x8000_0008),
            rect(43, [0, 0, 10, 10]),
            // Colours are written red, green, blue from the low byte up.
            brush(1, 0, 0x0000_00ff),
            select(1),
            rect(43, [0, 0, 10, 10]),
            pen(2, 0, 0x00ff_0000),
            select(2),
            rect(43, [0, 0, 10, 10]),
            // A pen of the null style, and a brush of it.
            pen(3, 5, 0x00ff_0000),
            select(3),
            rect(43, [0, 0, 10, 10]),
            brush(4, 1, 0x0000_00ff),
            select(4),
            rect(43, [0, 0, 10, 10]),
        ]);
        assert_eq!(
            paints(&drawn),
            [(None, BLACK), (RED, None), (RED, BLUE), (RED, None)]
        );
    }

    #[test]
    fn an_extended_pen_has_its_colour_and_style_further_in() {
        let ext = |handle: i32, style: i32, reference: i32| {
            record(95, &ints(&[handle, 0, 0, 0, 0, style, 1, 0, reference]))
        };
        let drawn = draw(&[
            ext(1, 0, 0x0000_00ff),
            select(1),
            rect(43, [0, 0, 10, 10]),
            ext(2, 0x0001_0005, 0),
            select(2),
            rect(43, [0, 0, 10, 10]),
        ]);
        assert_eq!(paints(&drawn), [(WHITE, RED), (WHITE, None)]);
    }

    #[test]
    fn a_deleted_or_unknown_object_selects_nothing() {
        let drawn = draw(&[
            pen(1, 0, 0x0000_00ff),
            record(40, &1u32.to_le_bytes()),
            select(1),
            // A stock font, not a pen or brush.
            select(0x8000_000d),
            select(77),
            rect(43, [0, 0, 10, 10]),
        ]);
        assert_eq!(paints(&drawn), [(WHITE, BLACK)]);
    }

    #[test]
    fn a_line_runs_on_from_where_the_pen_is_and_a_null_pen_only_moves_it() {
        let drawn = draw(&[
            move_to(10, 10),
            line_to(20, 10),
            select(0x8000_0008),
            line_to(20, 30),
            select(0x8000_0007),
            line_to(40, 30),
        ]);
        let strokes: Vec<_> = drawn.strokes.iter().map(|s| s.points.clone()).collect();
        assert_eq!(
            strokes,
            [
                vec![[10.0, 10.0], [20.0, 10.0]],
                vec![[20.0, 30.0], [40.0, 30.0]]
            ]
        );
        assert!(drawn.strokes.iter().all(|s| s.heads == [false, false]));
    }

    #[test]
    fn records_of_short_points_draw_lines_polygons_and_curves() {
        let three = [[0, 0], [10, 0], [10, 10]];
        let drawn = draw(&[
            short_points(87, 3, &three),
            short_points(86, 3, &three),
            short_points(85, 4, &[[0, 0], [0, 10], [10, 10], [10, 0]]),
        ]);
        assert_eq!(drawn.outlines.len(), 1);
        assert_eq!(drawn.outlines[0].geometry, None);
        assert_eq!(drawn.outlines[0].points.len(), 3);
        assert_eq!(drawn.strokes.len(), 2);
        assert_eq!(
            drawn.strokes[0].points,
            [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]
        );
        let curve = &drawn.strokes[1].points;
        assert_eq!(curve.len(), 9);
        assert_eq!(curve[0], [0.0, 0.0]);
        assert_eq!(*curve.last().unwrap(), [10.0, 0.0]);
    }

    #[test]
    fn a_curve_onward_starts_where_the_pen_is_and_leaves_it_at_its_end() {
        let drawn = draw(&[
            move_to(0, 0),
            short_points(88, 3, &[[0, 10], [10, 10], [10, 0]]),
            line_to(20, 0),
        ]);
        assert_eq!(drawn.strokes.len(), 2);
        let curve = &drawn.strokes[0].points;
        assert_eq!(curve.len(), 9);
        assert_eq!(curve[0], [0.0, 0.0]);
        assert_eq!(*curve.last().unwrap(), [10.0, 0.0]);
        assert_eq!(drawn.strokes[1].points, [[10.0, 0.0], [20.0, 0.0]]);
    }

    #[test]
    fn a_count_of_points_past_its_record_or_of_one_point_draws_nothing() {
        let drawn = draw(&[
            short_points(87, 100, &[[0, 0], [10, 0]]),
            short_points(87, 1, &[[0, 0]]),
            short_points(86, 1, &[[0, 0]]),
            // Points of 32 bits: three told, two given.
            record(4, &ints(&[0, 0, 0, 0, 3, 0, 0, 10, 0])),
        ]);
        assert!(drawn.outlines.is_empty());
        assert!(drawn.strokes.is_empty());
    }

    #[test]
    fn several_figures_in_one_record_are_drawn_one_by_one() {
        let several = |kind: u32, counts: &[i32], points: &[[i16; 2]]| {
            let total = i32::try_from(points.len()).unwrap();
            let mut body = ints(&[0, 0, 0, 0, i32::try_from(counts.len()).unwrap(), total]);
            body.extend(ints(counts));
            body.extend(points.iter().flatten().flat_map(|n| n.to_le_bytes()));
            record(kind, &body)
        };
        let six = [[0, 0], [10, 0], [10, 10], [50, 50], [60, 50], [60, 60]];
        let drawn = draw(&[
            several(91, &[3, 3], &six),
            several(90, &[2, 4], &six),
            // Counts past the points given: the figures before them only.
            several(90, &[3, 9], &six),
        ]);
        assert_eq!(drawn.outlines.len(), 2);
        assert_eq!(drawn.outlines[1].points[0], [50.0, 50.0]);
        let strokes: Vec<usize> = drawn.strokes.iter().map(|s| s.points.len()).collect();
        assert_eq!(strokes, [2, 4, 3]);
    }

    #[test]
    fn a_path_draws_only_when_it_is_filled_or_stroked() {
        let figure = [move_to(0, 0), line_to(10, 0), line_to(10, 10)];
        let path = |inner: &[Vec<u8>], last: &[Vec<u8>]| {
            let mut records = vec![record(59, &[])];
            records.extend(figure.iter().cloned());
            records.extend(inner.iter().cloned());
            records.push(record(60, &[]));
            records.extend(last.iter().cloned());
            records
        };
        let fill_and_stroke = record(63, &[0; 16]);
        let stroke = record(64, &[0; 16]);
        let fill = record(62, &[0; 16]);
        // Closed, filled and drawn.
        let drawn = draw(&path(
            &[record(61, &[])],
            std::slice::from_ref(&fill_and_stroke),
        ));
        assert_eq!(paints(&drawn), [(WHITE, BLACK)]);
        assert_eq!(drawn.outlines[0].points.len(), 3);
        assert_eq!(drawn.outlines[0].geometry, None);
        assert!(drawn.strokes.is_empty());
        // Open and drawn: a line.
        let drawn = draw(&path(&[], &[stroke]));
        assert!(drawn.outlines.is_empty());
        assert_eq!(drawn.strokes[0].points.len(), 3);
        // Open and filled: an outline with no line.
        let drawn = draw(&path(&[], &[fill]));
        assert_eq!(paints(&drawn), [(WHITE, None)]);
        // Made but neither filled nor drawn, or abandoned: nothing.
        let drawn = draw(&path(&[rect(43, [20, 20, 30, 30])], &[]));
        assert!(drawn.outlines.is_empty() && drawn.strokes.is_empty());
        let drawn = draw(&path(&[], &[record(66, &[]), fill_and_stroke]));
        assert!(drawn.outlines.is_empty() && drawn.strokes.is_empty());
    }

    #[test]
    fn the_world_transform_is_set_reset_and_combined_before_or_after() {
        let scale = [2.0, 0.0, 0.0, 2.0, 0.0, 0.0];
        let shift = [1.0, 0.0, 0.0, 1.0, 10.0, 0.0];
        let drawn = draw(&[
            world(35, [2.0, 0.0, 0.0, 2.0, 10.0, 0.0], 0),
            rect(43, [0, 0, 10, 10]),
            world(36, scale, 1),
            rect(43, [0, 0, 10, 10]),
            // Scaled before the shift, then after it.
            world(35, shift, 0),
            world(36, scale, 2),
            rect(43, [0, 0, 10, 10]),
            world(35, shift, 0),
            world(36, scale, 3),
            rect(43, [0, 0, 10, 10]),
            // A mode it does not know leaves the transform as it is.
            world(36, [9.0; 6], 9),
            rect(43, [0, 0, 1, 1]),
            // Turned: what it draws is no longer told.
            world(35, [0.0, 1.0, -1.0, 0.0, 50.0, 0.0], 0),
            rect(43, [0, 0, 10, 10]),
        ]);
        let corners: Vec<[f64; 4]> = drawn.outlines.iter().map(|o| bounds(&o.points)).collect();
        assert_eq!(
            corners[..5],
            [
                [10.0, 0.0, 30.0, 20.0],
                [0.0, 0.0, 10.0, 10.0],
                [10.0, 0.0, 30.0, 20.0],
                [20.0, 0.0, 40.0, 20.0],
                [20.0, 0.0, 22.0, 2.0]
            ]
        );
        let geometries: Vec<_> = drawn.outlines.iter().map(|o| o.geometry).collect();
        assert_eq!(geometries[4], Some("rect"));
        assert_eq!(geometries[5], None);
    }

    #[test]
    fn a_restored_state_is_the_one_saved_and_a_restore_of_nothing_keeps_it() {
        let save = record(33, &[]);
        let restore = |n: i32| record(34, &ints(&[n]));
        let drawn = draw(&[
            save.clone(),
            select(0x8000_0008),
            save,
            select(0x8000_0005),
            restore(-1),
            rect(43, [0, 0, 10, 10]),
            // By number from the first saved.
            restore(1),
            rect(43, [0, 0, 10, 10]),
            select(0x8000_0005),
            restore(-1),
            rect(43, [0, 0, 10, 10]),
        ]);
        assert_eq!(
            paints(&drawn),
            [(WHITE, None), (WHITE, BLACK), (None, BLACK)]
        );
    }

    #[test]
    fn a_scaled_mapping_takes_the_window_to_the_viewport() {
        let window = [
            record(9, &ints(&[1000, 1000])),
            record(10, &ints(&[500, 0])),
            record(11, &ints(&[100, 100])),
            record(12, &ints(&[0, 0])),
        ];
        let mut records = window.to_vec();
        // A pixel a unit: the window and viewport go unused.
        records.push(rect(43, [10, 0, 20, 10]));
        records.push(record(17, &8u32.to_le_bytes()));
        records.push(rect(43, [500, 0, 1000, 500]));
        records.push(record(17, &1u32.to_le_bytes()));
        records.push(rect(43, [10, 0, 20, 10]));
        let drawn = draw(&records);
        let corners: Vec<[f64; 4]> = drawn.outlines.iter().map(|o| bounds(&o.points)).collect();
        assert_eq!(
            corners,
            [
                [10.0, 0.0, 20.0, 10.0],
                [0.0, 0.0, 50.0, 50.0],
                [10.0, 0.0, 20.0, 10.0]
            ]
        );
    }

    #[test]
    fn a_string_is_boxed_by_its_font_its_advances_and_its_alignment() {
        let drawn = draw(&[
            text([10, 20], " Hi ", 0, &[]),
            // A font 20 high, written as a negative height.
            record(82, &ints(&[5, -20])),
            select(5),
            text([10, 20], "Hi", 0, &[5, 7]),
            // Centred, from the baseline.
            record(22, &30u32.to_le_bytes()),
            text([50, 50], "Hi", 0, &[5, 7]),
            // From where the pen is.
            record(22, &1u32.to_le_bytes()),
            move_to(70, 70),
            text([0, 0], "Hi", 0, &[5, 7]),
        ]);
        let texts: Vec<&str> = drawn.labels.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["Hi", "Hi", "Hi", "Hi"]);
        let boxes: Vec<[f64; 4]> = drawn.labels.iter().map(|l| l.bounds).collect();
        // Spaces counted, at about half the default height of 12 a letter.
        assert!(
            close(boxes[0], [10.0, 20.0, 10.0 + 4.0 * 0.55 * 12.0, 32.0]),
            "{boxes:?}"
        );
        assert!(close(boxes[1], [10.0, 20.0, 22.0, 40.0]), "{boxes:?}");
        assert!(close(boxes[2], [44.0, 34.0, 56.0, 54.0]), "{boxes:?}");
        assert!(close(boxes[3], [70.0, 70.0, 82.0, 90.0]), "{boxes:?}");
        let lines: Vec<usize> = drawn.labels.iter().map(|l| l.line).collect();
        assert_eq!(lines, [1, 2, 3, 4]);
    }

    #[test]
    fn glyph_numbers_blank_strings_and_strings_past_their_record_give_no_words() {
        let mut past = text([0, 0], "Hi", 0, &[]);
        past[48..52].copy_from_slice(&1000u32.to_le_bytes());
        let drawn = draw(&[
            text([0, 0], "Hi", 0x10, &[]),
            text([0, 0], "   ", 0, &[]),
            text([0, 0], "", 0, &[]),
            past,
        ]);
        assert!(drawn.labels.is_empty());
    }

    #[test]
    fn the_reading_stops_at_the_end_record_or_at_a_record_that_cannot_be() {
        let box_ = rect(43, [0, 0, 10, 10]);
        let drawn = draw(&[box_.clone(), record(14, &[0; 12]), box_.clone()]);
        assert_eq!(drawn.outlines.len(), 1);
        // A record longer than what is left of the metafile.
        let mut long = header([0, 0, 99, 99], [0; 4], [0, 0], [0, 0]);
        long.extend(box_.clone());
        long.extend(43u32.to_le_bytes());
        long.extend(1000u32.to_le_bytes());
        long.extend(box_.clone());
        assert_eq!(read(&long, [100.0, 100.0]).unwrap().outlines.len(), 1);
        // A record shorter than its own kind and length.
        let mut short = header([0, 0, 99, 99], [0; 4], [0, 0], [0, 0]);
        short.extend(box_.clone());
        short.extend(43u32.to_le_bytes());
        short.extend(4u32.to_le_bytes());
        short.extend(box_);
        assert_eq!(read(&short, [100.0, 100.0]).unwrap().outlines.len(), 1);
    }
}
