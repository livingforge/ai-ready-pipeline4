//! The shapes a picture of pixels draws and the lines joining them. A shape
//! is a wide area that is not the ground: the inside of an outline or an
//! area filled with a colour. The strokes left when the outlines of the
//! shapes and the letters are taken away are the lines; a line that reaches
//! two shapes joins them, and more strokes than a line has where it meets a
//! shape are an arrowhead.
use super::{
    Word,
    graph::{Connector, Graph, Shape},
    raster::{Regions, Spans, apart, geometry},
};
use std::collections::BTreeMap;

/// How far from the ground's colour a stroke is.
const INKED: i32 = 30;
/// The least width and height of a shape, in heights of the text.
const LEAST: [f64; 2] = [1.2, 0.9];
/// The thickest outline, in heights of the text.
const WALL: f64 = 0.8;
/// How many times the strokes of the line further along an arrowhead has
/// where the line meets a shape.
const HEAD: f64 = 1.4;
/// The most shapes one line may join.
const MAX_ENDS: usize = 6;
/// The most strokes, as a share of the picture, a drawing has.
const MAX_STROKES: f64 = 0.35;

/// The shapes and connectors found, and how many cells of ruled tables.
pub(crate) struct Boxes {
    pub graph: Graph,
    pub cells: usize,
}

/// A wide area that may be a shape.
struct Candidate {
    region: usize,
    spans: Spans,
    geometry: &'static str,
    wall: usize,
    line: Option<[u8; 3]>,
    /// The wide areas beyond its outline, each with the side it lies at:
    /// 0 left, 1 right, 2 above, 3 below.
    beside: Vec<(usize, usize)>,
}

/// The colour of an outline between an area of the colour `inner` and one
/// of the colour `outer`, from the colours crossed between them: the one
/// furthest from the inner colour, unless it lies between the two, as the
/// soft edge of an area without an outline does.
fn outline(crossed: &[[u8; 3]], inner: [u8; 3], outer: [u8; 3]) -> Option<[u8; 3]> {
    let colour = crossed.iter().copied().max_by_key(|c| apart(*c, inner))?;
    let between = (0..3).all(|i| {
        let (low, high) = (inner[i].min(outer[i]), inner[i].max(outer[i]));
        i32::from(colour[i]) >= i32::from(low) - 8 && i32::from(colour[i]) <= i32::from(high) + 8
    });
    (!between).then_some(colour)
}

/// From the pixel `(x, y)` by `(dx, dy)` a step, over strokes, up to `limit`
/// steps: the wide area reached and the colours of the strokes crossed.
fn across(
    regions: &Regions<'_>,
    wide: &[bool],
    (mut x, mut y): (i64, i64),
    (dx, dy): (i64, i64),
    limit: usize,
) -> Option<(usize, Vec<[u8; 3]>)> {
    let mut crossed = vec![];
    for _ in 0..=limit {
        if x < 0 || y < 0 || x >= regions.width as i64 || y >= regions.height as i64 {
            return None;
        }
        let i = y as usize * regions.width + x as usize;
        let region = regions.label[i] as usize;
        if wide[region] {
            return Some((region, crossed));
        }
        crossed.push(regions.colour(i));
        x += dx;
        y += dy;
    }
    None
}

