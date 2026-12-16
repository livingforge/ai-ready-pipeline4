//! What an SVG picture draws: its rectangles, circles, ellipses, polygons
//! and closed paths as outlines, its lines and open paths as lines (with
//! the arrowheads their markers give them) and its text elements as
//! strings, each where the picture's transforms put it.
use super::{
    graph::Label,
    records::{Drawn, Outline, Stroke},
};
use anyhow::Result;

/// A transform: `[a, b, c, d, e, f]` taking `(x, y)` to
/// `(a x + c y + e, b x + d y + f)`.
type Matrix = [f64; 6];

const SAME: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `outer` after `inner`: the transform of an element within another's.
fn within(outer: Matrix, inner: Matrix) -> Matrix {
    [
        outer[0] * inner[0] + outer[2] * inner[1],
        outer[1] * inner[0] + outer[3] * inner[1],
        outer[0] * inner[2] + outer[2] * inner[3],
        outer[1] * inner[2] + outer[3] * inner[3],
        outer[0] * inner[4] + outer[2] * inner[5] + outer[4],
        outer[1] * inner[4] + outer[3] * inner[5] + outer[5],
    ]
}

fn put(m: Matrix, [x, y]: [f64; 2]) -> [f64; 2] {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

/// The numbers a text writes, whatever stands between them.
fn numbers(text: &str) -> Vec<f64> {
    let mut found = vec![];
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        if matches!(bytes[at], b'+' | b'-') {
            at += 1;
        }
        let digits = at;
        while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b'.') {
            // A second point starts another number.
            if bytes[at] == b'.' && text[digits..at].contains('.') {
                break;
            }
            at += 1;
        }
        if at > digits {
            if at < bytes.len() && matches!(bytes[at], b'e' | b'E') {
                let mut end = at + 1;
                if end < bytes.len() && matches!(bytes[end], b'+' | b'-') {
                    end += 1;
                }
                if end < bytes.len() && bytes[end].is_ascii_digit() {
                    while end < bytes.len() && bytes[end].is_ascii_digit() {
                        end += 1;
                    }
                    at = end;
                }
            }
            if let Ok(number) = text[start..at].parse() {
                found.push(number);
            }
        } else {
            at = start + 1;
        }
    }
    found
}

/// The transform a `transform` attribute writes.
fn transform(text: &str) -> Matrix {
    let mut matrix = SAME;
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let name = rest[..open].trim_matches(|c: char| c.is_whitespace() || c == ',');
        let n = numbers(&rest[open + 1..open + close]);
        let next = match (name, n.len()) {
            ("matrix", 6) => [n[0], n[1], n[2], n[3], n[4], n[5]],
            ("translate", 1 | 2) => [1.0, 0.0, 0.0, 1.0, n[0], n.get(1).copied().unwrap_or(0.0)],
            ("scale", 1 | 2) => [n[0], 0.0, 0.0, n.get(1).copied().unwrap_or(n[0]), 0.0, 0.0],
            ("rotate", 1 | 3) => {
                let (sin, cos) = n[0].to_radians().sin_cos();
                let (cx, cy) = (
                    n.get(1).copied().unwrap_or(0.0),
                    n.get(2).copied().unwrap_or(0.0),
                );
                [
                    cos,
                    sin,
                    -sin,
                    cos,
                    cx - cos * cx + sin * cy,
                    cy - sin * cx - cos * cy,
                ]
            }
            _ => SAME,
        };
        matrix = within(matrix, next);
        rest = &rest[open + close + 1..];
    }
    matrix
}

/// The colour a paint writes: none for `none` and for what is no plain
/// colour.
fn colour(text: &str) -> Option<[u8; 3]> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix('#') {
        let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok();
        let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return match hex.len() {
            3 if hex.is_ascii() => Some([digit(0)? * 17, digit(1)? * 17, digit(2)? * 17]),
            6 | 8 if hex.is_ascii() => Some([pair(0)?, pair(2)?, pair(4)?]),
            _ => None,
        };
    }
    if let Some(inner) = text.strip_prefix("rgb(").and_then(|t| t.strip_suffix(')')) {
        let percent = inner.contains('%');
        let n = numbers(inner);
        return (n.len() == 3).then(|| {
            [0, 1, 2].map(|i| {
                (if percent { n[i] * 2.55 } else { n[i] })
                    .round()
                    .clamp(0.0, 255.0) as u8
            })
        });
    }
    Some(match text.to_ascii_lowercase().as_str() {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 128, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "orange" => [255, 165, 0],
        "gray" | "grey" => [128, 128, 128],
        "silver" => [192, 192, 192],
        _ => return None,
    })
}

