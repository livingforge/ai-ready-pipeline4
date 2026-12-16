//! The shapes a picture of pixels draws and the lines joining them. A shape
//! is a wide area that is not the ground: the inside of an outline or an
//! area filled with a colour. The strokes left when the outlines of the
//! shapes and the letters are taken away are the lines; a line that reaches
//! two shapes joins them, and more strokes than a line has where it meets a
//! shape are an arrowhead.
use super::{
    Word,
    graph::{Connector, Graph, Shape, stroke_like},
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
    // The lines between the shapes a frame holds close off parts of its
    // inside, and what is left of it has no shape of its own. With the
    // areas in its box it fills the box: its rows are theirs together.
    for i in 0..candidates.len() {
        if candidates[i].geometry != "other" {
            continue;
        }
        let [x0, y0, x1, y1] = regions.list[candidates[i].region].bounds;
        let within: Vec<usize> = (0..candidates.len())
            .filter(|j| {
                let o = regions.list[candidates[*j].region].bounds;
                *j != i && o[0] >= x0 && o[1] >= y0 && o[2] <= x1 && o[3] <= y1
            })
            .collect();
        if within.is_empty() {
            continue;
        }
        let own = &candidates[i].spans;
        let edge = |y: usize| {
            own.row(y)
                .is_some_and(|(a, b)| 10 * (b - a + 1) >= 8 * (x1 - x0 + 1))
        };
        if !edge(y0 + 2) || !edge(y1.saturating_sub(2)) {
            continue;
        }
        let rows: Vec<Option<(usize, usize)>> = (y0..=y1)
            .map(|y| {
                within
                    .iter()
                    .filter_map(|j| candidates[*j].spans.row(y))
                    .chain(own.row(y))
                    .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
            })
            .collect();
        let whole =
            |row: &Option<(usize, usize)>| row.is_some_and(|(a, b)| a <= x0 + 2 && b + 2 >= x1);
        let full = rows.iter().filter(|row| whole(row)).count();
        if 10 * full < 9 * rows.len() {
            continue;
        }
        // A row a line lies along is as long as those over and under it.
        let mut rows = rows;
        for n in 0..rows.len() {
            if !whole(&rows[n])
                && rows[n.saturating_sub(limit)..n].iter().any(whole)
                && rows[n + 1..(n + 1 + limit).min(rows.len())]
                    .iter()
                    .any(whole)
            {
                rows[n] = Some((x0, x1));
            }
        }
        let shape = geometry(
            &rows
                .iter()
                .map(|row| row.map(|(a, b)| (a as f64, b as f64 + 1.0)))
                .collect::<Vec<_>>(),
        );
        if shape != "other" {
            candidates[i].geometry = shape;
            candidates[i].spans = Spans { top: y0, rows };
        }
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
    // the table is. A scan blots the crossings of the rules, a turned or
    // noisy picture wears them, and the cells show rounded corners: shapes
    // drawn rounded stand apart, with the ground between them, and are not
    // beside each other.
    let rect = |i: usize| matches!(candidates[i].geometry, "rect" | "roundRect");
    // A cell too small to be a shape is a cell all the same: an area that
    // fills its box, as the low heading row of a table has.
    let boxed = |region: usize| {
        let found = &regions.list[region];
        let b = found.bounds;
        !regions.grounded(region) && 10 * found.area >= 9 * (b[2] - b[0] + 1) * (b[3] - b[1] + 1)
    };
    // Cells beside each other have an edge in line: a shape beside the
    // areas the lines running out of it close off has none with them.
    let level = |i: usize, other: usize, side: usize| {
        let a = regions.list[candidates[i].region].bounds;
        let b = regions.list[candidates[other].region].bounds;
        let near = limit / 2 + 2;
        if side < 2 {
            a[1].abs_diff(b[1]) <= near || a[3].abs_diff(b[3]) <= near
        } else {
            a[0].abs_diff(b[0]) <= near || a[2].abs_diff(b[2]) <= near
        }
    };
    let mut cell: Vec<bool> = (0..candidates.len())
        .map(|i| {
            let at = |sides: [usize; 2]| {
                beside[i].iter().any(|(other, side)| {
                    sides.contains(side) && rect(*other) && level(i, *other, *side)
                }) || candidates[i].beside.iter().any(|(region, side)| {
                    sides.contains(side) && !of_region.contains_key(region) && boxed(*region)
                })
            };
            rect(i) && !lid[i] && at([0, 1]) && at([2, 3])
        })
        .collect();
    loop {
        let more: Vec<usize> = (0..candidates.len())
            .filter(|i| {
                !cell[*i]
                    && rect(*i)
                    && beside[*i]
                        .iter()
                        .any(|(other, side)| cell[*other] && level(*i, *other, *side))
            })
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
    // The lines between two frames close off the ground between them
    // too, beside the pieces they part the insides of the frames into,
    // which are no shapes: an area of the ground's colour beside any other
    // is looked at the same way.
    let ground = regions.ground_colour();
    let bare = |i: usize| apart(regions.list[candidates[i].region].colour, ground) <= 12;
    let kept: Vec<usize> = (0..candidates.len())
        .filter(|i| {
            let walled = beside[*i].iter().any(|(other, _)| shaped[*other])
                || (bare(*i) && !beside[*i].is_empty());
            shaped[*i] && !(walled && closed_off(*i))
        })
        .collect();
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
    // An area too small to be a shape is a stroke all the same: a large
    // arrowhead is one.
    let massive: Vec<bool> = (0..regions.list.len())
        .map(|r| {
            let [x0, y0, x1, y1] = regions.list[r].bounds;
            wide[r]
                && (x1 - x0 + 1) as f64 >= LEAST[0] * em
                && (y1 - y0 + 1) as f64 >= LEAST[1] * em
        })
        .collect();
    let count = width * height;
    let mut stroke = vec![false; count];
    let mut strokes = 0usize;
    for (i, on) in stroke.iter_mut().enumerate() {
        if !massive[regions.label[i] as usize] && apart(regions.colour(i), ground) >= INKED {
            *on = true;
            strokes += 1;
        }
    }
    if strokes as f64 > MAX_STROKES * count as f64 {
        return Boxes { graph, cells };
    }
    for word in words {
        // A letter a line may have been read as hides no strokes: were it
        // a letter, its own strokes are too few to be a line.
        if stroke_like(&word.text) {
            continue;
        }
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
    // The shapes each shape holds, and where lines crossed into one.
    let held: Vec<Vec<usize>> = (0..graph.shapes.len())
        .map(|outer| {
            let b = &graph.shapes[outer].bounds;
            (0..graph.shapes.len())
                .filter(|inner| {
                    let a = &graph.shapes[*inner].bounds;
                    *inner != outer
                        && a[0] >= b[0] - 1.0
                        && a[1] >= b[1] - 1.0
                        && a[2] <= b[2] + 1.0
                        && a[3] <= b[3] + 1.0
                        && (a[2] - a[0]) * (a[3] - a[1]) < (b[2] - b[0]) * (b[3] - b[1])
                })
                .collect()
        })
        .collect();
    let mut crossings: Vec<(usize, [f64; 2])> = vec![];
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
        if ends.len() > MAX_ENDS || length < em {
            continue;
        }
        // As thick as its strokes are in the middle half of its length:
        // most strokes of a short line with a head at either end are those
        // of the heads. Of all its strokes where none lie there.
        let middle = |i: &&usize| {
            let (at, from, to) = if x1 - x0 >= y1 - y0 {
                (*i % width, x0, x1)
            } else {
                (*i / width, y0, y1)
            };
            4 * (at - from) >= to - from && 4 * (to - at) >= to - from
        };
        let within: Vec<usize> = line.strokes.iter().filter(middle).copied().collect();
        let strokes = if within.is_empty() {
            &line.strokes
        } else {
            &within
        };
        let step = (strokes.len() / 400).max(1);
        let mut runs: Vec<usize> = strokes.iter().step_by(step).map(|i| run(*i)).collect();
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
        // A dashed line has fewer strokes than its length: how many lie
        // further along tells nothing of it.
        let dashed = (line.strokes.len() as f64) < 0.85 * length * thick;
        let headed = |by: usize, beyond: usize| {
            let plain = along as f64 * thick;
            let beyond = beyond as f64;
            // On a line a few times as long as an arrowhead only: the
            // shape at the other end of a shorter one takes strokes from
            // beyond, and what is left of them tells nothing.
            let plain = if beyond >= 0.5 * plain && !dashed && length >= 4.0 * along as f64 {
                beyond.min(1.5 * plain)
            } else {
                plain
            };
            by as f64 >= HEAD * plain
        };
        let head = |shape: usize| {
            let touch = &line.touches[&shape];
            headed(touch.by, touch.beyond)
        };
        // The strokes of a line go on where it stops short: a dashed line
        // is parted where the outline of a frame it crosses was taken away,
        // and its strokes beyond are other lines. From `at` the `way` the
        // line runs, the shape that holds no others the strokes lead to,
        // where, and whether with an arrowhead.
        let follow = |at: [f64; 2], way: [f64; 2]| -> Option<(usize, [f64; 2], bool)> {
            let reach = (width as f64).hypot(height as f64) as usize;
            let mut drawn = 0usize;
            let leaf = |x: f64, y: f64| {
                (0..graph.shapes.len())
                    .find(|shape| held[*shape].is_empty() && graph.shapes[*shape].holds(x, y))
            };
            // Strokes in a shape are of the shape.
            if leaf(at[0], at[1]).is_some() {
                return None;
            }
            for step in 1..reach {
                let t = step as f64;
                let (x, y) = (at[0] + way[0] * t, at[1] + way[1] * t);
                if x < 0.0 || y < 0.0 || x >= width as f64 || y >= height as f64 {
                    return None;
                }
                let hit = leaf(x, y);
                if let Some(hit) = hit {
                    if t > (2 * gap) as f64 + walls[hit] as f64 && (drawn as f64) < 0.3 * t {
                        return None;
                    }
                    // The strokes by the shape there, as those of a line
                    // that touches it are counted.
                    let by = 2 * along as i64;
                    let (mut first, mut beyond) = (0usize, 0usize);
                    for dy in -by..=by {
                        for dx in -by..=by {
                            let (px, py) = (x as i64 + dx, y as i64 + dy);
                            if px < 0 || py < 0 || px as usize >= width || py as usize >= height {
                                continue;
                            }
                            let i = py as usize * width + px as usize;
                            if stroke[i] && near[i] != 0 && (near[i] & SHAPE) as usize - 1 == hit {
                                if near[i] & FIRST != 0 {
                                    first += 1;
                                } else {
                                    beyond += 1;
                                }
                            }
                        }
                    }
                    return Some((hit, [x, y], headed(first, beyond)));
                }
                // The strokes by the way, further off the further along.
                let off = 2 + step / 40;
                let found = (0..=2 * off).any(|n| {
                    let d = n as f64 - off as f64;
                    let (px, py) = (x - way[1] * d, y + way[0] * d);
                    px >= 0.0
                        && py >= 0.0
                        && (px as usize) < width
                        && (py as usize) < height
                        && stroke[py as usize * width + px as usize]
                });
                drawn += usize::from(found);
                if step >= 2 * along && (drawn as f64) < 0.3 * t {
                    return None;
                }
            }
            None
        };
        // The way the line runs where it ends at `at`: from its strokes
        // further back.
        let onward = |at: [f64; 2]| -> Option<[f64; 2]> {
            let away = |p: &[f64; 2]| (p[0] - at[0]).hypot(p[1] - at[1]);
            let back = trace
                .iter()
                .filter(|p| away(p) <= 6.0 * along as f64)
                .max_by(|a, b| away(a).total_cmp(&away(b)))?;
            let far = away(back);
            (far >= 3.0).then(|| [(at[0] - back[0]) / far, (at[1] - back[1]) / far])
        };
        let mut met: Vec<(usize, [f64; 2], bool)> = vec![];
        let mut passed: Vec<(usize, [f64; 2])> = vec![];
        for end in &ends {
            // An end at the outline of a frame, the line running into it.
            let at = point(*end);
            let inner = (!held[*end].is_empty())
                .then(|| onward(at))
                .flatten()
                .filter(|way| {
                    let deep = 2.0 * walls[*end] as f64 + gap as f64 + 4.0;
                    graph.shapes[*end].holds(at[0] + way[0] * deep, at[1] + way[1] * deep)
                })
                .and_then(|way| follow(at, way));
            let end = match inner {
                Some(inner) => {
                    passed.push((inner.0, at));
                    inner
                }
                None => (*end, at, head(*end)),
            };
            if !met.iter().any(|(shape, ..)| *shape == end.0) {
                met.push(end);
            }
        }
        // An end at no shape: the strokes furthest from the end found, or
        // those furthest from each other.
        if met.len() < 2 && !trace.is_empty() {
            let furthest = |from: [f64; 2]| {
                trace
                    .iter()
                    .copied()
                    .max_by(|a, b| {
                        (a[0] - from[0])
                            .hypot(a[1] - from[1])
                            .total_cmp(&(b[0] - from[0]).hypot(b[1] - from[1]))
                    })
                    .unwrap_or(from)
            };
            let loose: Vec<[f64; 2]> = match ends.first() {
                Some(end) => vec![furthest(point(*end))],
                None => {
                    let one = furthest(trace[0]);
                    vec![one, furthest(one)]
                }
            };
            for at in loose {
                if let Some(end) = onward(at).and_then(|way| follow(at, way))
                    && !met.iter().any(|(shape, ..)| *shape == end.0)
                {
                    met.push(end);
                }
            }
        }
        // Strokes that touch no shape are a line where they lead to two.
        if met.is_empty() || (ends.is_empty() && met.len() < 2) {
            continue;
        }
        crossings.extend(passed);
        match met[..] {
            [(only, from, headed)] => {
                // A line from a shape to nothing is one only when long.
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
                        heads: [headed, false],
                        points: [from, far],
                        trace,
                    });
                }
            }
            [a, b] => graph.connectors.push(Connector {
                ends: [Some(a.0), Some(b.0)],
                heads: [a.2, b.2],
                points: [a.1, b.1],
                trace,
            }),
            _ => {
                // A line that forks runs from each end without an arrowhead
                // to each with one; where all are alike, between each two.
                type End = (usize, [f64; 2], bool);
                let (to, from): (Vec<&End>, Vec<&End>) = met.iter().partition(|end| end.2);
                // Without arrowheads, a line from one shape that forks to
                // shapes in a row (as that of a chart of who reports to
                // whom) runs from the one to each of the row: the one end
                // that lies off the level, or the upright, the others
                // share.
                let root = if to.is_empty() {
                    [1, 0].into_iter().find_map(|axis| {
                        (0..met.len()).find(|n| {
                            let others: Vec<f64> = met
                                .iter()
                                .enumerate()
                                .filter(|(m, _)| m != n)
                                .map(|(_, end)| end.1[axis])
                                .collect();
                            let (least, most) = others
                                .iter()
                                .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
                            most - least <= em
                                && (met[*n].1[axis] < least - 2.0 * em
                                    || met[*n].1[axis] > most + 2.0 * em)
                        })
                    })
                } else {
                    None
                };
                if let Some(root) = root {
                    for (n, end) in met.iter().enumerate() {
                        if n != root {
                            graph.connectors.push(Connector {
                                ends: [Some(met[root].0), Some(end.0)],
                                heads: [false; 2],
                                points: [met[root].1, end.1],
                                trace: trace.clone(),
                            });
                        }
                    }
                } else if to.is_empty() || from.is_empty() {
                    for (n, a) in met.iter().enumerate() {
                        for b in &met[n + 1..] {
                            graph.connectors.push(Connector {
                                ends: [Some(a.0), Some(b.0)],
                                heads: [!to.is_empty(); 2],
                                points: [a.1, b.1],
                                trace: trace.clone(),
                            });
                        }
                    }
                } else {
                    for a in &from {
                        for b in &to {
                            graph.connectors.push(Connector {
                                ends: [Some(a.0), Some(b.0)],
                                heads: [false, true],
                                points: [a.1, b.1],
                                trace: trace.clone(),
                            });
                        }
                    }
                }
            }
        }
    }
    // The strokes left inside the outline such a line crossed are of it.
    graph.connectors.retain(|connector| {
        connector.ends[1].is_some()
            || !crossings.iter().any(|(shape, at)| {
                connector.ends[0] == Some(*shape)
                    && (connector.points[1][0] - at[0]).hypot(connector.points[1][1] - at[1])
                        <= 3.0 * along as f64
            })
    });
    // The parts of one parted line each lead to the same two shapes.
    let mut once: Vec<Connector> = vec![];
    for connector in std::mem::take(&mut graph.connectors) {
        let close =
            |a: &[f64; 2], b: &[f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]) <= 2.0 * along as f64;
        let same = once.iter_mut().find(|other| {
            connector.ends[1].is_some()
                && ((other.ends == connector.ends
                    && close(&other.points[0], &connector.points[0])
                    && close(&other.points[1], &connector.points[1]))
                    || (other.ends[0] == connector.ends[1]
                        && other.ends[1] == connector.ends[0]
                        && close(&other.points[0], &connector.points[1])
                        && close(&other.points[1], &connector.points[0])))
        });
        match same {
            Some(other) => {
                let turned = other.ends != connector.ends;
                for n in 0..2 {
                    other.heads[n] |= connector.heads[if turned { 1 - n } else { n }];
                }
                other.trace.extend(connector.trace);
            }
            None => once.push(connector),
        }
    }
    graph.connectors = once;
    Boxes { graph, cells }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::canvas::{BLACK, Canvas};

    /// The height of the text the tests' pictures are read with: the
    /// height of the canvas's words.
    const EM: f64 = 16.0;

    /// The areas of a canvas, measured with the reach a picture of text
    /// `EM` high is read with.
    fn regions(canvas: &Canvas) -> Regions<'_> {
        let reach = ((0.3 * EM).round() as usize).clamp(2, 10);
        Regions::of(canvas.width, canvas.height, &canvas.pixels, reach)
    }

    fn found(canvas: &Canvas) -> Boxes {
        find(&regions(canvas), &canvas.words, EM)
    }

    #[test]
    fn the_outline_is_the_colour_crossed_furthest_from_the_inside() {
        let (white, grey, black) = ([255; 3], [128; 3], [0; 3]);
        assert_eq!(outline(&[grey, black, grey], white, white), Some(black));
        assert_eq!(outline(&[], white, white), None);
    }

    /// The soft edge of an area without an outline steps from its colour
    /// to the ground's: those steps are no outline, eight either way.
    #[test]
    fn colours_between_the_inside_and_the_outside_are_a_soft_edge_and_no_outline() {
        let (inside, outside) = ([200; 3], [255; 3]);
        assert_eq!(outline(&[[230; 3], [210; 3]], inside, outside), None);
        assert_eq!(outline(&[[192; 3]], inside, outside), None);
        assert_eq!(outline(&[[191; 3]], inside, outside), Some([191; 3]));
        // A channel out of the band between them makes it an outline.
        assert_eq!(
            outline(&[[230, 150, 230]], inside, outside),
            Some([230, 150, 230])
        );
    }

    #[test]
    fn a_step_across_strokes_reaches_a_wide_area_only_within_its_limit() {
        // A white picture parted by a black rule 3 pixels thick at x = 30.
        let mut canvas = Canvas::new(60, 40);
        canvas.fill([30, 0, 32, 39], BLACK);
        let regions = regions(&canvas);
        let wide: Vec<bool> = (0..regions.list.len()).map(|r| regions.wide(r)).collect();
        let right = regions.label[20 * 60 + 45] as usize;
        let (reached, crossed) = across(&regions, &wide, (30, 20), (1, 0), 3).unwrap();
        assert_eq!(reached, right);
        assert_eq!(crossed, [[0; 3]; 3]);
        // Three strokes to cross take more than two steps.
        assert!(across(&regions, &wide, (30, 20), (1, 0), 2).is_none());
        // Off the picture nothing is reached.
        assert!(across(&regions, &wide, (31, 20), (0, -1), 100).is_none());
    }

    #[test]
    fn a_blank_picture_has_no_shapes_lines_or_cells() {
        let canvas = Canvas::new(120, 80);
        let boxes = found(&canvas);
        assert!(boxes.graph.shapes.is_empty());
        assert!(boxes.graph.connectors.is_empty());
        assert_eq!(boxes.cells, 0);
    }

    #[test]
    fn an_outlined_rectangle_is_a_shape_of_its_inside_with_the_outline_for_its_line() {
        let mut canvas = Canvas::new(160, 100);
        canvas.outline([30, 20, 130, 70], BLACK);
        let boxes = found(&canvas);
        assert_eq!(boxes.graph.shapes.len(), 1);
        let shape = &boxes.graph.shapes[0];
        assert_eq!(shape.geometry, "rect");
        // Inside the outline two pixels thick.
        assert_eq!(shape.bounds, [32.0, 22.0, 130.0, 70.0]);
        assert_eq!(shape.line, Some(BLACK));
        assert_eq!(shape.fill, None);
    }

    #[test]
    fn a_filled_box_is_a_shape_with_its_fill_and_no_line() {
        let mut canvas = Canvas::new(160, 100);
        canvas.fill([30, 20, 130, 70], [200, 220, 250]);
        let boxes = found(&canvas);
        assert_eq!(boxes.graph.shapes.len(), 1);
        let shape = &boxes.graph.shapes[0];
        assert_eq!(shape.geometry, "rect");
        assert_eq!(shape.bounds, [30.0, 20.0, 131.0, 71.0]);
        assert_eq!(shape.fill, Some([200, 220, 250]));
        assert_eq!(shape.line, None);
    }

    /// A shape is at least 1.2 text heights wide and 0.9 high: with text
    /// 16 high, 19.2 and 14.4 pixels.
    #[test]
    fn a_box_narrower_or_lower_than_the_least_is_no_shape() {
        let shapes = |w: i64, h: i64| {
            let mut canvas = Canvas::new(100, 80);
            canvas.fill([30, 30, 30 + w - 1, 30 + h - 1], [90, 140, 200]);
            found(&canvas).graph.shapes.len()
        };
        assert_eq!(shapes(20, 20), 1);
        assert_eq!(shapes(19, 20), 0);
        assert_eq!(shapes(20, 15), 1);
        assert_eq!(shapes(20, 14), 0);
    }

    /// An area of the ground's colour at the picture's edge is the ground
    /// a line parts, not a shape: a box cut off by the edge is not one,
    /// unless it is filled with another colour.
    #[test]
    fn a_white_box_the_edge_cuts_off_is_ground_and_a_filled_one_a_shape() {
        let mut canvas = Canvas::new(160, 100);
        canvas.line((0, 20), (80, 20), 2, BLACK);
        canvas.line((0, 70), (80, 70), 2, BLACK);
        canvas.line((80, 20), (80, 71), 2, BLACK);
        assert!(found(&canvas).graph.shapes.is_empty());
        canvas.fill([0, 22, 79, 69], [250, 220, 160]);
        let boxes = found(&canvas);
        assert_eq!(boxes.graph.shapes.len(), 1);
        assert_eq!(boxes.graph.shapes[0].fill, Some([250, 220, 160]));
    }

    #[test]
    fn the_inside_of_a_large_letter_read_as_a_word_is_no_shape() {
        let mut canvas = Canvas::new(120, 100);
        canvas.outline([30, 20, 70, 60], BLACK);
        assert_eq!(found(&canvas).graph.shapes.len(), 1);
        canvas.words.push(Word {
            text: "口".into(),
            rect: [29.0, 19.0, 44.0, 44.0],
            line: 0,
        });
        assert!(found(&canvas).graph.shapes.is_empty());
    }

    /// Two boxes, A at the left and B at the right, joined at their middles
    /// by a line 2 pixels thick, with an arrowhead at B when `head`.
    fn joined(head: bool) -> Canvas {
        let mut canvas = Canvas::new(320, 100);
        canvas.outline([20, 20, 100, 70], BLACK);
        canvas.outline([220, 20, 300, 70], BLACK);
        canvas.line((102, 45), (218, 45), 2, BLACK);
        if head {
            canvas.head((218, 45), (1, 0), BLACK);
        }
        canvas
    }

    #[test]
    fn a_line_between_two_shapes_joins_them_with_an_arrowhead_where_it_has_one() {
        let boxes = found(&joined(true));
        assert_eq!(boxes.graph.shapes.len(), 2);
        assert!(boxes.graph.shapes[0].bounds[0] < boxes.graph.shapes[1].bounds[0]);
        assert_eq!(boxes.graph.connectors.len(), 1);
        let connector = &boxes.graph.connectors[0];
        assert_eq!(connector.ends, [Some(0), Some(1)]);
        assert_eq!(connector.heads, [false, true]);
        // It ends at the right side of A and the left side of B.
        assert!(connector.points[0][0] > 100.0 && connector.points[0][0] < 120.0);
        assert!(connector.points[1][0] > 200.0 && connector.points[1][0] < 220.0);

        let plain = found(&joined(false));
        assert_eq!(plain.graph.connectors.len(), 1);
        assert_eq!(plain.graph.connectors[0].ends, [Some(0), Some(1)]);
        assert_eq!(plain.graph.connectors[0].heads, [false, false]);
    }

    /// A line from a shape that leads to no other is kept only when it
    /// runs on two text heights from the shape.
    #[test]
    fn a_line_from_a_shape_to_nothing_is_one_only_when_long() {
        let line_to = |end: i64| {
            let mut canvas = Canvas::new(260, 100);
            canvas.outline([20, 20, 100, 70], BLACK);
            canvas.line((102, 45), (end, 45), 2, BLACK);
            found(&canvas).graph.connectors
        };
        assert!(line_to(130).is_empty());
        let long = line_to(200);
        assert_eq!(long.len(), 1);
        assert_eq!(long[0].ends, [Some(0), None]);
        assert!(long[0].points[1][0] > 190.0);
    }

    #[test]
    fn the_cells_of_a_ruled_table_are_cells_and_no_shapes() {
        let mut canvas = Canvas::new(200, 140);
        for y in [20, 65, 110] {
            canvas.line((20, y), (180, y), 2, BLACK);
        }
        for x in [20, 100, 180] {
            canvas.line((x, 20), (x, 111), 2, BLACK);
        }
        let boxes = found(&canvas);
        assert_eq!(boxes.cells, 4);
        assert!(boxes.graph.shapes.is_empty());
    }

    /// Where more than a third of the picture is strokes it is no drawing
    /// of lines: the shapes stay and no line is looked for.
    #[test]
    fn no_lines_are_looked_for_in_a_picture_mostly_of_strokes() {
        let mut canvas = joined(true);
        assert_eq!(found(&canvas).graph.connectors.len(), 1);
        let mut taller = Canvas::new(320, 400);
        taller.pixels[..canvas.pixels.len()].copy_from_slice(&canvas.pixels);
        // Below the boxes, two columns of each three black.
        for x in 0..320 {
            if x % 3 != 0 {
                taller.fill([x, 100, x, 399], BLACK);
            }
        }
        canvas = taller;
        let boxes = found(&canvas);
        assert_eq!(boxes.graph.shapes.len(), 2);
        assert!(boxes.graph.connectors.is_empty());
    }
}