/// The shapes and connectors of a picture with the areas `regions`, the
/// `words` read in it and text `em` high.
pub(crate) fn find(regions: &Regions<'_>, words: &[Word], em: f64) -> Boxes {
    let (width, height) = (regions.width, regions.height);
    let wide: Vec<bool> = (0..regions.list.len()).map(|r| regions.wide(r)).collect();
    let limit = (WALL * em).ceil() as usize;
    let mut candidates: Vec<Candidate> = vec![];
    for r in 0..regions.list.len() {
        if !wide[r] || regions.grounded(r) {
            continue;
        }
        let [x0, y0, x1, y1] = regions.list[r].bounds;
        let (w, h) = ((x1 - x0 + 1) as f64, (y1 - y0 + 1) as f64);
        if w < LEAST[0] * em || h < LEAST[1] * em {
            continue;
        }
        let (fx0, fy0, fx1, fy1) = (x0 as f64, y0 as f64, x1 as f64 + 1.0, y1 as f64 + 1.0);
        // The inside of a large letter is the letter's.
        let lettered = words.iter().any(|word| {
            let b = &word.rect;
            fx0 >= b[0] - 2.0
                && fy0 >= b[1] - 2.0
                && fx1 <= b[0] + b[2] + 2.0
                && fy1 <= b[1] + b[3] + 2.0
        });
        if lettered {
            continue;
        }
        let spans = Spans::of(regions, r);
        let rows: Vec<Option<(f64, f64)>> = spans
            .rows
            .iter()
            .map(|row| row.map(|(a, b)| (a as f64, b as f64 + 1.0)))
            .collect();
        // What lies beyond the outline at three places of each side.
        let mut walls = vec![];
        let mut lines = vec![];
        let mut beside = vec![];
        let mut samples = 0;
        for side in 0..4 {
            for share in [0.25, 0.5, 0.75] {
                samples += 1;
                let found = if side < 2 {
                    let y = y0 + (share * (h - 1.0)) as usize;
                    spans.row(y).and_then(|(a, b)| {
                        let (x, step) = if side == 0 {
                            (a as i64 - 1, -1)
                        } else {
                            (b as i64 + 1, 1)
                        };
                        across(regions, &wide, (x, y as i64), (step, 0), limit)
                    })
                } else {
                    let x = x0 + (share * (w - 1.0)) as usize;
                    let mut column =
                        (y0..=y1).filter(|y| regions.label[y * width + x] as usize == r);
                    let end = if side == 2 {
                        column.next().map(|y| (y as i64 - 1, -1))
                    } else {
                        column.next_back().map(|y| (y as i64 + 1, 1))
                    };
                    end.and_then(|(y, step)| {
                        across(regions, &wide, (x as i64, y), (0, step), limit)
                    })
                };
                if let Some((reached, crossed)) = found {
                    walls.push(crossed.len());
                    lines.extend(outline(
                        &crossed,
                        regions.list[r].colour,
                        regions.list[reached].colour,
                    ));
                    if !beside.contains(&(reached, side)) {
                        beside.push((reached, side));
                    }
                }
            }
        }
        walls.sort_unstable();
        lines.sort_by_key(|c| u32::from(c[0]) + u32::from(c[1]) + u32::from(c[2]));
        candidates.push(Candidate {
            region: r,
            geometry: geometry(&rows),
            spans,
            wall: walls.get(walls.len() / 2).copied().unwrap_or(0),
            // An outline is one most of the way around.
            line: (2 * lines.len() > samples).then(|| lines[lines.len() / 2]),
            beside,
        });
    }
    // The areas that lie beside each other, a wall between, with the side
    // of the first the second lies at.
    let of_region: BTreeMap<usize, usize> = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (c.region, i))
        .collect();
    let mut beside: Vec<Vec<(usize, usize)>> = vec![vec![]; candidates.len()];
    for (i, candidate) in candidates.iter().enumerate() {
        let b = regions.list[candidate.region].bounds;
        for (region, side) in &candidate.beside {
            let Some(other) = of_region.get(region) else {
                continue;
            };
            let o = regions.list[candidates[*other].region].bounds;
            let around = |a: [usize; 4], b: [usize; 4]| {
                a[0] <= b[0] && a[1] <= b[1] && a[2] >= b[2] && a[3] >= b[3]
            };
            if !around(o, b) && !around(b, o) {
                beside[i].push((*other, *side));
                beside[*other].push((i, side ^ 1));
            }
        }
    }
    // A cylinder is drawn as two areas: the ellipse of its lid over its
    // body, as wide as each other. They are one shape.
    let mut lid = vec![false; candidates.len()];
    for i in 0..candidates.len() {
        if candidates[i].geometry != "ellipse" {
            continue;
        }
        let b = regions.list[candidates[i].region].bounds;
        let body = beside[i].iter().find_map(|(other, side)| {
            let o = regions.list[candidates[*other].region].bounds;
            let near = (b[2] - b[0]) / 8 + 3;
            (*side == 3
                && !lid[*other]
                && o[0].abs_diff(b[0]) <= near
                && o[2].abs_diff(b[2]) <= near
                && 2 * (b[3] - b[1]) <= 3 * (o[3] - o[1]))
                .then_some(*other)
        });
        let Some(body) = body else { continue };
        lid[i] = true;
        // The rows of the lid, then those of the body, the wall between
        // them as wide as the body's first.
        let top = candidates[i].spans.clone();
        let under = &mut candidates[body];
        let first = under.spans.rows.iter().flatten().next().copied();
        let mut rows = top.rows;
        rows.resize(under.spans.top.saturating_sub(top.top), first);
        rows.extend(under.spans.rows.iter().copied());
        under.spans = Spans { top: top.top, rows };
        under.geometry = "can";
    }
    for (i, list) in beside.iter_mut().enumerate() {
        list.retain(|(other, _)| !lid[*other] && !lid[i]);
    }
    // The cells of a ruled table are rectangles beside each other along and
    // down: no shapes. So is a rectangle beside a cell, as a heading across
    // the table is.
    let rect = |i: usize| candidates[i].geometry == "rect";
    // A cell too small to be a shape is a cell all the same: an area that
    // fills its box, as the low heading row of a table has.
    let boxed = |region: usize| {
        let found = &regions.list[region];
        let b = found.bounds;
        !regions.grounded(region) && 10 * found.area >= 9 * (b[2] - b[0] + 1) * (b[3] - b[1] + 1)
    };
    let mut cell: Vec<bool> = (0..candidates.len())
        .map(|i| {
            let at = |sides: [usize; 2]| {
                beside[i]
                    .iter()
                    .any(|(other, side)| sides.contains(side) && rect(*other))
                    || candidates[i].beside.iter().any(|(region, side)| {
                        sides.contains(side) && !of_region.contains_key(region) && boxed(*region)
                    })
            };
            rect(i) && !lid[i] && at([0, 1]) && at([2, 3])
        })
        .collect();
    loop {
        let more: Vec<usize> = (0..candidates.len())
            .filter(|i| !cell[*i] && rect(*i) && beside[*i].iter().any(|(other, _)| cell[*other]))
            .collect();
        if more.is_empty() {
            break;
        }
        for i in more {
            cell[i] = true;
        }
    }
    // Lines and the outlines of shapes close off areas of the ground
    // between them. Such an area lies beside a shape, a wall between, and
    // is one of no shape Office draws.
    let shaped: Vec<bool> = (0..candidates.len())
        .map(|i| {
            !cell[i]
                && !lid[i]
                && (candidates[i].geometry != "other"
                    || !beside[i]
                        .iter()
                        .any(|(other, _)| candidates[*other].geometry != "other"))
        })
        .collect();
    // Or it has the outline of the shape it lies beside for a wall:
    // the wall runs on past a corner of the area, the ground (or what the
    // area stands in) on the area's side of it.
    let closed_off = |i: usize| {
        let candidate = &candidates[i];
        let [x0, y0, x1, y1] = regions.list[candidate.region].bounds.map(|n| n as i64);
        let wall = candidate.wall as i64;
        let far = ((0.5 * em) as i64).max(4);
        let stroke = |x: i64, y: i64| {
            x >= 0
                && y >= 0
                && x < width as i64
                && y < height as i64
                && !wide[regions.label[y as usize * width + x as usize] as usize]
        };
        let open = |reached: usize| {
            regions.grounded(reached)
                || of_region.get(&reached).is_some_and(|outer| {
                    let o = regions.list[candidates[*outer].region]
                        .bounds
                        .map(|n| n as i64);
                    o[0] <= x0 && o[1] <= y0 && o[2] >= x1 && o[3] >= y1
                })
        };
        // Each side's wall, past each of its ends: `level` walls lie at
        // `at` across and run on to `past` along; `inward` steps to the
        // area's side.
        let mut walls = vec![];
        for (at, inward) in [(y0 - 1 - wall / 2, 1), (y1 + 1 + wall / 2, -1)] {
            for (corner, outward) in [(x0 - 1 - wall, -1), (x1 + 1 + wall, 1)] {
                walls.push((true, at, inward, corner, outward));
            }
        }
        for (at, inward) in [(x0 - 1 - wall / 2, 1), (x1 + 1 + wall / 2, -1)] {
            for (corner, outward) in [(y0 - 1 - wall, -1), (y1 + 1 + wall, 1)] {
                walls.push((false, at, inward, corner, outward));
            }
        }
        walls
            .into_iter()
            .any(|(level, at, inward, corner, outward)| {
                let place = |along: i64| if level { (along, at) } else { (at, along) };
                let (near, past) = (corner + outward * far / 2, corner + outward * far);
                let (nx, ny) = place(near);
                let (px, py) = place(past);
                stroke(nx, ny)
                    && stroke(px, py)
                    && across(
                        regions,
                        &wide,
                        (px, py),
                        if level { (0, inward) } else { (inward, 0) },
                        limit,
                    )
                    .is_some_and(|(reached, _)| open(reached))
            })
    };
    let kept: Vec<usize> = (0..candidates.len())
        .filter(|i| {
            shaped[*i] && !(beside[*i].iter().any(|(other, _)| shaped[*other]) && closed_off(*i))
        })
        .collect();
    let ground = regions.ground_colour();
    let shapes: Vec<Shape> = kept
        .iter()
        .map(|i| {
            let candidate = &candidates[*i];
            let region = &regions.list[candidate.region];
            // The box of its rows: a cylinder's are those of two areas.
            let spans = &candidate.spans;
            let (x0, x1) = spans
                .rows
                .iter()
                .flatten()
                .fold((usize::MAX, 0), |(x0, x1), (a, b)| (x0.min(*a), x1.max(*b)));
            let (y0, y1) = (spans.top, spans.top + spans.rows.len() - 1);
            Shape {
                geometry: candidate.geometry,
                bounds: [x0 as f64, y0 as f64, x1 as f64 + 1.0, y1 as f64 + 1.0],
                fill: (apart(region.colour, ground) > 12).then_some(region.colour),
                line: candidate.line.filter(|c| apart(*c, region.colour) >= INKED),
                spans: Some(candidate.spans.clone()),
            }
        })
        .collect();
    let cells = cell.iter().filter(|cell| **cell).count();
    let mut graph = Graph {
        shapes,
        connectors: vec![],
    };
    if graph.shapes.is_empty() {
        return Boxes { graph, cells };
    }

    // The strokes: what is thin and not of the ground's colour, without the
    // words read.
    let count = width * height;
    let mut stroke = vec![false; count];
    let mut strokes = 0usize;
    for (i, on) in stroke.iter_mut().enumerate() {
        if !wide[regions.label[i] as usize] && apart(regions.colour(i), ground) >= INKED {
            *on = true;
            strokes += 1;
        }
    }
    if strokes as f64 > MAX_STROKES * count as f64 {
        return Boxes { graph, cells };
    }
    for word in words {
        let b = &word.rect;
        let (x0, y0) = (
            (b[0] - 1.0).max(0.0) as usize,
            (b[1] - 1.0).max(0.0) as usize,
        );
        let x1 = ((b[0] + b[2] + 1.0).ceil().max(0.0) as usize).min(width);
        let y1 = ((b[1] + b[3] + 1.0).ceil().max(0.0) as usize).min(height);
        for y in y0..y1 {
            stroke[y * width..][x0.min(x1)..x1].fill(false);
        }
    }
    // How far apart strokes of one line may be, as those of a dashed one
    // are; how far along a line an arrowhead is looked for.
    let along = ((0.8 * em).round() as usize).clamp(8, 32);
    const TIGHT: u32 = 1 << 31;
    const FIRST: u32 = 1 << 30;
    const SHAPE: u32 = !(TIGHT | FIRST);
    let mut near = vec![0u32; count];
    // Each shape's outline is taken away; what is by a shape is marked as
    // by it, closely where a line touches it.
    let walls: Vec<usize> = kept.iter().map(|i| candidates[*i].wall + 2).collect();
    // A line that crosses an outline is one across what is taken away.
    let gap = ((0.35 * em).round() as usize)
        .max(walls.iter().copied().max().unwrap_or(0) + 1)
        .clamp(3, 12);
    let ring = |shape: usize, by: usize, mark: &mut dyn FnMut(usize)| {
        let spans = graph.shapes[shape]
            .spans
            .as_ref()
            .expect("found among pixels");
        let (top, rows) = spans.grown(by);
        for (n, row) in rows.iter().enumerate() {
            let y = top + n;
            let Some((a, b)) = *row else { continue };
            if y >= height {
                break;
            }
            let own = spans.row(y);
            for x in a..=b.min(width - 1) {
                if own.is_none_or(|(c, d)| x < c || x > d) {
                    mark(y * width + x);
                }
            }
        }
    };
    for (shape, wall) in walls.iter().enumerate() {
        ring(shape, *wall, &mut |i| stroke[i] = false);
    }
    // What is by a shape is the shape's nearest it: where a line touches
    // it, along the line as far as an arrowhead reaches, and as far again.
    let mut rings = [gap + 2, along, 2 * along];
    rings.sort_unstable();
    for by in rings {
        let marks = (if by <= gap + 2 { TIGHT } else { 0 }) | (if by <= along { FIRST } else { 0 });
        for (shape, wall) in walls.iter().enumerate() {
            ring(shape, wall + by, &mut |i| {
                if near[i] == 0 {
                    near[i] = (shape as u32 + 1) | marks;
                }
            });
        }
    }

    // The strokes within the gap of each other are one line.
    let mut node = vec![u32::MAX; count];
    let mut at: Vec<usize> = vec![];
    for (i, on) in stroke.iter().enumerate() {
        if *on {
            node[i] = at.len() as u32;
            at.push(i);
        }
    }
    let mut parent: Vec<u32> = (0..at.len() as u32).collect();
    fn root(parent: &mut [u32], mut i: u32) -> u32 {
        while parent[i as usize] != i {
            parent[i as usize] = parent[parent[i as usize] as usize];
            i = parent[i as usize];
        }
        i
    }
    let gap = gap as i64;
    for (n, i) in at.iter().enumerate() {
        let (x, y) = ((i % width) as i64, (i / width) as i64);
        for dy in 0..=gap {
            if y + dy >= height as i64 {
                break;
            }
            let from = if dy == 0 { 1 } else { -gap };
            for dx in from..=gap {
                let other = x + dx;
                if other < 0 || other >= width as i64 {
                    continue;
                }
                let j = node[(y + dy) as usize * width + other as usize];
                if j != u32::MAX {
                    let (a, b) = (root(&mut parent, n as u32), root(&mut parent, j));
                    if a != b {
                        parent[a.max(b) as usize] = a.min(b);
                    }
                }
            }
        }
    }

    /// Where a line meets a shape: how many of its strokes touch the shape,
    /// their sum, how many lie along it as far as an arrowhead reaches and
    /// how many as far again.
    #[derive(Default)]
    struct Touch {
        tight: usize,
        sum: [f64; 2],
        by: usize,
        beyond: usize,
    }
    #[derive(Default)]
    struct Line {
        strokes: Vec<usize>,
        touches: BTreeMap<usize, Touch>,
    }
    let mut lines: BTreeMap<u32, Line> = BTreeMap::new();
    for (n, i) in at.iter().enumerate() {
        let line = lines.entry(root(&mut parent, n as u32)).or_default();
        line.strokes.push(*i);
        let by = near[*i];
        if by != 0 {
            let touch = line.touches.entry((by & SHAPE) as usize - 1).or_default();
            if by & FIRST != 0 {
                touch.by += 1;
            } else {
                touch.beyond += 1;
            }
            if by & TIGHT != 0 {
                touch.tight += 1;
                touch.sum[0] += (i % width) as f64 + 0.5;
                touch.sum[1] += (i / width) as f64 + 0.5;
            }
        }
    }
    // How long the run of strokes through the pixel `i` is, along and down.
    let run = |i: usize| {
        let (x, y) = (i % width, i / width);
        let count = |step: &dyn Fn(usize) -> Option<usize>| {
            (1..64)
                .map_while(|n| step(n).filter(|j| stroke[*j]))
                .count()
        };
        let level =
            1 + count(&|n| (x + n < width).then(|| i + n)) + count(&|n| (x >= n).then(|| i - n));
        let upright = 1
            + count(&|n| (y + n < height).then(|| i + n * width))
            + count(&|n| (y >= n).then(|| i - n * width));
        level.min(upright)
    };
    for line in lines.values() {
        let [mut x0, mut y0, mut x1, mut y1] = [usize::MAX, usize::MAX, 0, 0];
        for i in &line.strokes {
            let (x, y) = (i % width, i / width);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        let length = ((x1 - x0) as f64).hypot((y1 - y0) as f64);
        let trace: Vec<[f64; 2]> = line
            .strokes
            .iter()
            .step_by((line.strokes.len() / 200).max(1))
            .map(|i| [(i % width) as f64 + 0.5, (i / width) as f64 + 0.5])
            .collect();
        // A line that runs on into a shape crosses its outline: it ends at
        // a shape inside, not at this one.
        let crossed = |shape: usize| {
            let deep = (0.5 * em).max(walls[shape] as f64 + 1.0);
            let spans = graph.shapes[shape]
                .spans
                .as_ref()
                .expect("found among pixels");
            trace
                .iter()
                .filter(|p| {
                    [
                        (0.0, 0.0),
                        (-deep, 0.0),
                        (deep, 0.0),
                        (0.0, -deep),
                        (0.0, deep),
                    ]
                    .iter()
                    .all(|(dx, dy)| spans.holds(p[0] + dx, p[1] + dy))
                })
                .count()
                >= 2
        };
        let ends: Vec<usize> = line
            .touches
            .iter()
            .filter(|(shape, touch)| touch.tight > 0 && !crossed(**shape))
            .map(|(shape, _)| *shape)
            .collect();
        if ends.is_empty() || ends.len() > MAX_ENDS || length < em {
            continue;
        }
        let step = (line.strokes.len() / 400).max(1);
        let mut runs: Vec<usize> = line.strokes.iter().step_by(step).map(|i| run(*i)).collect();
        runs.sort_unstable();
        let thick = runs[runs.len() / 2].max(1) as f64;
        let point = |shape: usize| {
            let touch = &line.touches[&shape];
            [
                touch.sum[0] / touch.tight as f64,
                touch.sum[1] / touch.tight as f64,
            ]
        };
        // An arrowhead has more strokes than the line has further along;
        // than a line as thick as this one has, where it turns away or
        // meets another arrowhead there.
        let head = |shape: usize| {
            let touch = &line.touches[&shape];
            let plain = along as f64 * thick;
            let beyond = touch.beyond as f64;
            let plain = if beyond >= 0.5 * plain {
                beyond.min(1.5 * plain)
            } else {
                plain
            };
            touch.by as f64 >= HEAD * plain
        };
        match ends[..] {
            [only] => {
                // A line from a shape to nothing is one only when long.
                let from = point(only);
                let far = trace
                    .iter()
                    .copied()
                    .max_by(|a, b| {
                        (a[0] - from[0])
                            .hypot(a[1] - from[1])
                            .total_cmp(&(b[0] - from[0]).hypot(b[1] - from[1]))
                    })
                    .unwrap_or(from);
                if (far[0] - from[0]).hypot(far[1] - from[1]) >= 2.0 * em {
                    graph.connectors.push(Connector {
                        ends: [Some(only), None],
                        heads: [head(only), false],
                        points: [from, far],
                        trace,
                    });
                }
            }
            [a, b] => graph.connectors.push(Connector {
                ends: [Some(a), Some(b)],
                heads: [head(a), head(b)],
                points: [point(a), point(b)],
                trace,
            }),
            _ => {
                // A line that forks runs from each end without an arrowhead
                // to each with one; where all are alike, between each two.
                let (to, from): (Vec<usize>, Vec<usize>) = ends.iter().partition(|end| head(**end));
                if to.is_empty() || from.is_empty() {
                    for (n, a) in ends.iter().enumerate() {
                        for b in &ends[n + 1..] {
                            graph.connectors.push(Connector {
                                ends: [Some(*a), Some(*b)],
                                heads: [!to.is_empty(); 2],
                                points: [point(*a), point(*b)],
                                trace: trace.clone(),
                            });
                        }
                    }
                } else {
                    for a in &from {
                        for b in &to {
                            graph.connectors.push(Connector {
                                ends: [Some(*a), Some(*b)],
                                heads: [false, true],
                                points: [point(*a), point(*b)],
                                trace: trace.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
    Boxes { graph, cells }
}