/// The value an element gives a property, as an attribute or in its style;
/// that of the nearest element it is in, where it gives none itself.
fn property<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.ancestors().find_map(|node| {
        let styled = node.attribute("style").and_then(|style| {
            style.split(';').find_map(|part| {
                let (key, value) = part.split_once(':')?;
                (key.trim() == name).then(|| value.trim())
            })
        });
        styled.or_else(|| node.attribute(name))
    })
}

/// The points of a path's subpaths, with whether each closes: curves as
/// points along them.
fn subpaths(d: &str) -> Vec<(Vec<[f64; 2]>, bool)> {
    let mut found: Vec<(Vec<[f64; 2]>, bool)> = vec![];
    let mut at = [0.0, 0.0];
    let mut start = at;
    // The control point the last curve ended with, for a smooth one.
    let mut control: Option<[f64; 2]> = None;
    let mut rest = d;
    while let Some(offset) = rest.find(|c: char| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E'))
    {
        let command = rest[offset..].chars().next().expect("a command");
        rest = &rest[offset + 1..];
        let end = rest
            .find(|c: char| c.is_ascii_alphabetic() && !matches!(c, 'e' | 'E'))
            .unwrap_or(rest.len());
        let n = numbers(&rest[..end]);
        rest = &rest[end..];
        let relative = command.is_ascii_lowercase();
        let base = |at: [f64; 2]| if relative { at } else { [0.0, 0.0] };
        let add = |found: &mut Vec<(Vec<[f64; 2]>, bool)>, p: [f64; 2]| {
            if let Some((points, _)) = found.last_mut() {
                points.push(p);
            }
        };
        let curve = |found: &mut Vec<(Vec<[f64; 2]>, bool)>, p: [[f64; 2]; 4]| {
            for step in 1..=8 {
                let t = f64::from(step) / 8.0;
                let u = 1.0 - t;
                let point = [0, 1].map(|i| {
                    u * u * u * p[0][i]
                        + 3.0 * u * u * t * p[1][i]
                        + 3.0 * u * t * t * p[2][i]
                        + t * t * t * p[3][i]
                });
                add(found, point);
            }
        };
        match command.to_ascii_uppercase() {
            'M' => {
                for (i, pair) in n.as_chunks::<2>().0.iter().enumerate() {
                    let b = base(at);
                    at = [b[0] + pair[0], b[1] + pair[1]];
                    if i == 0 {
                        start = at;
                        found.push((vec![at], false));
                    } else {
                        add(&mut found, at);
                    }
                }
                control = None;
            }
            'L' => {
                for pair in n.as_chunks::<2>().0 {
                    let b = base(at);
                    at = [b[0] + pair[0], b[1] + pair[1]];
                    add(&mut found, at);
                }
                control = None;
            }
            'H' => {
                for x in &n {
                    at = [base(at)[0] + x, at[1]];
                    add(&mut found, at);
                }
                control = None;
            }
            'V' => {
                for y in &n {
                    at = [at[0], base(at)[1] + y];
                    add(&mut found, at);
                }
                control = None;
            }
            'C' | 'S' | 'Q' | 'T' => {
                let size = match command.to_ascii_uppercase() {
                    'C' => 6,
                    'S' | 'Q' => 4,
                    _ => 2,
                };
                for group in n.chunks_exact(size) {
                    let b = base(at);
                    let p = |i: usize| [b[0] + group[2 * i], b[1] + group[2 * i + 1]];
                    let mirrored = control.map_or(at, |c| [2.0 * at[0] - c[0], 2.0 * at[1] - c[1]]);
                    let (c1, c2, to) = match size {
                        6 => (p(0), p(1), p(2)),
                        4 if command.eq_ignore_ascii_case(&'S') => (mirrored, p(0), p(1)),
                        // A curve with one control point, as one with two.
                        4 => {
                            let (q, to) = (p(0), p(1));
                            let third = |a: [f64; 2], b: [f64; 2]| {
                                [
                                    a[0] + 2.0 / 3.0 * (b[0] - a[0]),
                                    a[1] + 2.0 / 3.0 * (b[1] - a[1]),
                                ]
                            };
                            (third(at, q), third(to, q), to)
                        }
                        _ => (mirrored, p(0), p(0)),
                    };
                    curve(&mut found, [at, c1, c2, to]);
                    control = Some(c2);
                    at = to;
                }
            }
            'A' => {
                for group in n.as_chunks::<7>().0 {
                    let b = base(at);
                    let to = [b[0] + group[5], b[1] + group[6]];
                    for point in arc(
                        at,
                        to,
                        [group[0], group[1]],
                        group[2],
                        group[3] != 0.0,
                        group[4] != 0.0,
                    ) {
                        add(&mut found, point);
                    }
                    at = to;
                }
                control = None;
            }
            'Z' => {
                if let Some((_, closed)) = found.last_mut() {
                    *closed = true;
                }
                at = start;
                control = None;
            }
            _ => {}
        }
    }
    found
}

/// Points along the arc of an ellipse from `from` to `to`, as a path
/// writes it: the radii, how far the ellipse is turned, and which of the
/// four arcs.
fn arc(
    from: [f64; 2],
    to: [f64; 2],
    radii: [f64; 2],
    turn: f64,
    large: bool,
    sweep: bool,
) -> Vec<[f64; 2]> {
    let (mut rx, mut ry) = (radii[0].abs(), radii[1].abs());
    if rx == 0.0 || ry == 0.0 || from == to {
        return vec![to];
    }
    let (sin, cos) = turn.to_radians().sin_cos();
    let (dx, dy) = ((from[0] - to[0]) / 2.0, (from[1] - to[1]) / 2.0);
    let (x1, y1) = (cos * dx + sin * dy, -sin * dx + cos * dy);
    let scale = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if scale > 1.0 {
        rx *= scale.sqrt();
        ry *= scale.sqrt();
    }
    let below = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let factor = ((rx * rx * ry * ry - below).max(0.0) / below).sqrt()
        * if large == sweep { -1.0 } else { 1.0 };
    let (cx1, cy1) = (factor * rx * y1 / ry, -factor * ry * x1 / rx);
    let centre = [
        cos * cx1 - sin * cy1 + (from[0] + to[0]) / 2.0,
        sin * cx1 + cos * cy1 + (from[1] + to[1]) / 2.0,
    ];
    let angle = |x: f64, y: f64| y.atan2(x);
    let start = angle((x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut span = angle((-x1 - cx1) / rx, (-y1 - cy1) / ry) - start;
    if sweep && span < 0.0 {
        span += std::f64::consts::TAU;
    } else if !sweep && span > 0.0 {
        span -= std::f64::consts::TAU;
    }
    (1..=16)
        .map(|step| {
            let t = start + span * f64::from(step) / 16.0;
            let (x, y) = (rx * t.cos(), ry * t.sin());
            [cos * x - sin * y + centre[0], sin * x + cos * y + centre[1]]
        })
        .collect()
}

/// What an SVG picture draws and its size: the size its `viewBox` gives,
/// or its width and height.
pub(crate) fn read(bytes: &[u8]) -> Result<(Drawn, [f64; 2])> {
    let text = std::str::from_utf8(bytes)?.trim_start_matches('\u{feff}');
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    let xml = roxmltree::Document::parse_with_options(text, options)?;
    let root = xml.root_element();
    let view = numbers(root.attribute("viewBox").unwrap_or(""));
    let side = |name: &str| numbers(root.attribute(name).unwrap_or("")).first().copied();
    let (origin, size) = match view[..] {
        [x, y, width, height] => ([x, y], [width, height]),
        _ => (
            [0.0, 0.0],
            [side("width").unwrap_or(0.0), side("height").unwrap_or(0.0)],
        ),
    };
    let mut drawn = Drawn::default();
    let unshown = |node: roxmltree::Node<'_, '_>| {
        node.ancestors().any(|a| {
            matches!(
                a.tag_name().name(),
                "title"
                    | "desc"
                    | "metadata"
                    | "style"
                    | "script"
                    | "defs"
                    | "clipPath"
                    | "mask"
                    | "symbol"
                    | "pattern"
            ) || property(a, "display") == Some("none")
        })
    };
    // The transform of an element: its own within those it is in, measured
    // from the corner the picture starts at.
    let placed = |node: roxmltree::Node<'_, '_>| {
        let mut chain: Vec<Matrix> = node
            .ancestors()
            .filter_map(|a| a.attribute("transform"))
            .map(transform)
            .collect();
        chain.reverse();
        chain
            .into_iter()
            .fold([1.0, 0.0, 0.0, 1.0, -origin[0], -origin[1]], within)
    };
    let number = |node: roxmltree::Node<'_, '_>, name: &str| {
        numbers(node.attribute(name).unwrap_or(""))
            .first()
            .copied()
            .unwrap_or(0.0)
    };
    let marked = |node: roxmltree::Node<'_, '_>, name: &str| {
        property(node, name).is_some_and(|marker| marker != "none")
    };
    let mut lines = 0;
    for node in xml.descendants().filter(|n| n.is_element() && !unshown(*n)) {
        let matrix = placed(node);
        // What an element is filled with where it says nothing: black.
        let fill = match property(node, "fill") {
            Some(paint) => colour(paint),
            None => Some([0, 0, 0]),
        };
        let line = property(node, "stroke").and_then(colour);
        let closed = |drawn: &mut Drawn, points: Vec<[f64; 2]>, geometry: Option<&'static str>| {
            // Turned, an outline is what its points draw, whatever it was.
            let level = matrix[1].abs() < 1e-9 && matrix[2].abs() < 1e-9;
            drawn.outlines.push(Outline {
                points: points.into_iter().map(|p| put(matrix, p)).collect(),
                fill,
                line,
                geometry: geometry.filter(|_| level),
            });
        };
        let open = |drawn: &mut Drawn, points: Vec<[f64; 2]>| {
            if line.is_some() {
                drawn.strokes.push(Stroke {
                    points: points.into_iter().map(|p| put(matrix, p)).collect(),
                    heads: [marked(node, "marker-start"), marked(node, "marker-end")],
                });
            }
        };
        match node.tag_name().name() {
            "rect" => {
                let (x, y) = (number(node, "x"), number(node, "y"));
                let (w, h) = (number(node, "width"), number(node, "height"));
                let round = number(node, "rx").max(number(node, "ry")) > 0.0;
                if w > 0.0 && h > 0.0 && (fill.is_some() || line.is_some()) {
                    closed(
                        &mut drawn,
                        vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
                        Some(if round { "roundRect" } else { "rect" }),
                    );
                }
            }
            "circle" | "ellipse" => {
                let (cx, cy) = (number(node, "cx"), number(node, "cy"));
                let (rx, ry) = if node.tag_name().name() == "circle" {
                    (number(node, "r"), number(node, "r"))
                } else {
                    (number(node, "rx"), number(node, "ry"))
                };
                if rx > 0.0 && ry > 0.0 && (fill.is_some() || line.is_some()) {
                    let points = (0..32)
                        .map(|n| {
                            let t = f64::from(n) * std::f64::consts::TAU / 32.0;
                            [cx + rx * t.cos(), cy + ry * t.sin()]
                        })
                        .collect();
                    closed(&mut drawn, points, Some("ellipse"));
                }
            }
            "line" => open(
                &mut drawn,
                vec![
                    [number(node, "x1"), number(node, "y1")],
                    [number(node, "x2"), number(node, "y2")],
                ],
            ),
            "polyline" | "polygon" => {
                let n = numbers(node.attribute("points").unwrap_or(""));
                let points: Vec<[f64; 2]> = n.as_chunks::<2>().0.to_vec();
                if node.tag_name().name() == "polygon" && (fill.is_some() || line.is_some()) {
                    closed(&mut drawn, points, None);
                } else {
                    open(&mut drawn, points);
                }
            }
            "path" => {
                for (points, shut) in subpaths(node.attribute("d").unwrap_or("")) {
                    // A path that is filled is closed whether it says so.
                    let ends_meet = points.len() >= 3 && points.first() == points.last();
                    if (shut || ends_meet || fill.is_some()) && points.len() >= 3 {
                        if fill.is_some() || line.is_some() {
                            closed(&mut drawn, points, None);
                        }
                    } else {
                        open(&mut drawn, points);
                    }
                }
            }
            "text" => {
                // Each part of the text that says where it stands is a
                // string; the parts at one height are of one line.
                let mut parts: Vec<(roxmltree::Node<'_, '_>, String)> = node
                    .children()
                    .filter(|child| {
                        child.tag_name().name() == "tspan" && child.attribute("x").is_some()
                    })
                    .map(|child| {
                        (
                            child,
                            child
                                .descendants()
                                .filter_map(|t| t.text().filter(|_| t.is_text()))
                                .collect(),
                        )
                    })
                    .collect();
                if parts.is_empty() {
                    let all = node
                        .descendants()
                        .filter_map(|t| t.text().filter(|_| t.is_text()))
                        .collect();
                    parts.push((node, all));
                }
                let mut height = f64::MIN;
                for (part, text) in parts {
                    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if text.is_empty() {
                        continue;
                    }
                    let size = property(part, "font-size")
                        .and_then(|size| numbers(size).first().copied())
                        .unwrap_or(16.0);
                    let at = |name: &str| {
                        part.attribute(name)
                            .or_else(|| node.attribute(name))
                            .and_then(|n| numbers(n).first().copied())
                            .unwrap_or(0.0)
                    };
                    let (x, y) = (at("x"), at("y"));
                    // As wide as it says, else as its letters are likely.
                    let width = part
                        .attribute("textLength")
                        .and_then(|n| numbers(n).first().copied())
                        .unwrap_or_else(|| {
                            text.chars()
                                .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
                                .sum::<f64>()
                                * size
                        });
                    let left = match property(part, "text-anchor") {
                        Some("middle") => x - width / 2.0,
                        Some("end") => x - width,
                        _ => x,
                    };
                    let corners = [
                        [left, y - 0.85 * size],
                        [left + width, y - 0.85 * size],
                        [left, y + 0.15 * size],
                        [left + width, y + 0.15 * size],
                    ]
                    .map(|p| put(matrix, p));
                    if (y - height).abs() > 0.5 * size {
                        lines += 1;
                        height = y;
                    }
                    drawn.labels.push(Label {
                        text,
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
                lines += 1;
            }
            _ => {}
        }
    }
    Ok((drawn, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(svg: &str) -> Drawn {
        read(svg.as_bytes()).unwrap().0
    }

    fn near(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
    }

    #[test]
    fn numbers_are_split_at_signs_second_points_and_kept_with_exponents() {
        assert_eq!(numbers("1-2.5.5e2"), [1.0, -2.5, 50.0]);
        assert_eq!(numbers("10,20 -3E-1"), [10.0, 20.0, -0.3]);
        // An `e` with no digits after it is no exponent.
        assert_eq!(numbers("3e"), [3.0]);
        assert_eq!(numbers("3em"), [3.0]);
        assert!(numbers("").is_empty());
        assert!(numbers("- + . e").is_empty());
    }

    #[test]
    fn a_transform_list_applies_its_last_transform_first() {
        let m = transform("translate(10, 0) scale(2)");
        assert!(near(put(m, [1.0, 1.0]), [12.0, 2.0]));
        let m = transform("scale(2) translate(10, 0)");
        assert!(near(put(m, [1.0, 1.0]), [22.0, 2.0]));
        // One number: no move down, or the same scale both ways.
        assert!(near(put(transform("translate(5)"), [0.0, 0.0]), [5.0, 0.0]));
        assert!(near(put(transform("scale(3)"), [1.0, 2.0]), [3.0, 6.0]));
        // A turn about a point keeps that point where it is.
        let m = transform("rotate(90, 10, 0)");
        assert!(near(put(m, [10.0, 0.0]), [10.0, 0.0]));
        assert!(near(put(m, [20.0, 0.0]), [10.0, 10.0]));
    }

    #[test]
    fn an_unknown_transform_or_one_with_the_wrong_count_of_numbers_moves_nothing() {
        for text in [
            "skewX(30)",
            "translate(1, 2, 3)",
            "matrix(1 0 0 1 5)",
            "rotate(90, 1)",
            "translate(5",
            "",
        ] {
            assert_eq!(transform(text), SAME, "{text}");
        }
        // What follows an unknown transform still applies.
        assert!(near(
            put(transform("skewX(30) translate(4 5)"), [0.0, 0.0]),
            [4.0, 5.0]
        ));
    }

    #[test]
    fn colours_are_read_from_hex_rgb_and_names_and_none_from_other_paints() {
        assert_eq!(colour("#abc"), Some([0xaa, 0xbb, 0xcc]));
        assert_eq!(colour(" #102030 "), Some([0x10, 0x20, 0x30]));
        // The alpha of eight digits is dropped.
        assert_eq!(colour("#11223344"), Some([0x11, 0x22, 0x33]));
        assert_eq!(colour("rgb(1, 2, 300)"), Some([1, 2, 255]));
        assert_eq!(colour("rgb(100%, 0%, 20%)"), Some([255, 0, 51]));
        assert_eq!(colour("Grey"), Some([128, 128, 128]));
        for paint in [
            "none",
            "#12345",
            "#ggg",
            "rgb(1, 2)",
            "url(#gradient)",
            "#あい",
        ] {
            assert_eq!(colour(paint), None, "{paint}");
        }
    }

    #[test]
    fn relative_path_commands_draw_what_the_absolute_ones_do() {
        let absolute = subpaths("M10 10 L20 10 H30 V20 L10 20 Z");
        let relative = subpaths("m10 10 l10 0 h10 v10 l-20 0 z");
        assert_eq!(absolute, relative);
        assert_eq!(
            absolute,
            [(
                vec![
                    [10.0, 10.0],
                    [20.0, 10.0],
                    [30.0, 10.0],
                    [30.0, 20.0],
                    [10.0, 20.0]
                ],
                true
            )]
        );
        // The pairs after a move are lines; a move after a close starts a
        // second subpath, measured from where the first one started.
        assert_eq!(
            subpaths("M0 0 5 0 5 5Z m1 1 2 0"),
            [
                (vec![[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]], true),
                (vec![[1.0, 1.0], [3.0, 1.0]], false)
            ]
        );
        assert!(subpaths("").is_empty());
        // Lines before any move have no subpath to go in.
        assert!(subpaths("L5 5").is_empty());
    }

    #[test]
    fn a_curve_ends_where_it_says_and_a_smooth_one_mirrors_the_last_control() {
        let path = subpaths("M0 0 C0 10 10 10 10 0");
        let points = &path[0].0;
        assert_eq!(points.len(), 9);
        assert!(near(*points.last().unwrap(), [10.0, 0.0]));
        assert!(points.iter().all(|p| p[1] >= 0.0 && p[1] <= 7.5 + 1e-9));
        // A smooth curve mirrors the control (10, 10) about (10, 0): it
        // bulges the other way.
        let path = subpaths("M0 0 C0 10 10 10 10 0 S20 -10 20 0");
        let second = &path[0].0[9..];
        assert!(near(*second.last().unwrap(), [20.0, 0.0]));
        assert!(second.iter().all(|p| p[1] <= 1e-9), "{second:?}");
        // A quadratic curve whose control lies on the line is the line.
        let path = subpaths("M0 0 Q5 5 10 10 T20 20");
        assert!(path[0].0.iter().all(|p| (p[0] - p[1]).abs() < 1e-9));
        assert!(near(*path[0].0.last().unwrap(), [20.0, 20.0]));
    }

    #[test]
    fn an_arc_keeps_to_its_circle_and_its_sweep_picks_the_side() {
        let centre = [5.0, 0.0];
        for (d, above) in [
            ("M0 0 A5 5 0 0 1 10 0", true),
            ("M0 0 A5 5 0 0 0 10 0", false),
        ] {
            let points = &subpaths(d)[0].0;
            assert_eq!(points.len(), 17, "{d}");
            assert!(near(*points.last().unwrap(), [10.0, 0.0]), "{d}");
            for p in &points[1..] {
                let r = (p[0] - centre[0]).hypot(p[1] - centre[1]);
                assert!((r - 5.0).abs() < 1e-6, "{d}: {p:?}");
            }
            // Between its ends, on one side of the chord.
            for p in &points[1..16] {
                assert_eq!(p[1] < 0.0, above, "{d}: {p:?}");
            }
        }
        // Radii too small to reach are grown until they do.
        let points = &subpaths("M0 0 A1 1 0 0 1 10 0")[0].0;
        assert!(
            points[1..]
                .iter()
                .all(|p| { ((p[0] - centre[0]).hypot(p[1] - centre[1]) - 5.0).abs() < 1e-6 })
        );
        // A radius of nought is a line to the end.
        assert_eq!(
            subpaths("M0 0 A0 5 0 0 1 10 0")[0].0,
            [[0.0, 0.0], [10.0, 0.0]]
        );
    }

    #[test]
    fn the_size_is_the_view_boxs_and_its_origin_is_the_corner() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="100 50 200 80" width="400px" height="160px">
            <rect x="110" y="60" width="20" height="10" stroke="black"/></svg>"#;
        let (drawn, size) = read(svg.as_bytes()).unwrap();
        assert_eq!(size, [200.0, 80.0]);
        assert_eq!(
            drawn.outlines[0].points,
            [[10.0, 10.0], [30.0, 10.0], [30.0, 20.0], [10.0, 20.0]]
        );
        // Without a view box, its width and height, whatever their unit.
        let svg = "\u{feff}<svg width=\"400px\" height=\"160pt\"/>";
        assert_eq!(read(svg.as_bytes()).unwrap().1, [400.0, 160.0]);
        assert_eq!(read(b"<svg/>").unwrap().1, [0.0, 0.0]);
    }

    #[test]
    fn what_is_no_svg_is_refused() {
        assert!(read(b"<svg><rect></svg>").is_err());
        assert!(read(&[0x3c, 0xff, 0xfe]).is_err());
        assert!(read(b"").is_err());
    }

    #[test]
    fn nested_transforms_place_a_shape_and_a_turn_leaves_its_geometry_untold() {
        let d = drawn(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
            <g transform="translate(10,0)"><g transform="scale(2)">
              <rect width="5" height="5" rx="1"/>
              <rect width="5" height="5" transform="rotate(45)"/>
              <circle cx="5" cy="5" r="5"/>
            </g></g></svg>"#,
        );
        assert_eq!(d.outlines.len(), 3);
        assert_eq!(d.outlines[0].geometry, Some("roundRect"));
        assert_eq!(
            d.outlines[0].points,
            [[10.0, 0.0], [20.0, 0.0], [20.0, 10.0], [10.0, 10.0]]
        );
        assert_eq!(d.outlines[1].geometry, None);
        let circle = &d.outlines[2];
        assert_eq!(circle.geometry, Some("ellipse"));
        assert_eq!(circle.points.len(), 32);
        assert!(
            circle
                .points
                .iter()
                .all(|p| { ((p[0] - 20.0).hypot(p[1] - 10.0) - 10.0).abs() < 1e-9 })
        );
    }

    #[test]
    fn what_is_hidden_unpainted_or_without_area_draws_nothing() {
        let d = drawn(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
            <defs><rect width="5" height="5"/></defs>
            <g style="display: none"><rect width="5" height="5"/></g>
            <title><rect width="5" height="5"/></title>
            <rect width="5" height="5" fill="none"/>
            <rect width="0" height="5" stroke="black"/>
            <ellipse rx="5" ry="0" stroke="black"/>
            <line x2="10" y2="10"/>
            <polyline points="0 0 10 10"/>
            </svg>"#,
        );
        assert!(d.outlines.is_empty());
        assert!(d.strokes.is_empty());
    }

    #[test]
    fn paint_is_inherited_and_a_style_outweighs_an_attribute() {
        let d = drawn(
            r##"<svg xmlns="http://www.w3.org/2000/svg">
            <g fill="none" stroke="#ff0000">
              <rect width="5" height="5"/>
              <rect width="5" height="5" fill="blue" style="fill: #00ff00; stroke: none"/>
              <line x2="10" marker-end="url(#arrow)"/>
              <polyline points="0 0 10 0 10 10" marker-start="url(#a)" marker-end="none"/>
              <polygon points="0 0 10 0 10 10"/>
            </g></svg>"##,
        );
        let paints: Vec<_> = d.outlines.iter().map(|o| (o.fill, o.line)).collect();
        assert_eq!(
            paints,
            [
                (None, Some([255, 0, 0])),
                (Some([0, 255, 0]), None),
                (None, Some([255, 0, 0]))
            ]
        );
        assert_eq!(d.outlines[2].geometry, None);
        let strokes: Vec<_> = d
            .strokes
            .iter()
            .map(|s| (s.points.len(), s.heads))
            .collect();
        assert_eq!(strokes, [(2, [false, true]), (3, [true, false])]);
    }

    #[test]
    fn a_filled_path_is_an_outline_and_an_open_unfilled_one_a_line() {
        let d = drawn(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
            <path d="M0 0 L10 0 L10 10"/>
            <path d="M0 0 L10 0 L10 10" fill="none" stroke="black"/>
            <path d="M0 0 L10 0 L10 10 L0 0" fill="none" stroke="black"/>
            <path d="M0 0 L10 0" stroke="black"/>
            </svg>"#,
        );
        assert_eq!(d.outlines.len(), 2);
        assert_eq!(d.outlines[0].fill, Some([0, 0, 0]));
        // Ends that meet close the path, filled or not.
        assert_eq!(d.outlines[1].fill, None);
        assert_eq!(d.outlines[1].points.len(), 4);
        // Too few points to close: a line, filled as it is.
        let strokes: Vec<usize> = d.strokes.iter().map(|s| s.points.len()).collect();
        assert_eq!(strokes, [3, 2]);
    }

    #[test]
    fn a_text_is_boxed_by_its_size_and_anchor_and_its_parts_by_their_heights() {
        let d = drawn(
            r#"<svg xmlns="http://www.w3.org/2000/svg">
            <text x="10" y="20" font-size="10">  a
               b </text>
            <text x="100" y="20" font-size="10" text-anchor="middle" textLength="40">mid</text>
            <text style="font-size: 10px" text-anchor="end">
              <tspan x="50" y="40">one</tspan><tspan x="80" y="40">two</tspan>
              <tspan x="50" y="60">three</tspan><tspan>no place</tspan>
            </text>
            <text x="0" y="0">   </text>
            </svg>"#,
        );
        let texts: Vec<&str> = d.labels.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["a b", "mid", "one", "two", "three"]);
        // Three letters a little over half the size wide, from the baseline
        // up most of the size and down the rest.
        let b = d.labels[0].bounds;
        let expected = [10.0, 11.5, 10.0 + 3.0 * 5.5, 21.5];
        assert!((0..4).all(|i| (b[i] - expected[i]).abs() < 1e-9), "{b:?}");
        assert_eq!(d.labels[1].bounds[0], 80.0);
        assert_eq!(d.labels[1].bounds[2], 120.0);
        // Anchored at their end.
        assert!((d.labels[2].bounds[2] - 50.0).abs() < 1e-9);
        let lines: Vec<usize> = d.labels.iter().map(|l| l.line).collect();
        assert_eq!(lines[2], lines[3]);
        assert!(lines[0] < lines[1] && lines[1] < lines[2] && lines[3] < lines[4]);
    }
}
