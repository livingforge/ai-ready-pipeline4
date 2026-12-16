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

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of `width` by `height` grey pixels, each as `shade` gives.
    fn picture(width: usize, height: usize, shade: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        (0..width * height)
            .flat_map(|i| {
                let value = shade(i % width, i / width);
                [value, value, value, 255]
            })
            .collect()
    }

    /// The rules found, rounded to tenths of a pixel to compare.
    fn found(rules: &[Rule]) -> Vec<(bool, f64, f64, f64)> {
        let tenth = |n: f64| (n * 10.0).round() / 10.0;
        rules
            .iter()
            .map(|rule| (rule.level, tenth(rule.at), tenth(rule.from), tenth(rule.to)))
            .collect()
    }

    #[test]
    fn two_pixels_are_as_far_apart_as_the_channel_they_differ_most_in() {
        for (a, b, far) in [
            ([0u8, 0, 0], [0u8, 0, 0], 0),
            ([255, 255, 255], [247, 255, 255], 8),
            ([10, 200, 30], [20, 180, 35], 20),
            ([0, 0, 255], [255, 0, 0], 255),
        ] {
            assert_eq!(apart(&a, &b), far, "{a:?} {b:?}");
            assert_eq!(apart(&b, &a), far, "{b:?} {a:?}");
        }
        // The alpha channel is no shade.
        assert_eq!(apart(&[9, 9, 9, 0], &[9, 9, 9, 255]), 0);
    }

    #[test]
    fn the_grain_is_what_pixels_side_by_side_mostly_differ_by() {
        assert_eq!(grain(40, 40, &picture(40, 40, |_, _| 200)), 0);
        // Every other column a little darker, as a picture saved with loss.
        let grainy = picture(40, 40, |x, _| if x % 2 == 0 { 250 } else { 247 });
        assert_eq!(grain(40, 40, &grainy), 3);
        // A few edges in a flat picture are no grain.
        let edged = picture(40, 40, |x, _| if x < 20 { 255 } else { 100 });
        assert_eq!(grain(40, 40, &edged), 0);
    }

    #[test]
    fn a_picture_too_small_or_short_of_pixels_has_no_changes() {
        let flat = picture(2, 50, |_, _| 255);
        assert!(separators(2, 50, &flat, 12.0, &[]).is_empty());
        let lined = picture(100, 100, |_, y| if y == 50 { 240 } else { 255 });
        assert!(separators(100, 100, &lined[..lined.len() - 4], 12.0, &[]).is_empty());
        assert_eq!(separators(100, 100, &lined, 12.0, &[]).len(), 1);
    }

    #[test]
    fn a_faint_thin_line_is_one_rule_in_its_middle() {
        // A row and a column of pixels ten shades off the ground: the two
        // sides of each are one change, in the middle of the line's pixel.
        let pixels = picture(200, 160, |x, y| if y == 50 || x == 120 { 245 } else { 255 });
        let rules = found(&separators(200, 160, &pixels, 12.0, &[]));
        assert_eq!(
            rules,
            [(true, 50.5, 0.0, 200.0), (false, 120.5, 0.0, 160.0)],
            "{rules:?}"
        );
        // A dark line on a dark ground is found alike.
        let dark = picture(200, 160, |_, y| if y == 50 { 30 } else { 40 });
        assert_eq!(
            found(&separators(200, 160, &dark, 12.0, &[])),
            [(true, 50.5, 0.0, 200.0)]
        );
    }

    #[test]
    fn a_change_smaller_than_the_least_step_is_none() {
        // Seven shades is under the step; eight is one.
        let under = picture(200, 100, |_, y| if y == 50 { 248 } else { 255 });
        assert!(separators(200, 100, &under, 12.0, &[]).is_empty());
        let at = picture(200, 100, |_, y| if y == 50 { 247 } else { 255 });
        assert_eq!(separators(200, 100, &at, 12.0, &[]).len(), 1);
    }

    #[test]
    fn the_grain_of_a_picture_raises_the_step_a_change_must_make() {
        // A grain of 3 asks for 4 * 3 + 4 = 16 shades: a line 12 off the
        // ground is lost in it, one 20 off is found.
        let grained = |line: u8| {
            picture(200, 100, move |x, y| {
                let ground = if x % 2 == 0 { 250 } else { 247 };
                if y == 50 { ground - line } else { ground }
            })
        };
        assert!(separators(200, 100, &grained(12), 12.0, &[]).is_empty());
        let rules = found(&separators(200, 100, &grained(20), 12.0, &[]));
        assert_eq!(rules, [(true, 50.5, 0.0, 200.0)], "{rules:?}");
    }

    #[test]
    fn the_edge_between_two_shades_lies_between_their_pixels() {
        // A cell filled from row 50 down: one change, alone, where the
        // fill begins.
        let pixels = picture(200, 100, |_, y| if y >= 50 { 230 } else { 255 });
        let rules = found(&separators(200, 100, &pixels, 12.0, &[]));
        assert_eq!(rules, [(true, 50.0, 0.0, 200.0)], "{rules:?}");
    }

    #[test]
    fn a_shade_that_changes_over_many_rows_is_no_edge() {
        // Five shades a row down forty rows: each row differs from the one
        // two away by ten, but the change is spread far wider than a line.
        let pixels = picture(200, 120, |_, y| {
            (255 - 5 * y.clamp(40, 80).saturating_sub(40)) as u8
        });
        assert!(separators(200, 120, &pixels, 12.0, &[]).is_empty());
    }

    #[test]
    fn stretches_of_a_line_too_short_alone_are_one_change_together() {
        // em 12: a change is three heights of text, 36 pixels, at least.
        // One stretch of 15 is too short; three along one line are long
        // enough together, and each is kept.
        let one = picture(200, 100, |x, y| {
            if y == 50 && (20..35).contains(&x) {
                230
            } else {
                255
            }
        });
        assert!(separators(200, 100, &one, 12.0, &[]).is_empty());
        let three = picture(200, 100, |x, y| {
            if y == 50 && [20..35, 60..75, 100..115].iter().any(|r| r.contains(&x)) {
                230
            } else {
                255
            }
        });
        let rules = found(&separators(200, 100, &three, 12.0, &[]));
        assert_eq!(
            rules,
            [
                (true, 50.5, 20.0, 35.0),
                (true, 50.5, 60.0, 75.0),
                (true, 50.5, 100.0, 115.0)
            ],
            "{rules:?}"
        );
        // A stretch that runs through a word is a stroke of its letters:
        // the two left are too short together.
        let word = [[55.0, 40.0, 25.0, 20.0]];
        let rules = found(&separators(200, 100, &three, 12.0, &word));
        assert!(rules.is_empty(), "{rules:?}");
    }

    #[test]
    fn a_level_change_along_a_line_of_text_is_the_strokes_of_its_letters() {
        // A long edge through the middle of words that cover most of it.
        let pixels = picture(200, 100, |_, y| if y >= 50 { 230 } else { 255 });
        let words = [[0.0, 44.0, 70.0, 12.0], [80.0, 44.0, 70.0, 12.0]];
        assert!(separators(200, 100, &pixels, 12.0, &words).is_empty());
        // Words that cover less than three fifths of it leave it.
        let words = [[0.0, 44.0, 100.0, 12.0]];
        assert_eq!(separators(200, 100, &pixels, 12.0, &words).len(), 1);
        // An upright edge through a word is kept: letters are read along.
        let pixels = picture(100, 200, |x, _| if x >= 50 { 230 } else { 255 });
        let words = [[0.0, 44.0, 100.0, 12.0]];
        assert_eq!(separators(100, 200, &pixels, 12.0, &words).len(), 1);
    }

    #[test]
    fn a_word_in_the_strip_between_two_changes_keeps_them_apart() {
        // A band ten rows high: its two edges are one gap, in its middle,
        // where it holds no word.
        let pixels = picture(
            200,
            100,
            |_, y| if (50..60).contains(&y) { 230 } else { 255 },
        );
        let rules = found(&separators(200, 100, &pixels, 16.0, &[]));
        assert_eq!(rules, [(true, 55.0, 0.0, 200.0)], "{rules:?}");
        let words = [[80.0, 51.0, 40.0, 8.0]];
        let rules = found(&separators(200, 100, &pixels, 16.0, &words));
        assert_eq!(
            rules,
            [(true, 50.0, 0.0, 200.0), (true, 60.0, 0.0, 200.0)],
            "{rules:?}"
        );
    }

    fn placed(rects: &[([f64; 4], usize)]) -> Vec<Placed> {
        rects
            .iter()
            .map(|(rect, cell)| Placed {
                rect: *rect,
                cell: *cell,
            })
            .collect()
    }

    fn upright(at: f64, from: f64, to: f64) -> Rule {
        Rule {
            level: false,
            at,
            from,
            to,
        }
    }

    #[test]
    fn a_line_between_two_words_of_one_cell_is_amiss() {
        let words = placed(&[([0.0, 0.0, 40.0, 10.0], 0), ([100.0, 0.0, 40.0, 10.0], 0)]);
        let shown = [upright(70.0, 0.0, 10.0)];
        assert_eq!(
            disagreement(&words, &shown, &[], 10.0),
            [(0, 1, "a line between, one cell")]
        );
        // In two cells, the layout parts them as the line does.
        let words = placed(&[([0.0, 0.0, 40.0, 10.0], 0), ([100.0, 0.0, 40.0, 10.0], 1)]);
        assert!(disagreement(&words, &shown, &[], 10.0).is_empty());
    }

    #[test]
    fn a_line_that_runs_on_beside_two_words_of_one_cell_would_part_them() {
        let words = placed(&[([0.0, 0.0, 40.0, 10.0], 0), ([100.0, 0.0, 40.0, 10.0], 0)]);
        // From two heights of text under the words, it would run on
        // between them.
        let near = [upright(70.0, 30.0, 60.0)];
        assert_eq!(
            disagreement(&words, &near, &[], 10.0),
            [(0, 1, "a line runs on between")]
        );
        // Further off, it is no line of theirs.
        let far = [upright(70.0, 31.0, 60.0)];
        assert!(disagreement(&words, &far, &[], 10.0).is_empty());
        // Words a space apart are of one cell, whatever runs on.
        let close = placed(&[([0.0, 0.0, 40.0, 10.0], 0), ([45.0, 0.0, 40.0, 10.0], 0)]);
        assert!(disagreement(&close, &[upright(42.5, 30.0, 60.0)], &[], 10.0).is_empty());
    }

    #[test]
    fn a_table_whose_cells_mostly_show_lines_has_no_cells_parted_without_one() {
        // Four words in a row, each its own cell; lines between the first
        // three.
        let words = placed(&[
            ([0.0, 0.0, 40.0, 10.0], 0),
            ([100.0, 0.0, 40.0, 10.0], 1),
            ([200.0, 0.0, 40.0, 10.0], 2),
            ([300.0, 0.0, 40.0, 10.0], 3),
        ]);
        let table = [[0.0, 0.0, 400.0, 20.0]];
        let shown = [upright(70.0, 0.0, 10.0), upright(170.0, 0.0, 10.0)];
        assert_eq!(
            disagreement(&words, &shown, &table, 10.0),
            [(2, 3, "no line between, two cells")]
        );
        // Outside any table nothing tells where cells part.
        assert!(disagreement(&words, &shown, &[], 10.0).is_empty());
        // With a line between only half the pairs or fewer, the table
        // shows not where its cells part.
        assert!(disagreement(&words, &shown[..1], &table, 10.0).is_empty());
    }
}
