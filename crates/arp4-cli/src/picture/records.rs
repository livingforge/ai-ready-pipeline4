//! The shapes and connectors of a picture that is drawn from records: the
//! outlines, lines and strings a metafile or an SVG picture gives are what
//! was drawn, not what pixels suggest. An outline is a shape; a small
//! filled one at the end of a line is its arrowhead; a line that ends at
//! two shapes joins them.
use super::{
    graph::{Connector, Graph, Label, Shape},
    raster::geometry,
};

/// A closed outline: its points, the colours it is filled and drawn with,
/// and what it draws where the record says.
#[derive(Clone, Debug)]
pub(crate) struct Outline {
    pub points: Vec<[f64; 2]>,
    pub fill: Option<[u8; 3]>,
    pub line: Option<[u8; 3]>,
    pub geometry: Option<&'static str>,
}

/// An open line through points, with whether the record gives it an
/// arrowhead at its start and at its end.
#[derive(Clone, Debug)]
pub(crate) struct Stroke {
    pub points: Vec<[f64; 2]>,
    pub heads: [bool; 2],
}

/// What a picture draws.
#[derive(Default)]
pub(crate) struct Drawn {
    pub outlines: Vec<Outline>,
    pub strokes: Vec<Stroke>,
    pub labels: Vec<Label>,
}

/// The least width and height of a shape, in heights of the text.
const LEAST: [f64; 2] = [1.2, 0.9];
/// The most an arrowhead measures, in heights of the text.
const HEAD: f64 = 1.5;
/// How near, in heights of the text, a line ends to a shape it joins.
const NEAR: f64 = 0.35;
/// The most lines whose ends are matched to make longer ones.
const MAX_STROKES: usize = 2_000;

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

/// What an outline draws, by the rows its points fill.
fn drawn_as(points: &[[f64; 2]]) -> &'static str {
    const ROWS: usize = 64;
    let b = bounds(points);
    let rows: Vec<Option<(f64, f64)>> = (0..ROWS)
        .map(|row| {
            let y = b[1] + (row as f64 + 0.5) / ROWS as f64 * (b[3] - b[1]);
            let mut span: Option<(f64, f64)> = None;
            for (n, from) in points.iter().enumerate() {
                let to = points[(n + 1) % points.len()];
                if (from[1] <= y) != (to[1] <= y) {
                    let x = from[0] + (y - from[1]) / (to[1] - from[1]) * (to[0] - from[0]);
                    span = Some(span.map_or((x, x), |(a, b)| (a.min(x), b.max(x))));
                }
            }
            span
        })
        .collect();
    geometry(&rows)
}

/// The height of the text of a drawing: that of the middle of its strings,
/// or what a drawing of its size is likely written at.
pub(crate) fn text_height(drawn: &Drawn, size: [f64; 2]) -> f64 {
    let mut heights: Vec<f64> = drawn
        .labels
        .iter()
        .map(|label| label.bounds[3] - label.bounds[1])
        .filter(|height| *height > 0.0)
        .collect();
    heights.sort_by(f64::total_cmp);
    heights
        .get(heights.len() / 2)
        .copied()
        .unwrap_or(size[0].min(size[1]) / 30.0)
}

