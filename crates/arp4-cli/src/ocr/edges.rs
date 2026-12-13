//! Where a picture changes from one shade to another along a straight
//! line: the thin lines of a table too faint to be told from their ground by
//! how dark they are, the edges of the shades its cells are filled with, and
//! the gaps left between filled cells. A change is told from the two pixels
//! on either side of it alone, so it is found on any ground, light or dark,
//! and beside any other shade.
//!
//! What is found is a guess at what parts cells: the layouts made with and
//! without it are compared ([`disagreement`]) and the one that fits the
//! picture best is kept.
use crate::document_source::page_layout::Rule;

/// The least two pixels differ by, of 255 in the channel they differ most
/// in, to be of two shades.
const STEP: i32 = 8;
/// How wide, in heights of the text, the strip between two changes may be
/// and be one line or one gap between cells.
const STRIP: f64 = 0.8;

/// How far two pixels are apart: the most any of their channels differ.
fn apart(a: &[u8], b: &[u8]) -> i32 {
    (0..3)
        .map(|c| (i32::from(a[c]) - i32::from(b[c])).abs())
        .max()
        .unwrap_or(0)
}

/// How much pixels side by side differ where the picture is of one shade:
/// the middle of what a few of them differ by. A picture saved with loss or
/// scanned has a grain that is no change of shade.
fn grain(width: usize, height: usize, pixels: &[u8]) -> i32 {
    let mut counts = [0usize; 256];
    let mut total = 0;
    for y in (0..height).step_by(5) {
        for x in (0..width.saturating_sub(1)).step_by(3) {
            let i = 4 * (y * width + x);
            counts[apart(&pixels[i..i + 3], &pixels[i + 4..i + 7]) as usize] += 1;
            total += 1;
        }
    }
    let mut seen = 0;
    for (step, count) in counts.iter().enumerate() {
        seen += count;
        if 2 * seen >= total {
            return step as i32;
        }
    }
    0
}

/// A change of shade along a row or column of pixels.
#[derive(Clone, Copy)]
struct Run {
    line: usize,
    from: usize,
    to: usize,
}