/// The shapes and connectors a drawing with text `em` high shows, and how
/// many cells of ruled tables it has.
pub(crate) fn graph(drawn: &Drawn, em: f64) -> (Graph, usize) {
    let near = NEAR * em;
    // The outlines, one for those drawn twice (filled, then outlined).
    let mut shapes: Vec<Shape> = vec![];
    let mut outlines: Vec<Vec<[f64; 2]>> = vec![];
    // What is filled over all the drawing is its ground, no shape.
    let whole = drawn
        .outlines
        .iter()
        .flat_map(|outline| &outline.points)
        .chain(drawn.strokes.iter().flat_map(|stroke| &stroke.points))
        .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, p| {
            [
                b[0].min(p[0]),
                b[1].min(p[1]),
                b[2].max(p[0]),
                b[3].max(p[1]),
            ]
        });
    for outline in &drawn.outlines {
        if outline.points.len() < 3 {
            continue;
        }
        let b = bounds(&outline.points);
        if b[2] - b[0] <= 0.0 || b[3] - b[1] <= 0.0 {
            continue;
        }
        if outline.line.is_none()
            && b[2] - b[0] >= 0.98 * (whole[2] - whole[0])
            && b[3] - b[1] >= 0.98 * (whole[3] - whole[1])
        {
            continue;
        }
        let same = shapes
            .iter_mut()
            .find(|shape| (0..4).all(|i| (shape.bounds[i] - b[i]).abs() <= (0.05 * em).max(1e-6)));
        match same {
            Some(shape) => {
                shape.fill = shape.fill.or(outline.fill);
                shape.line = shape.line.or(outline.line);
            }
            None => {
                shapes.push(Shape {
                    geometry: outline
                        .geometry
                        .unwrap_or_else(|| drawn_as(&outline.points)),
                    bounds: b,
                    fill: outline.fill,
                    line: outline.line,
                    spans: None,
                });
                outlines.push(outline.points.clone());
            }
        }
    }
    let mut strokes: Vec<Stroke> = drawn
        .strokes
        .iter()
        .filter(|stroke| stroke.points.len() >= 2)
        .cloned()
        .collect();
    // A line drawn as the thin filled outline of itself, as Office writes
    // the lines between shapes: a line between the two points of it
    // furthest apart.
    let mut n = 0;
    while n < shapes.len() {
        let points = &outlines[n];
        let (mut area, mut around) = (0.0, 0.0);
        for (i, from) in points.iter().enumerate() {
            let to = points[(i + 1) % points.len()];
            area += from[0] * to[1] - to[0] * from[1];
            around += (from[0] - to[0]).hypot(from[1] - to[1]);
        }
        let thick = area.abs() / around.max(1e-9);
        if shapes[n].fill.is_some() && thick <= 0.15 * em && around >= 2.0 * em {
            let mut ends = (points[0], points[0], 0.0);
            for a in points {
                for b in points {
                    let apart = (a[0] - b[0]).hypot(a[1] - b[1]);
                    if apart > ends.2 {
                        ends = (*a, *b, apart);
                    }
                }
            }
            strokes.push(Stroke {
                points: vec![ends.0, ends.1],
                heads: [false, false],
            });
            shapes.remove(n);
            outlines.remove(n);
        } else {
            n += 1;
        }
    }
    let apart = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let away = |b: &[f64; 4], p: [f64; 2]| {
        let dx = (b[0] - p[0]).max(p[0] - b[2]).max(0.0);
        let dy = (b[1] - p[1]).max(p[1] - b[3]).max(0.0);
        dx.hypot(dy)
    };
    // A cylinder may be drawn as the ellipse of its lid and, hung from
    // the two sides of the lid, an open line down and around its body: one
    // shape.
    for shape in shapes
        .iter_mut()
        .filter(|shape| shape.geometry == "ellipse")
    {
        let lid = shape.bounds;
        let middle = (lid[1] + lid[3]) / 2.0;
        let body = strokes.iter().position(|stroke| {
            let (a, b) = (stroke.points[0], *stroke.points.last().expect("points"));
            let (left, right) = if a[0] <= b[0] { (a, b) } else { (b, a) };
            let around = bounds(&stroke.points);
            stroke.points.len() >= 4
                && apart(left, [lid[0], middle]) <= near
                && apart(right, [lid[2], middle]) <= near
                && around[0] >= lid[0] - near
                && around[2] <= lid[2] + near
                && around[1] >= middle - near
                && around[3] - lid[3] >= lid[3] - lid[1]
        });
        if let Some(body) = body {
            shape.geometry = "can";
            shape.bounds[3] = bounds(&strokes[body].points)[3];
            strokes.remove(body);
        }
    }
    // The lines whose ends meet are one line; not where they meet on the
    // side of a shape or where three do, lines that part there for a shape
    // each, as those from a box of a tree to the boxes under it.
    if strokes.len() <= MAX_STROKES {
        let meet = 0.05 * em;
        let parts = |strokes: &[Stroke], p: [f64; 2]| {
            let ends = strokes
                .iter()
                .flat_map(|s| [s.points[0], *s.points.last().expect("points")])
                .filter(|end| apart(*end, p) <= meet)
                .count();
            ends >= 3
                || shapes.iter().any(|shape| {
                    let b = &shape.bounds;
                    let inside = (p[0] - b[0])
                        .min(b[2] - p[0])
                        .min(p[1] - b[1])
                        .min(b[3] - p[1]);
                    (b[2] - b[0]).max(b[3] - b[1]) > HEAD * em
                        && away(b, p) <= meet
                        && inside <= meet
                })
        };
        let mut n = 0;
        while n < strokes.len() {
            let mut joined = false;
            for m in n + 1..strokes.len() {
                let (a, b) = (&strokes[n], &strokes[m]);
                let (a0, a1) = (a.points[0], *a.points.last().expect("points"));
                let (b0, b1) = (b.points[0], *b.points.last().expect("points"));
                // Turned so the end of the first meets the start of the second.
                let turn = if apart(a1, b0) <= meet {
                    Some((false, false))
                } else if apart(a1, b1) <= meet {
                    Some((false, true))
                } else if apart(a0, b0) <= meet {
                    Some((true, false))
                } else if apart(a0, b1) <= meet {
                    Some((true, true))
                } else {
                    None
                };
                let turn = turn.filter(|(first, _)| !parts(&strokes, if *first { a0 } else { a1 }));
                if let Some((first, second)) = turn {
                    let mut b = strokes.remove(m);
                    let a = &mut strokes[n];
                    if first {
                        a.points.reverse();
                        a.heads.swap(0, 1);
                    }
                    if second {
                        b.points.reverse();
                        b.heads.swap(0, 1);
                    }
                    a.points.extend(b.points.into_iter().skip(1));
                    a.heads[1] = b.heads[1];
                    joined = true;
                    break;
                }
            }
            if !joined {
                n += 1;
            }
        }
    }
    // A small filled outline at the end of a line is its arrowhead, and so
    // is a short line bent about it.
    let mut n = 0;
    while n < shapes.len() {
        let b = shapes[n].bounds;
        let longest = (b[2] - b[0]).max(b[3] - b[1]);
        let mut head = false;
        if longest <= HEAD * em && shapes[n].fill.is_some() {
            for stroke in &mut strokes {
                let last = stroke.points.len() - 1;
                for (end, at) in [(0, 0), (1, last)] {
                    if away(&b, stroke.points[at]) <= 0.25 * longest + 0.05 * em {
                        stroke.heads[end] = true;
                        head = true;
                    }
                }
            }
        }
        if head {
            shapes.remove(n);
        } else {
            n += 1;
        }
    }
    let mut n = 0;
    while n < strokes.len() {
        let bent = &strokes[n];
        let b = bounds(&bent.points);
        let mut head = false;
        if bent.points.len() == 3 && (b[2] - b[0]).max(b[3] - b[1]) <= HEAD * em {
            let tip = bent.points[1];
            for (m, stroke) in strokes.iter().enumerate() {
                let last = stroke.points.len() - 1;
                if m != n
                    && (apart(stroke.points[0], tip) <= 0.1 * em
                        || apart(stroke.points[last], tip) <= 0.1 * em)
                {
                    head = true;
                }
            }
            if head {
                for (m, stroke) in strokes.iter_mut().enumerate() {
                    let last = stroke.points.len() - 1;
                    if m != n && apart(stroke.points[0], tip) <= 0.1 * em {
                        stroke.heads[0] = true;
                    }
                    if m != n && apart(stroke.points[last], tip) <= 0.1 * em {
                        stroke.heads[1] = true;
                    }
                }
            }
        }
        if head {
            strokes.remove(n);
        } else {
            n += 1;
        }
    }
    // A cylinder is drawn as its body and, over the top of it, the ellipse
    // of its lid, as wide as the body: one shape.
    let mut n = 0;
    while n < shapes.len() {
        let lid = shapes[n].bounds;
        let body = (0..shapes.len()).find(|m| {
            let b = shapes[*m].bounds;
            *m != n
                && shapes[n].geometry == "ellipse"
                && (b[0] - lid[0]).abs() <= near
                && (b[2] - lid[2]).abs() <= near
                && lid[1] <= b[1] + near
                && lid[3] > b[1]
                && lid[3] < b[3]
                && 2.0 * (lid[3] - lid[1]) <= b[3] - b[1]
        });
        match body {
            Some(body) => {
                shapes[body].geometry = "can";
                shapes[body].bounds[1] = shapes[body].bounds[1].min(lid[1]);
                shapes.remove(n);
            }
            None => n += 1,
        }
    }
    shapes.retain(|shape| {
        shape.bounds[2] - shape.bounds[0] >= LEAST[0] * em
            && shape.bounds[3] - shape.bounds[1] >= LEAST[1] * em
    });
    // The cells of a ruled table are rectangles side by side along and
    // down: no shapes. So is a rectangle beside a cell.
    let beside = |a: &[f64; 4], b: &[f64; 4]| -> Option<bool> {
        let shared = |a0: f64, a1: f64, b0: f64, b1: f64| {
            (a1.min(b1) - a0.max(b0)) > 0.5 * (a1 - a0).min(b1 - b0)
        };
        if ((a[2] - b[0]).abs() <= near || (b[2] - a[0]).abs() <= near)
            && shared(a[1], a[3], b[1], b[3])
        {
            Some(true)
        } else if ((a[3] - b[1]).abs() <= near || (b[3] - a[1]).abs() <= near)
            && shared(a[0], a[2], b[0], b[2])
        {
            Some(false)
        } else {
            None
        }
    };
    let rect = |n: usize| shapes[n].geometry == "rect";
    let mut cell: Vec<bool> = (0..shapes.len())
        .map(|n| {
            let has = |along: bool| {
                (0..shapes.len()).any(|m| {
                    m != n && rect(m) && beside(&shapes[n].bounds, &shapes[m].bounds) == Some(along)
                })
            };
            rect(n) && has(true) && has(false)
        })
        .collect();
    loop {
        let more: Vec<usize> = (0..shapes.len())
            .filter(|n| {
                !cell[*n]
                    && rect(*n)
                    && (0..shapes.len())
                        .any(|m| cell[m] && beside(&shapes[*n].bounds, &shapes[m].bounds).is_some())
            })
            .collect();
        if more.is_empty() {
            break;
        }
        for n in more {
            cell[n] = true;
        }
    }
    let cells = cell.iter().filter(|cell| **cell).count();
    let mut kept = cell.iter().map(|cell| !cell);
    shapes.retain(|_| kept.next().unwrap_or(true));

    // A line joins the shapes it ends at: the smallest its end is at, but
    // not one both its ends are in.
    let inside = |b: &[f64; 4], p: [f64; 2]| {
        p[0] > b[0] + near && p[0] < b[2] - near && p[1] > b[1] + near && p[1] < b[3] - near
    };
    let at = |p: [f64; 2], other: [f64; 2]| {
        (0..shapes.len())
            .filter(|n| {
                let b = &shapes[*n].bounds;
                away(b, p) <= near && !(inside(b, p) && inside(b, other))
            })
            .min_by(|a, b| {
                let area = |n: usize| {
                    let b = &shapes[n].bounds;
                    (b[2] - b[0]) * (b[3] - b[1])
                };
                area(*a).total_cmp(&area(*b))
            })
    };
    let mut connectors = vec![];
    for stroke in &strokes {
        let (first, last) = (stroke.points[0], *stroke.points.last().expect("points"));
        let length: f64 = stroke
            .points
            .windows(2)
            .map(|pair| apart(pair[0], pair[1]))
            .sum();
        let ends = [at(first, last), at(last, first)];
        let joins = match ends {
            [Some(a), Some(b)] => a != b && length >= 0.5 * em,
            [None, None] => false,
            _ => length >= 2.0 * em,
        };
        if !joins {
            continue;
        }
        // Points along the line, for the words that stand by it.
        let mut trace = vec![];
        for pair in stroke.points.windows(2) {
            let steps = (apart(pair[0], pair[1]) / (0.5 * em).max(1e-6))
                .ceil()
                .max(1.0) as usize;
            for step in 0..steps.min(200) {
                let t = step as f64 / steps as f64;
                trace.push([
                    pair[0][0] + t * (pair[1][0] - pair[0][0]),
                    pair[0][1] + t * (pair[1][1] - pair[0][1]),
                ]);
            }
        }
        trace.push(last);
        connectors.push(Connector {
            ends,
            heads: stroke.heads,
            points: [first, last],
            trace,
        });
    }
    (Graph { shapes, connectors }, cells)
}