/// The straight changes of shade in a picture of `width` by `height`
/// opaque BGRA `pixels` whose text is `em` high and whose words stand at
/// `words` (`[x, y, width, height]`): each a line where the picture is one
/// shade on one side and another on the other for three heights of text or
/// more, in one stretch or in stretches along one line that each pass a
/// row of text and hold no word: the edge between two cells is as long as
/// the cell is, and is drawn anew past each line that crosses it. Two
/// changes close together with nothing between them (the two sides of a
/// thin line, of a gap between filled cells) are one, in their middle.
/// Changes along a line of text, as the strokes of its letters make, are
/// none. In pixels.
pub(super) fn separators(
    width: usize,
    height: usize,
    pixels: &[u8],
    em: f64,
    words: &[[f64; 4]],
) -> Vec<Rule> {
    if width < 3 || height < 3 || pixels.len() < width * height * 4 {
        return vec![];
    }
    let step = STEP.max(4 * grain(width, height, pixels) + 4);
    let least = (3.0 * em).max(24.0);
    // The shortest stretch of a change: longer than a stroke of a letter.
    let short = (1.2 * em).max(10.0) as usize;
    let mut found = vec![];
    for level in [true, false] {
        let (count, length) = if level {
            (height, width)
        } else {
            (width, height)
        };
        let at = |line: usize, along: usize| {
            if level {
                4 * (line * width + along)
            } else {
                4 * (along * width + line)
            }
        };
        let differs = |line: usize, along: usize| {
            let (a, b) = (at(line - 1, along), at(line + 1, along));
            apart(&pixels[a..a + 3], &pixels[b..b + 3]) >= step
        };
        // Whether both sides of a change are of one shade each, or of a
        // few along it: beside the strokes of a line of letters, blurred
        // into a band or not, the shade goes up and down all along. Each
        // side is looked at half a height of text at a time; the middle of
        // how far its shades range there is under half of what the two
        // sides differ by.
        let window = ((0.5 * em) as usize).max(4);
        let even = |line: usize, from: usize, to: usize| {
            let mut steps: Vec<i32> = (from..to)
                .map(|along| {
                    let (a, b) = (at(line - 1, along), at(line + 1, along));
                    apart(&pixels[a..a + 3], &pixels[b..b + 3])
                })
                .collect();
            steps.sort_unstable();
            let across = steps[steps.len() / 2];
            [line - 1, line + 1].into_iter().all(|side| {
                let mut ranges: Vec<i32> = (from..to)
                    .step_by(window)
                    .map(|start| {
                        let end = (start + window).min(to);
                        (0..3)
                            .map(|c| {
                                let shades = (start..end)
                                    .map(|along| i32::from(pixels[at(side, along) + c]));
                                let (least, most) = shades
                                    .fold((255, 0), |(least, most), n| (least.min(n), most.max(n)));
                                most - least
                            })
                            .max()
                            .unwrap_or(0)
                    })
                    .collect();
                ranges.sort_unstable();
                2 * ranges[ranges.len() / 2] <= across
            })
        };
        let mut runs: Vec<Run> = vec![];
        for line in 1..count - 1 {
            let mut along = 0;
            while along < length {
                if !differs(line, along) {
                    along += 1;
                    continue;
                }
                let from = along;
                let mut to = along + 1;
                let mut next = to;
                while next < length && next - to <= 2 {
                    if differs(line, next) {
                        to = next + 1;
                    }
                    next += 1;
                }
                along = to;
                if to - from >= short && even(line, from, to) {
                    runs.push(Run { line, from, to });
                }
            }
        }
        // The runs of one change: on lines of pixels side by side, along
        // the same stretch.
        let mut parent: Vec<usize> = (0..runs.len()).collect();
        fn root(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }
        let mut first = 0;
        for i in 0..runs.len() {
            while runs[first].line + 1 < runs[i].line {
                first += 1;
            }
            for j in first..i {
                if runs[j].line + 1 >= runs[i].line
                    && runs[j].from < runs[i].to + 3
                    && runs[i].from < runs[j].to + 3
                {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                    parent[a] = b;
                }
            }
        }
        // Each change: where it lies across (the middle of its runs, by
        // their lengths), from where to where it runs and how many lines of
        // pixels it is spread over.
        struct Change {
            weight: f64,
            sum: f64,
            from: usize,
            to: usize,
            lines: (usize, usize),
        }
        let mut changes: std::collections::BTreeMap<usize, Change> = Default::default();
        for (i, &run) in runs.iter().enumerate() {
            let long = (run.to - run.from) as f64;
            let change = changes.entry(root(&mut parent, i)).or_insert(Change {
                weight: 0.0,
                sum: 0.0,
                from: run.from,
                to: run.to,
                lines: (run.line, run.line),
            });
            change.weight += long;
            change.sum += long * run.line as f64;
            change.from = change.from.min(run.from);
            change.to = change.to.max(run.to);
            change.lines = (change.lines.0.min(run.line), change.lines.1.max(run.line));
        }
        let mut edges: Vec<Rule> = changes
            .into_values()
            // A shade that changes over many lines of pixels is no edge.
            .filter(|change| (change.lines.1 - change.lines.0) as f64 <= 0.5 * em.max(8.0))
            .map(|change| Rule {
                level,
                at: change.sum / change.weight + 0.5,
                from: change.from as f64,
                to: change.to as f64,
            })
            .collect();
        edges.sort_by(|a, b| a.at.total_cmp(&b.at));
        // A stretch shorter than three heights of text is of a change
        // where it holds no word and the stretches along its line are that
        // long together.
        let long = |edge: &Rule| edge.to - edge.from >= least;
        let lettered = |edge: &Rule| {
            let middle = (edge.from + edge.to) / 2.0;
            words.iter().any(|w| {
                let (x, y) = if level {
                    (middle, edge.at)
                } else {
                    (edge.at, middle)
                };
                x > w[0] + 1.0 && x < w[0] + w[2] - 1.0 && y > w[1] + 1.0 && y < w[1] + w[3] - 1.0
            })
        };
        let kept: Vec<bool> = edges
            .iter()
            .map(|edge| long(edge) || !lettered(edge))
            .collect();
        let whole: Vec<bool> = (0..edges.len())
            .map(|i| {
                if long(&edges[i]) {
                    return true;
                }
                let along = |j: &usize| kept[*j] && (edges[*j].at - edges[i].at).abs() <= 1.5;
                let before = (0..i)
                    .rev()
                    .take_while(|j| edges[i].at - edges[*j].at <= 1.5);
                let after = (i..edges.len()).take_while(|j| edges[*j].at - edges[i].at <= 1.5);
                kept[i]
                    && before
                        .chain(after)
                        .filter(along)
                        .map(|j| edges[j].to - edges[j].from)
                        .sum::<f64>()
                        >= least
            })
            .collect();
        let mut whole = whole.into_iter();
        edges.retain(|_| whole.next().unwrap_or(false));
        if level {
            // The strokes of letters set side by side change the shade
            // along their line of text.
            edges.retain(|edge| {
                let inside: f64 = words
                    .iter()
                    .filter(|w| edge.at > w[1] + 0.15 * w[3] && edge.at < w[1] + 0.9 * w[3])
                    .map(|w| ((w[0] + w[2]).min(edge.to) - w[0].max(edge.from)).max(0.0))
                    .sum();
                inside < 0.6 * (edge.to - edge.from)
            });
        }
        edges.sort_by(|a, b| a.at.total_cmp(&b.at));
        // Two changes with a narrow strip between them that holds no word
        // are one line, or one gap, in the middle of the strip.
        let held = |a: &Rule, b: &Rule| {
            let (from, to) = (a.from.max(b.from), a.to.min(b.to));
            words.iter().any(|w| {
                let (middle, low, high) = if level {
                    (w[1] + w[3] / 2.0, w[0], w[0] + w[2])
                } else {
                    (w[0] + w[2] / 2.0, w[1], w[1] + w[3])
                };
                middle > a.at && middle < b.at && low < to && high > from
            })
        };
        let mut used = vec![false; edges.len()];
        for i in 0..edges.len() {
            if used[i] {
                continue;
            }
            used[i] = true;
            let a = edges[i];
            let other = (i + 1..edges.len())
                .take_while(|j| edges[*j].at - a.at <= STRIP * em)
                .find(|j| {
                    let b = &edges[*j];
                    let both = a.to.min(b.to) - a.from.max(b.from);
                    !used[*j] && both >= 0.5 * (a.to - a.from).min(b.to - b.from) && !held(&a, b)
                });
            match other {
                Some(j) => {
                    used[j] = true;
                    let b = edges[j];
                    found.push(Rule {
                        level,
                        at: (a.at + b.at) / 2.0,
                        from: a.from.min(b.from),
                        to: a.to.max(b.to),
                    });
                }
                None => found.push(a),
            }
        }
    }
    found
}

/// Words of a picture as a layout has them: where each stands
/// (`[x, y, width, height]`) and the cell it is in.
pub(super) struct Placed {
    pub rect: [f64; 4],
    pub cell: usize,
}

/// How far a layout of the words of a picture is from what the picture
/// shows parting them: the pairs of words next to each other, side by side
/// or one under the other, the layout has otherwise than the lines `shown`
/// between words do. Each is given by its two words and what is amiss:
///
/// - a line runs between the two and the layout has them in one cell;
/// - a line that runs on beside the two would part them if it ran on
///   between them (an upright one above or below, a level one to the left
///   or right), they stand apart by more than words of a cell do, and the
///   layout has them in one cell: two cells filled alike show no edge
///   between them, and are two cells still;
/// - no line runs between the two, none runs on beside them, and the
///   layout has them in two cells, in a table (one of `tables`,
///   `[x0, y0, x1, y1]`) most of whose pairs parted that way have a line
///   between them: such a table shows where its cells part, and the layout
///   parts more.
pub(super) fn disagreement(
    words: &[Placed],
    shown: &[Rule],
    tables: &[[f64; 4]],
    em: f64,
) -> Vec<(usize, usize, &'static str)> {
    let slack = 0.25 * em;
    // Whether a line lies between two words: across between `from` and
    // `to`, passing `along`.
    let between = |level: bool, from: f64, to: f64, along: f64| {
        shown.iter().any(|rule| {
            rule.level == level
                && rule.at >= from - slack
                && rule.at <= to + slack
                && rule.from <= along
                && rule.to >= along
        })
    };
    let table_of = |rect: &[f64; 4]| {
        let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        tables
            .iter()
            .position(|t| x >= t[0] && x <= t[2] && y >= t[1] && y <= t[3])
    };
    // The pairs: each word with the next to its right on its line and the
    // next under it.
    struct Pair {
        words: (usize, usize),
        level: bool,
        ruled: bool,
        /// A line runs on beside the two, where it would part them.
        beside: bool,
        same: bool,
        table: Option<usize>,
    }
    let mut pairs = vec![];
    let mut amiss = vec![];
    for (i, word) in words.iter().enumerate() {
        let a = word.rect;
        let mut right: Option<(f64, usize)> = None;
        let mut under: Option<(f64, usize)> = None;
        for (j, other) in words.iter().enumerate() {
            if i == j {
                continue;
            }
            let b = other.rect;
            let rows = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
            let columns = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
            if rows >= 0.5 * a[3].min(b[3]) && b[0] >= a[0] + a[2] - slack {
                let gap = b[0] - a[0] - a[2];
                if right.is_none_or(|(least, _)| gap < least) {
                    right = Some((gap, j));
                }
            }
            if columns > 0.0 && b[1] >= a[1] + a[3] - slack {
                let gap = b[1] - a[1] - a[3];
                if under.is_none_or(|(least, _)| gap < least) {
                    under = Some((gap, j));
                }
            }
        }
        if let Some((gap, j)) = right {
            let b = words[j].rect;
            let (top, bottom) = (a[1].max(b[1]), (a[1] + a[3]).min(b[1] + b[3]));
            let middle = (top + bottom) / 2.0;
            // A line that runs on over or under the two, between them; words
            // of one cell stand a space apart at most.
            let beside = gap >= em
                && shown.iter().any(|rule| {
                    !rule.level
                        && rule.at > a[0] + a[2]
                        && rule.at < b[0]
                        && (rule.to >= top - 2.0 * em && rule.from <= bottom + 2.0 * em)
                });
            let pair = Pair {
                words: (i, j),
                level: false,
                ruled: between(false, a[0] + a[2], b[0], middle),
                beside,
                same: word.cell == words[j].cell,
                table: table_of(&a).filter(|t| table_of(&b) == Some(*t)),
            };
            if pair.same && !pair.ruled && pair.beside {
                amiss.push((i, j, "a line runs on between"));
            }
            pairs.push(pair);
        }
        if let Some((gap, j)) = under {
            let b = words[j].rect;
            let (left, right) = (a[0].max(b[0]), (a[0] + a[2]).min(b[0] + b[2]));
            let middle = (left + right) / 2.0;
            // A line that runs on to the left or right of the two, between
            // them, within the table they are in (outside any, a few letters
            // away), and would cross no word on its way to them: it would run
            // on into their column. The lines of a cell stand closer than
            // half a line apart.
            let (low, high) = (a[0].min(b[0]), (a[0] + a[2]).max(b[0] + b[2]));
            let table = table_of(&a).filter(|t| table_of(&b) == Some(*t));
            let within = |from: f64, to: f64| match table {
                Some(t) => from >= tables[t][0] - slack && to <= tables[t][2] + slack,
                None => to - from <= 8.0 * em,
            };
            let clear = |at: f64, from: f64, to: f64| {
                within(from, to)
                    && !words.iter().any(|w| {
                        w.rect[0] < to
                            && w.rect[0] + w.rect[2] > from
                            && w.rect[1] < at
                            && w.rect[1] + w.rect[3] > at
                    })
            };
            let beside = gap >= 0.5 * em
                && shown.iter().any(|rule| {
                    rule.level
                        && rule.at > a[1] + a[3]
                        && rule.at < b[1]
                        && (rule.from <= high && rule.to >= low
                            || rule.from > high && clear(rule.at, high, rule.from)
                            || rule.to < low && clear(rule.at, rule.to, low))
                });
            let pair = Pair {
                words: (i, j),
                level: true,
                ruled: between(true, a[1] + a[3], b[1], middle),
                beside,
                same: word.cell == words[j].cell,
                table,
            };
            if pair.same && !pair.ruled && pair.beside {
                amiss.push((i, j, "a line runs on between"));
            }
            pairs.push(pair);
        }
    }
    amiss.extend(
        pairs
            .iter()
            .filter(|pair| pair.ruled && pair.same)
            .map(|pair| (pair.words.0, pair.words.1, "a line between, one cell")),
    );
    for table in 0..tables.len() {
        for level in [true, false] {
            let parted =
                |pair: &&Pair| pair.table == Some(table) && pair.level == level && !pair.same;
            let all = pairs.iter().filter(parted).count();
            let ruled = pairs
                .iter()
                .filter(parted)
                .filter(|pair| pair.ruled)
                .count();
            if all > 0 && 2 * ruled > all {
                amiss.extend(
                    pairs
                        .iter()
                        .filter(parted)
                        .filter(|pair| !pair.ruled && !pair.beside)
                        .map(|pair| (pair.words.0, pair.words.1, "no line between, two cells")),
                );
            }
        }
    }
    amiss
}
