//! The values a chart shows: the bars standing on its axis and the lines
//! running across it, read against the numbers written along its value
//! axis. Each value is read to a pixel, so it is as fine as the axis is
//! long; charts with bars lying along, stacked on each other or below the
//! axis, pies and axes that are not even are not read.
use super::{
    Word,
    raster::{Regions, apart, chroma, hex},
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// How far from the ground's colour what a chart draws is.
const INKED: i32 = 30;
/// How far apart the colours of one series may be.
const SAME: i32 = 28;
/// How far apart, in each of its channels, the colour of an area and that
/// of the lot of strokes it is of may be: two series may be drawn in two
/// blues.
const CLOSE: i32 = 16;
/// How far apart the colours of two lines across a plot may be that are
/// one line.
const NEARLY: i32 = 20;
/// How much of its box a bar fills.
const FILLED: f64 = 0.85;
/// How far from even, as a share of the axis, its numbers may be.
const EVEN: f64 = 0.03;
/// How far from even its numbers are at most where each is read as written.
const EXACT: f64 = 0.012;

/// The number a word writes: digits with separators, a sign, a point, and
/// a unit sign before or after.
fn number(text: &str) -> Option<f64> {
    let text: String = text
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from(b'0' + (c as u32 - '０' as u32) as u8),
            '－' | '−' | '▲' => '-',
            '．' => '.',
            c => c,
        })
        .filter(|c| !matches!(c, ',' | '，' | ' ' | '%' | '％' | '¥' | '￥' | '$'))
        .collect();
    if text.is_empty() || !text.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// `words` with the numbers read in parts made whole: a word of digits and
/// the words right after it on its line that go on with a separator (as
/// `1`, `,` and `500`, or `1` and `,500`) are one number where they stand
/// closer than words do. So are one to three digits and three digits after
/// them, a number whose separator was not read.
fn whole_numbers(words: &[Word], em: f64) -> Vec<Word> {
    let digit = |c: char| c.is_ascii_digit() || ('０'..='９').contains(&c);
    let separator = |c: char| ",，.．".contains(c);
    let figure =
        |text: &str| text.chars().any(digit) && text.chars().all(|c| digit(c) || separator(c));
    let part = |text: &str| !text.is_empty() && text.chars().all(|c| digit(c) || separator(c));
    let mut out: Vec<Word> = Vec::with_capacity(words.len());
    for word in words {
        let text = word.text.trim();
        let joins = out.last().is_some_and(|last: &Word| {
            let before = last.text.trim();
            let on = text.chars().next().is_some_and(separator)
                || before.chars().next_back().is_some_and(separator);
            // Three digits after one to three: thousands.
            let group = text.chars().count() == 3
                && text.chars().all(digit)
                && before.chars().count() <= 3
                && before.chars().all(digit)
                && !before.starts_with(['0', '０']);
            last.line == word.line
                && figure(before)
                && part(text)
                && (on || group)
                && word.rect[0] >= last.rect[0] + last.rect[2] - 0.2 * em
                && word.rect[0] - (last.rect[0] + last.rect[2]) <= 0.8 * em
        });
        match out.last_mut() {
            Some(last) if joins => {
                let right = word.rect[0] + word.rect[2];
                let bottom = (last.rect[1] + last.rect[3]).max(word.rect[1] + word.rect[3]);
                last.text = format!("{}{}", last.text.trim(), text);
                last.rect[1] = last.rect[1].min(word.rect[1]);
                last.rect[2] = right - last.rect[0];
                last.rect[3] = bottom - last.rect[1];
            }
            _ => out.push(word.clone()),
        }
    }
    out
}

/// A value to the fineness the axis gives it: `per_pixel` is how much a
/// pixel of the axis is.
fn rounded(value: f64, per_pixel: f64) -> f64 {
    let step = 10f64.powf(per_pixel.abs().max(1e-12).log10().floor());
    let value = (value / step).round() * step;
    // Without the digits rounding leaves beyond the step.
    let digits = (-step.log10()).max(0.0) as i32;
    let shift = 10f64.powi(digits);
    (value * shift).round() / shift + 0.0
}

/// A chart whose bars lie along: the words as they were read and the size
/// of the picture, where the chart is read turned upright.
struct Lying<'a> {
    words: &'a [Word],
    size: [usize; 2],
}

/// The chart a picture with the areas `regions` shows, the `words` read in
/// it and text `em` high; none where it shows none. Measures are given
/// `scale` times what they are found as.
///
/// Bars that lie along from an axis at the left, the numbers under them,
/// are read with the picture turned so that they stand: its left its foot
/// and its foot its left.
pub(crate) fn find(regions: &Regions<'_>, words: &[Word], em: f64, scale: f64) -> Option<Value> {
    // A number read in parts at its separator (1 and ,500) is one number.
    let words = &whole_numbers(words, em)[..];
    // A number with a word close after it on its line names something (a
    // month, a count of things): no number of an axis.
    let named_by = |word: &Word| {
        words.iter().any(|other| {
            other.line == word.line
                && number(&other.text).is_none()
                && other.rect[0] >= word.rect[0] + word.rect[2] - 1.0
                && other.rect[0] - (word.rect[0] + word.rect[2]) <= 0.5 * em
        })
    };
    let plain: Vec<bool> = words
        .iter()
        .map(|word| number(&word.text).is_some() && !named_by(word))
        .collect();
    // Numbers one under another may name bars that lie along (years, as
    // 2022 to 2026): read as the values of an axis they leave lines and no
    // bars. The chart is then read lying, and is that one where it shows
    // bars so.
    let standing = read(regions, words, &plain, em, scale, None);
    if let Some(chart) = &standing
        && chart["type"] != "line"
    {
        return standing;
    }
    // Numbers in a row may be those of an axis along the foot.
    let middle = |word: &Word| word.rect[1] + word.rect[3] / 2.0;
    let row = |word: &Word| {
        words
            .iter()
            .zip(&plain)
            .filter(|(other, plain)| **plain && (middle(other) - middle(word)).abs() <= em)
            .count()
    };
    if !words
        .iter()
        .zip(&plain)
        .any(|(word, plain)| *plain && row(word) >= 3)
    {
        return standing;
    }
    let (width, height) = (regions.width, regions.height);
    let turned_words: Vec<Word> = words
        .iter()
        .map(|word| {
            let [x, y, w, h] = word.rect;
            Word {
                text: word.text.clone(),
                rect: [height as f64 - (y + h), width as f64 - (x + w), h, w],
                line: word.line,
            }
        })
        .collect();
    // Turning the picture takes far longer than telling that its numbers,
    // as those of a text, are of no axis.
    if value_axis(&turned_words, &plain, em).is_none() {
        return standing;
    }
    let mut pixels = vec![255u8; width * height * 4];
    for y in 0..width {
        for x in 0..height {
            let from = ((height - 1 - x) * width + (width - 1 - y)) * 4;
            pixels[(y * height + x) * 4..][..4].copy_from_slice(&regions.pixels[from..from + 4]);
        }
    }
    let turned = Regions::of(height, width, &pixels, regions.reach);
    let lying = Lying {
        words,
        size: [width, height],
    };
    let lain = read(&turned, &turned_words, &plain, em, scale, Some(&lying));
    let Some(mut chart) = lain else {
        return standing;
    };
    // As the picture lies: the categories from the top down, the plot
    // where it is.
    if let Some(categories) = chart["categories"].as_array_mut() {
        categories.reverse();
    }
    for series in chart["series"].as_array_mut().into_iter().flatten() {
        if let Some(values) = series["values"].as_array_mut() {
            values.reverse();
        }
    }
    let plot: Vec<f64> = serde_json::from_value(chart["plot"].clone()).ok()?;
    let (wide, high) = (width as f64 * scale, height as f64 * scale);
    chart["plot"] = json!([
        (wide - (plot[1] + plot[3])).round() as i64,
        (high - (plot[0] + plot[2])).round() as i64,
        plot[3] as i64,
        plot[2] as i64
    ]);
    chart["horizontal"] = json!(true);
    Some(chart)
}

/// The numbers along a value axis with where they are written, and the line
/// that fits them ([`value_axis`]).
type ValueAxis<'w> = (Vec<(&'w Word, f64)>, (f64, f64, f64));

/// The numbers along the value axis of a chart whose bars stand, and the
/// value at each height: the mean height and value of the numbers, and the
/// value a pixel. `plain` tells which of the words are numbers that may be
/// of the axis; none where no such numbers lie evenly over one another.
fn value_axis<'w>(words: &'w [Word], plain: &[bool], em: f64) -> Option<ValueAxis<'w>> {
    // The numbers along the value axis: those written one over the other,
    // their right ends in line, as many as there are.
    let numbers: Vec<(&Word, f64)> = words
        .iter()
        .zip(plain)
        .filter(|(_, plain)| **plain)
        .filter_map(|(word, _)| number(&word.text).map(|value| (word, value)))
        .collect();
    let right = |word: &Word| word.rect[0] + word.rect[2];
    let middle = |word: &Word| word.rect[1] + word.rect[3] / 2.0;
    let mut scale_numbers: Vec<(&Word, f64)> = vec![];
    for (word, _) in &numbers {
        let mut column: Vec<(&Word, f64)> = numbers
            .iter()
            .filter(|(other, _)| (right(other) - right(word)).abs() <= em)
            .copied()
            .collect();
        column.sort_by(|a, b| middle(a.0).total_cmp(&middle(b.0)));
        column.dedup_by(|a, b| (middle(a.0) - middle(b.0)).abs() < 0.5 * em);
        if column.len() > scale_numbers.len() {
            scale_numbers = column;
        }
    }
    if scale_numbers.len() < 3 {
        return None;
    }
    // The value at each height: the line that fits the numbers, which lie
    // evenly along it: the mean height and value, and the value a pixel.
    let fitted = |numbers: &[(&Word, f64)], close: f64| -> Option<(f64, f64, f64)> {
        let n = numbers.len() as f64;
        let (sy, sv) = numbers.iter().fold((0.0, 0.0), |(sy, sv), (word, value)| {
            (sy + middle(word), sv + value)
        });
        let (my, mv) = (sy / n, sv / n);
        let (mut syy, mut syv) = (0.0, 0.0);
        for (word, value) in numbers {
            syy += (middle(word) - my) * (middle(word) - my);
            syv += (middle(word) - my) * (value - mv);
        }
        if syy <= 0.0 || syv == 0.0 {
            return None;
        }
        let per_pixel = syv / syy;
        let values = numbers.iter().map(|(_, value)| *value);
        let (low, high) = (
            values.clone().fold(f64::MAX, f64::min),
            values.fold(f64::MIN, f64::max),
        );
        let even = numbers.iter().all(|(word, value)| {
            (mv + per_pixel * (middle(word) - my) - value).abs() <= close * (high - low)
        });
        // The numbers of an axis grow up the picture: those of a column
        // of a table that happen to lie evenly grow either way.
        (high > low && even && per_pixel < 0.0).then_some((my, mv, per_pixel))
    };
    // One number misread among four or more is left out: the rest lie
    // evenly without it, and closely so where the misread one was near
    // enough to what is written (0 read as 9) for all to pass as even.
    let mut fit = fitted(&scale_numbers, EVEN);
    if scale_numbers.len() >= 4 && fitted(&scale_numbers, EXACT).is_none() {
        for close in [EXACT, EVEN] {
            if close == EVEN && fit.is_some() {
                break;
            }
            let rest = (0..scale_numbers.len()).find_map(|without| {
                let mut rest = scale_numbers.clone();
                rest.remove(without);
                fitted(&rest, close).map(|found| (found, rest))
            });
            if let Some((found, rest)) = rest {
                fit = Some(found);
                scale_numbers = rest;
                break;
            }
        }
    }
    Some((scale_numbers, fit?))
}

/// The chart of [`find`], its bars standing: `plain` tells which of the
/// words are numbers that may be those of the value axis, and `lying`
/// the picture as it was before it was turned for its bars to stand.
fn read(
    regions: &Regions<'_>,
    words: &[Word],
    plain: &[bool],
    em: f64,
    scale: f64,
    lying: Option<&Lying<'_>>,
) -> Option<Value> {
    let (width, height) = (regions.width, regions.height);
    let ground = regions.ground_colour();
    let right = |word: &Word| word.rect[0] + word.rect[2];
    let middle = |word: &Word| word.rect[1] + word.rect[3] / 2.0;
    let (scale_numbers, (my, mv, per_pixel)) = value_axis(words, plain, em)?;
    let value_at = |y: f64| mv + per_pixel * (y - my);
    let values: Vec<f64> = scale_numbers.iter().map(|(_, value)| *value).collect();
    let (low, high) = (
        values.iter().copied().fold(f64::MAX, f64::min),
        values.iter().copied().fold(f64::MIN, f64::max),
    );
    let labels_right = scale_numbers
        .iter()
        .map(|(word, _)| right(word))
        .fold(f64::MIN, f64::max);
    let top = scale_numbers
        .iter()
        .map(|(word, _)| middle(word))
        .fold(f64::MAX, f64::min);
    let bottom = scale_numbers
        .iter()
        .map(|(word, _)| middle(word))
        .fold(f64::MIN, f64::max);

    // The axis the bars stand on: a long thin line across, right of the
    // numbers. It lies at the lowest number or, where the engine missed
    // the lowest numbers, a step or two under the lowest it read; lines
    // are tried from the lowest up, as the lines of a grid lie over it.
    let inked = |x: usize, y: usize| apart(regions.colour(y * width + x), ground) >= INKED;
    let from = (labels_right - em).max(0.0) as usize;
    let least = ((width - from.min(width)) as f64 * 0.4) as usize;
    let mut steps: Vec<f64> = scale_numbers
        .windows(2)
        .map(|pair| (middle(pair[1].0) - middle(pair[0].0)).abs())
        .collect();
    steps.sort_by(f64::total_cmp);
    let step = steps[steps.len() / 2];
    let lowest = ((bottom + 1.6 * step + em) as usize).min(height.saturating_sub(1));
    let highest = (bottom - 1.5 * em).max(0.0) as usize;
    let mut axes: Vec<(usize, usize, usize)> = vec![];
    for y in (highest..=lowest).rev() {
        // One line is one axis, however many rows it is thick.
        if axes
            .last()
            .is_some_and(|(last, ..)| last - y <= (0.3 * em) as usize + 1)
        {
            continue;
        }
        let mut x = from;
        while x < width {
            if !inked(x, y) {
                x += 1;
                continue;
            }
            let start = x;
            while x < width && inked(x, y) {
                x += 1;
            }
            // The ground a little under it along most of its length: under
            // the axis are but the names of what stands on it.
            let under = (y + (0.25 * em) as usize + 2).min(height - 1);
            let clear = (start..x).filter(|x| !inked(*x, under)).count();
            if x - start >= least.max(8) && 10 * clear >= 6 * (x - start) {
                axes.push((y, start, x));
                break;
            }
        }
    }
    let on = |(axis_y, left, right_end): (usize, usize, usize)| -> Option<Value> {
        // The colour of the axis line: that of the row most of it is furthest
        // from the ground in. Its soft edges are of colours between that and
        // the ground's; what stands on it is not.
        let samples: Vec<usize> = (left..right_end)
            .step_by(((right_end - left) / 48).max(1))
            .collect();
        let band = axis_y.saturating_sub((0.3 * em) as usize)..=axis_y;
        let line_colour = band
            .clone()
            .map(|y| {
                let mut far: Vec<(i32, [u8; 3])> = samples
                    .iter()
                    .map(|x| regions.colour(y * width + x))
                    .map(|colour| (apart(colour, ground), colour))
                    .collect();
                far.sort_unstable();
                far[far.len() / 2]
            })
            .max_by_key(|(far, _)| *far)
            .map_or(ground, |(_, colour)| colour);
        let of_axis = |colour: [u8; 3]| {
            // How far along from the ground to the line's colour it lies, and
            // how far off that way.
            let span: Vec<f64> = (0..3)
                .map(|i| f64::from(line_colour[i]) - f64::from(ground[i]))
                .collect();
            let off: Vec<f64> = (0..3)
                .map(|i| f64::from(colour[i]) - f64::from(ground[i]))
                .collect();
            let length: f64 = span.iter().map(|n| n * n).sum();
            if length <= 0.0 {
                return false;
            }
            let along = (0..3).map(|i| span[i] * off[i]).sum::<f64>() / length;
            let away = (0..3)
                .map(|i| (off[i] - along.clamp(0.0, 1.0) * span[i]).abs())
                .fold(0.0, f64::max);
            along >= 0.15 && away <= 24.0
        };
        let axis_top = band
            .rev()
            .take_while(|y| {
                let drawn = samples
                    .iter()
                    .filter(|x| of_axis(regions.colour(y * width + **x)))
                    .count();
                10 * drawn >= 6 * samples.len()
            })
            .last()
            .unwrap_or(axis_y);
        // The areas the axis line is drawn of, its soft edges among them.
        let axis_regions: BTreeSet<usize> = (left..right_end)
            .step_by(((right_end - left) / 32).max(1))
            .flat_map(|x| (axis_top..=axis_y).map(move |y| y * width + x))
            .filter(|i| of_axis(regions.colour(*i)))
            .map(|i| regions.label[i] as usize)
            // A line is thin: a grey bar standing on the axis is none of it.
            .filter(|r| !regions.grounded(*r) && !regions.wide(*r))
            .collect();
        let plot = [
            left as f64,
            (top - em).max(0.0),
            right_end as f64,
            axis_top as f64,
        ];
        let lettered = |b: &[usize; 4]| {
            words.iter().any(|word| {
                let r = &word.rect;
                b[0] as f64 >= r[0] - 2.0
                    && b[1] as f64 >= r[1] - 2.0
                    && b[2] as f64 <= r[0] + r[2] + 2.0
                    && b[3] as f64 <= r[1] + r[3] + 2.0
            })
        };

        // The bars: filled boxes that stand on the axis.
        struct Bar {
            bounds: [usize; 4],
            colour: [u8; 3],
            /// The bar it stands on, where it stands on one.
            on: Option<[usize; 4]>,
        }
        let mut bars: Vec<Bar> = vec![];
        // How far over the axis the foot of a bar may end: a soft edge
        // lies between the two.
        let foot_gap = ((0.35 * em) as usize).max(5);
        // A bar a line crosses aslant is cut short on one side: what is
        // left of it under the line stands on the axis as wide as its box
        // and fills half of the box or more.
        let cut = |r: usize| {
            let region = &regions.list[r];
            let b = region.bounds;
            let (w, h) = (b[2] - b[0] + 1, b[3] - b[1] + 1);
            let foot = (b[0]..=b[2])
                .filter(|x| regions.label[b[3].saturating_sub(1) * regions.width + x] as usize == r)
                .count();
            b[3] + foot_gap >= axis_top && 2 * region.area >= w * h && 10 * foot >= 9 * w
        };
        // The filled boxes in the plot, and those of them on the axis.
        let mut boxes: Vec<([usize; 4], [u8; 3])> = vec![];
        for (r, region) in regions.list.iter().enumerate() {
            let b = region.bounds;
            let (w, h) = (b[2] - b[0] + 1, b[3] - b[1] + 1);
            if axis_regions.contains(&r)
                || regions.grounded(r)
                || apart(region.colour, ground) < INKED
                || w < 3
                || h < 2
                || ((region.area as f64) < FILLED * (w * h) as f64 && !cut(r))
                || (b[0] as f64) < plot[0] - 2.0
                || (b[2] as f64) > plot[2] + 2.0
                // A bar on the axis may stand higher than the highest
                // number read along it: that number may not have been read.
                || ((b[1] as f64) < plot[1] - em && b[3] + foot_gap < axis_top)
                || b[3] > axis_y + 2
                || lettered(&b)
            {
                continue;
            }
            if b[3] + foot_gap < axis_top {
                boxes.push((b, region.colour));
            } else {
                bars.push(Bar {
                    bounds: b,
                    colour: region.colour,
                    on: None,
                });
            }
        }
        // A line drawn across a bar parts it: the bar goes on over the line
        // in its own colour, up to where most of its columns end.
        let over = ((0.4 * em) as usize).max(4);
        for bar in &mut bars {
            let [x0, y0, x1, _] = bar.bounds;
            let mut tops: Vec<usize> = [1, 2, 3]
                .iter()
                .map(|share| {
                    let x = x0 + (x1 - x0) * share / 4;
                    let (mut top, mut other) = (y0, 0);
                    for y in (0..y0).rev() {
                        if apart(regions.colour(y * regions.width + x), bar.colour) <= SAME {
                            (top, other) = (y, 0);
                        } else {
                            other += 1;
                            if other > over {
                                break;
                            }
                        }
                    }
                    top
                })
                .collect();
            tops.sort_unstable();
            if tops[1] < y0 && tops[1] - tops[0] <= 3 {
                bar.bounds[1] = tops[1];
            }
        }
        // A box of another colour that stands on a bar, as wide as it, is
        // a bar stacked on it.
        let seam_gap = ((0.6 * em) as usize).max(4);
        let mut from = 0;
        while from < bars.len() {
            let under = bars[from].bounds;
            let colour = bars[from].colour;
            let stacked = boxes.iter().position(|(b, other)| {
                b[0].abs_diff(under[0]) <= 2
                    && b[2].abs_diff(under[2]) <= 2
                    && b[3] < under[1]
                    && under[1] - b[3] <= seam_gap
                    && apart(*other, colour) > SAME
            });
            if let Some(stacked) = stacked {
                let (bounds, colour) = boxes.remove(stacked);
                bars.push(Bar {
                    bounds,
                    colour,
                    on: Some(under),
                });
            }
            from += 1;
        }
        let stacked = bars.iter().any(|bar| bar.on.is_some());
        bars.sort_by_key(|bar| bar.bounds[0]);
        // The bars that stand together are of one category, one of each series.
        let mut widths: Vec<usize> = bars
            .iter()
            .map(|bar| bar.bounds[2] - bar.bounds[0] + 1)
            .collect();
        widths.sort_unstable();
        let usual = widths.get(widths.len() / 2).copied().unwrap_or(1) as f64;
        let mut groups: Vec<Vec<usize>> = vec![];
        for (i, bar) in bars.iter().enumerate() {
            match groups.last_mut() {
                Some(group)
                    if (bar.bounds[0] as f64
                        - bars[*group.last().expect("a bar")].bounds[2] as f64)
                        <= 0.3 * usual =>
                {
                    group.push(i);
                }
                _ => groups.push(vec![i]),
            }
        }
        let mut colours: Vec<[u8; 3]> = vec![];
        for bar in &bars {
            if !colours.iter().any(|c| apart(*c, bar.colour) <= SAME) {
                colours.push(bar.colour);
            }
        }

        // The words under the axis name the categories.
        // The words of a name from left to right as they were read: those
        // of a picture turned lie one over the other, the first lowest.
        let named_as = |words: &mut Vec<&Word>| {
            if lying.is_none() {
                return super::text_of(words, em);
            }
            words.sort_by(|a, b| b.rect[1].total_cmp(&a.rect[1]));
            let mut upright: Vec<Word> = words
                .iter()
                .map(|word| Word {
                    text: word.text.clone(),
                    rect: [
                        -(word.rect[1] + word.rect[3]),
                        word.rect[0],
                        word.rect[3],
                        word.rect[2],
                    ],
                    line: word.line,
                })
                .collect();
            let mut upright: Vec<&Word> = upright.iter_mut().map(|word| &*word).collect();
            super::text_of(&mut upright, em)
        };
        // How far under the axis names reach: a name that lies along the
        // axis of a picture turned is as long as it is.
        let reach = if lying.is_some() { 20.0 } else { 2.5 };
        let under: Vec<&Word> = words
            .iter()
            .filter(|word| {
                word.rect[1] >= axis_top as f64 - 2.0
                    && word.rect[1] <= axis_y as f64 + reach * em
                    && word.rect[0] + word.rect[2] / 2.0 >= plot[0] - em
                    && word.rect[0] + word.rect[2] / 2.0 <= plot[2] + em
            })
            .collect();
        // Where each category stands along the axis, and its name.
        let mut categories: Vec<(f64, f64, String)> = vec![];
        if groups.is_empty() {
            let mut order = under.clone();
            order.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
            let mut runs: Vec<Vec<&Word>> = vec![];
            for word in order {
                match runs.last_mut() {
                    Some(run) if word.rect[0] - right(run.last().expect("a word")) <= 0.8 * em => {
                        run.push(word);
                    }
                    _ => runs.push(vec![word]),
                }
            }
            for mut run in runs {
                let (x0, x1) = (
                    run.iter().map(|w| w.rect[0]).fold(f64::MAX, f64::min),
                    run.iter().map(|w| right(w)).fold(f64::MIN, f64::max),
                );
                categories.push((x0, x1, named_as(&mut run)));
            }
        } else {
            let extent = |group: &Vec<usize>| {
                (
                    bars[group[0]].bounds[0] as f64,
                    bars[*group.last().expect("a bar")].bounds[2] as f64 + 1.0,
                )
            };
            for (g, group) in groups.iter().enumerate() {
                let (x0, x1) = extent(group);
                // Half way to the groups beside it.
                let before = if g > 0 {
                    (extent(&groups[g - 1]).1 + x0) / 2.0
                } else {
                    x0 - (x1 - x0)
                };
                let after = groups
                    .get(g + 1)
                    .map_or(x1 + (x1 - x0), |next| (x1 + extent(next).0) / 2.0);
                let mut named: Vec<&Word> = under
                    .iter()
                    .copied()
                    .filter(|word| {
                        let x = word.rect[0] + word.rect[2] / 2.0;
                        x >= before && x < after
                    })
                    .collect();
                categories.push((x0, x1, named_as(&mut named)));
            }
        }

        // The name of a series: the words beside a small mark of its colour
        // away from the bars and lines.
        let named = |colour: [u8; 3], not: &dyn Fn(usize) -> bool| {
            regions.list.iter().enumerate().find_map(|(r, region)| {
                // The mark as it is in the picture, and the words as they
                // were read there.
                let (b, words) = match lying {
                    Some(lying) => {
                        let o = region.bounds;
                        let [wide, high] = lying.size;
                        (
                            [
                                wide - 1 - o[3],
                                high - 1 - o[2],
                                wide - 1 - o[1],
                                high - 1 - o[0],
                            ],
                            lying.words,
                        )
                    }
                    None => (region.bounds, words),
                };
                let (w, h) = ((b[2] - b[0] + 1) as f64, (b[3] - b[1] + 1) as f64);
                if not(r)
                    || apart(region.colour, colour) > SAME
                    || w.max(h) > 3.0 * em
                    || w < 3.0
                    || h < 2.0
                    // Solid, or a line as that of a line's series.
                    || ((region.area as f64) < 0.5 * w * h && !(h <= 0.8 * em && w >= 1.5 * h))
                {
                    return None;
                }
                let (x1, y) = (b[2] as f64 + 1.0, (b[1] + b[3]) as f64 / 2.0);
                let mut beside: Vec<&Word> = words
                    .iter()
                    .filter(|word| {
                        word.rect[0] >= x1 - 2.0
                            && (middle(word) - y).abs() <= 0.6 * word.rect[3].max(h)
                    })
                    .collect();
                beside.sort_by(|a, b| a.rect[0].total_cmp(&b.rect[0]));
                let mut end = x1;
                let mut name: Vec<&Word> = vec![];
                for word in beside {
                    if word.rect[0] - end > if name.is_empty() { 1.2 * em } else { 0.8 * em } {
                        break;
                    }
                    end = right(word);
                    name.push(word);
                }
                // Without the mark itself, where it was read as a letter.
                let name = super::text_of(&mut name, em);
                let name = name.trim_start_matches(|c| "■□●○◆◇▲△▼▽★☆◎・-—ー".contains(c));
                (!name.is_empty()).then(|| name.to_owned())
            })
        };
        let barred = |r: usize| {
            let b = regions.list[r].bounds;
            bars.iter().any(|bar| bar.bounds == b)
        };

        let mut series: Vec<Value> = vec![];
        for colour in &colours {
            let values: Vec<Value> = groups
                .iter()
                .map(|group| {
                    group
                        .iter()
                        .find(|i| apart(bars[**i].colour, *colour) <= SAME)
                        .map_or(Value::Null, |i| {
                            // As high as it is, where it stands on a bar.
                            let top = value_at(bars[*i].bounds[1] as f64);
                            let foot = bars[*i].on.map_or(0.0, |under| value_at(under[1] as f64));
                            json!(rounded(top - foot, per_pixel))
                        })
                })
                .collect();
            let mut record = Map::new();
            record.insert("type".into(), json!("bar"));
            if let Some(name) = named(*colour, &barred) {
                record.insert("name".into(), json!(name));
            }
            record.insert("color".into(), json!(hex(*colour)));
            record.insert("values".into(), json!(values));
            series.push(Value::Object(record));
        }

        // The lines: the strokes of one colour that run across most of the
        // plot, the marks at their values among them. The soft edge of a line
        // is of a colour between the line's and the ground's: no line.
        let plot_width = plot[2] - plot[0];
        let mut drawn: Vec<usize> = vec![];
        for (r, region) in regions.list.iter().enumerate() {
            let b = region.bounds;
            let (w, h) = ((b[2] - b[0] + 1) as f64, (b[3] - b[1] + 1) as f64);
            // A small mark with words right beside it is that of a legend,
            // which names a series and is no part of its line.
            let marks = w.max(h) <= 3.0 * em
                && words.iter().any(|word| {
                    let gap = word.rect[0] - (b[2] as f64 + 1.0);
                    (-2.0..=1.2 * em).contains(&gap)
                        && (middle(word) - (b[1] + b[3]) as f64 / 2.0).abs()
                            <= 0.6 * word.rect[3].max(h)
                        && number(&word.text).is_none()
                });
            if axis_regions.contains(&r)
                || regions.grounded(r)
                || apart(region.colour, ground) < INKED
                || (b[0] as f64) < plot[0] - 2.0
                || (b[2] as f64) > plot[2] + 2.0
                // A line across the plot may run over the highest number
                // read along the axis.
                || ((b[1] as f64) < plot[1] - em && w < 0.5 * (plot[2] - plot[0]))
                || b[3] > axis_y
                // A level line without a colour is a line of the grid.
                || (h < 0.3 * em && w > 2.0 * em && chroma(region.colour) < 60)
                || barred(r)
                || lettered(&b)
                || marks
            {
                continue;
            }
            if lying.is_some() {
                continue;
            }
            drawn.push(r);
        }
        // Strokes of one colour are one lot. The colour of a lot is that
        // of the largest of its areas, and an area is of the lot whose
        // colour its own is close to: taken one after another as they are
        // met, the soft edges between two lines of colours alike would
        // join the two.
        drawn.sort_by_key(|r| std::cmp::Reverse(regions.list[*r].area));
        let mut strokes: Vec<([u8; 3], Vec<usize>, usize)> = vec![];
        for r in drawn {
            let region = &regions.list[r];
            match strokes
                .iter_mut()
                .find(|(colour, ..)| apart(*colour, region.colour) <= CLOSE)
            {
                Some((_, of, area)) => {
                    of.push(r);
                    *area += region.area;
                }
                None => strokes.push((region.colour, vec![r], region.area)),
            }
        }
        let between = |colour: [u8; 3], other: [u8; 3]| {
            (0..3).all(|i| {
                let (low, high) = (other[i].min(ground[i]), other[i].max(ground[i]));
                i32::from(colour[i]) >= i32::from(low) - 8
                    && i32::from(colour[i]) <= i32::from(high) + 8
            })
        };
        // How far across the plot the areas `of` a lot reach.
        let across = |of: &[usize]| {
            let (x0, x1) = of.iter().fold((usize::MAX, 0), |(x0, x1), r| {
                let b = regions.list[*r].bounds;
                (x0.min(b[0]), x1.max(b[2]))
            });
            x1.saturating_sub(x0) as f64
        };
        // The soft edge of a line, and what a blurred line fades through,
        // is of a colour between the line's and the ground's, or close to
        // the line's, and lies along the line: an area so coloured that
        // the line's own areas lie along a quarter of its outline is of the
        // line. A line of a lighter colour that crosses it touches it only
        // there. The lines with most pixels take theirs first.
        let mut lot: Vec<usize> = vec![usize::MAX; regions.list.len()];
        for (n, (_, of, _)) in strokes.iter().enumerate() {
            for r in of {
                lot[*r] = n;
            }
        }
        let mut touching: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        let mut outline = vec![0usize; regions.list.len()];
        let rows = ((plot[1] - em).max(0.0) as usize)..axis_y.min(height - 1);
        let columns = (plot[0] as usize)..(plot[2] as usize).min(width - 1);
        for y in rows {
            for x in columns.clone() {
                let i = y * width + x;
                let a = regions.label[i] as usize;
                for j in [i + 1, i + width] {
                    let b = regions.label[j] as usize;
                    if a != b && (lot[a] != usize::MAX || lot[b] != usize::MAX) {
                        *touching.entry((a, b)).or_default() += 1;
                        *touching.entry((b, a)).or_default() += 1;
                        outline[a] += 1;
                        outline[b] += 1;
                    }
                }
            }
        }
        let mut long: Vec<usize> = (0..strokes.len())
            .filter(|n| across(&strokes[*n].1) >= 0.5 * plot_width)
            .collect();
        long.sort_by_key(|n| std::cmp::Reverse(strokes[*n].2));
        let mut taken = vec![false; regions.list.len()];
        for line in long {
            let colour = strokes[line].0;
            loop {
                let edges: Vec<usize> = (0..regions.list.len())
                    .filter(|r| {
                        lot[*r] != usize::MAX
                            && lot[*r] != line
                            && !taken[*r]
                            && (between(regions.list[*r].colour, colour)
                                || apart(regions.list[*r].colour, colour) <= SAME)
                            && 4 * touching
                                .range((*r, 0)..=(*r, usize::MAX))
                                .filter(|((_, other), _)| lot[*other] == line)
                                .map(|(_, count)| *count)
                                .sum::<usize>()
                                >= outline[*r]
                    })
                    .collect();
                if edges.is_empty() {
                    break;
                }
                for r in edges {
                    lot[r] = line;
                    taken[r] = true;
                }
            }
        }
        for (_, of, area) in &mut strokes {
            of.clear();
            *area = 0;
        }
        for (r, n) in lot.iter().enumerate() {
            if *n != usize::MAX {
                strokes[*n].1.push(r);
                strokes[*n].2 += regions.list[r].area;
            }
        }
        strokes.retain(|(_, of, _)| !of.is_empty());
        // A stretch of a line whose colour the picture's grain has moved
        // is of the line of the nearest colour, and so is a line across
        // the plot of nearly the colour of another: one line, saved in
        // two shades.
        let mut n = 0;
        while n < strokes.len() {
            let long = |m: usize| across(&strokes[m].1) >= 0.5 * plot_width;
            let mut near: Vec<(i32, usize)> = (0..strokes.len())
                .filter(|m| *m != n && long(*m))
                .map(|m| (apart(strokes[n].0, strokes[m].0), m))
                .collect();
            near.sort_unstable();
            // Where the lot stands over the middle of each category.
            let over = |m: usize| -> Vec<Option<f64>> {
                let mut member = vec![false; regions.list.len()];
                for r in &strokes[m].1 {
                    member[*r] = true;
                }
                categories
                    .iter()
                    .map(|(x0, x1, _)| {
                        let x = (((x0 + x1) / 2.0) as usize).min(width - 1);
                        let rows: Vec<usize> = (0..axis_y.min(height))
                            .filter(|y| member[regions.label[y * width + x] as usize])
                            .collect();
                        (!rows.is_empty())
                            .then(|| rows.iter().sum::<usize>() as f64 / rows.len() as f64)
                    })
                    .collect()
            };
            // Two lines of colours alike that run as one are one.
            let together = |m: usize| {
                let pairs: Vec<(f64, f64)> = over(n)
                    .into_iter()
                    .zip(over(m))
                    .filter_map(|(a, b)| a.zip(b))
                    .collect();
                pairs.len() >= 2 && pairs.iter().all(|(a, b)| (a - b).abs() <= 0.4 * em)
            };
            let larger = near
                .iter()
                .find(|(far, m)| {
                    (strokes[*m].2, *m) > (strokes[n].2, n)
                        && (*far <= NEARLY || (long(n) && *far <= SAME + 8 && together(*m)))
                })
                .map(|(_, m)| *m);
            let nearest = match near.as_slice() {
                [(nearest, m), rest @ ..]
                    if !long(n)
                        && *nearest <= SAME
                        && rest.first().is_none_or(|(next, _)| *next > nearest + 8) =>
                {
                    Some(*m)
                }
                _ => None,
            };
            match larger.or(nearest) {
                Some(m) => {
                    let (_, of, area) = strokes.remove(n);
                    let m = if m > n { m - 1 } else { m };
                    strokes[m].1.extend(of);
                    strokes[m].2 += area;
                }
                None => n += 1,
            }
        }
        // The lots in the order the picture shows them, from the top down.
        strokes.sort_by_key(|(_, of, _)| of.iter().copied().min());
        // Where two bars touch, side by side or one on the other, where a
        // bar stands on the axis and where a line crosses a bar, the pixels
        // between them are of a colour between theirs: slivers, thin one
        // way and no wider than a category. A line runs on from one category
        // to the next, and where its marks part it, its parts slope.
        let slot = plot_width / categories.len().max(1) as f64;
        let thin = (0.25 * em).max(3.0);
        let seam = |colour: [u8; 3], of: &[usize], area: usize| {
            let mut drawn: Vec<[u8; 3]> = colours.clone();
            drawn.push(line_colour);
            drawn.extend(
                strokes
                    .iter()
                    .filter(|(_, _, more)| *more > area)
                    .map(|(other, ..)| *other),
            );
            of.iter().all(|r| {
                let b = regions.list[*r].bounds;
                let (w, h) = ((b[2] - b[0] + 1) as f64, (b[3] - b[1] + 1) as f64);
                w <= slot && w.min(h) <= thin
            }) && drawn.iter().enumerate().any(|(n, one)| {
                drawn[n + 1..].iter().any(|other| {
                    (0..3).all(|i| {
                        let (low, high) = (one[i].min(other[i]), one[i].max(other[i]));
                        i32::from(colour[i]) >= i32::from(low) - 8
                            && i32::from(colour[i]) <= i32::from(high) + 8
                    })
                })
            })
        };
        // Letters no word was read of (a title in a font the engine does
        // not read) are of the colour the axis is drawn in, each no wider
        // than a category: no line either.
        let lettering = |colour: [u8; 3], of: &[usize]| {
            apart(colour, line_colour) <= SAME
                && of.iter().all(|r| {
                    let b = regions.list[*r].bounds;
                    ((b[2] - b[0] + 1) as f64) <= slot
                })
        };
        let lines: Vec<&([u8; 3], Vec<usize>, usize)> = strokes
            .iter()
            .filter(|(colour, of, area)| {
                // Nor is the edge of a bar a line.
                across(of) >= 0.5 * plot_width
                    && !colours
                        .iter()
                        .any(|bar| apart(*colour, *bar) <= SAME || between(*colour, *bar))
                    && !seam(*colour, of, *area)
                    && !lettering(*colour, of)
            })
            .collect();
        let of_area = |of: &[usize]| of.iter().map(|r| regions.list[*r].area).sum::<usize>();
        for (colour, of, _) in lines {
            let top = of
                .iter()
                .map(|r| regions.list[*r].bounds[1])
                .min()
                .unwrap_or(0);
            let bottom = of
                .iter()
                .map(|r| regions.list[*r].bounds[3])
                .max()
                .unwrap_or(0);
            let mut member = vec![false; regions.list.len()];
            for r in of {
                member[*r] = true;
            }
            // How high the line stands in a column: the middle of the
            // longest run of its pixels there, which leaves out a mark of
            // its colour that stands over or under it.
            let stands = |x: usize| -> Option<f64> {
                let mut best: Option<(usize, f64)> = None;
                let mut run: Option<(usize, usize)> = None;
                for y in top..=bottom + 1 {
                    let on = y <= bottom && member[regions.label[y * width + x] as usize];
                    match (on, run) {
                        (true, Some((from, _))) => run = Some((from, y)),
                        (true, None) => run = Some((y, y)),
                        (false, Some((from, to))) => {
                            if best.is_none_or(|(length, _)| to - from + 1 > length) {
                                best = Some((to - from + 1, (from + to + 1) as f64 / 2.0));
                            }
                            run = None;
                        }
                        (false, None) => {}
                    }
                }
                best.map(|(_, middle)| middle)
            };
            let values: Vec<Value> = categories
                .iter()
                .map(|(x0, x1, _)| {
                    let x = (((x0 + x1) / 2.0) as usize).min(width - 1);
                    let near: Vec<f64> = (x.saturating_sub(1)..=(x + 1).min(width - 1))
                        .filter_map(&stands)
                        .collect();
                    // Where another line or its mark hides this one, or the
                    // name under the axis stands a little off the end of
                    // the line, the line is where it runs to from the
                    // columns beside: from both sides, or from the one it
                    // has at its end.
                    // Each side tells where the line runs to as it goes
                    // there: from its nearest column and one as far again.
                    let beside = |far: usize, right: bool| {
                        let at = |step: usize| {
                            if right {
                                (x + step < width).then_some(x + step)
                            } else {
                                x.checked_sub(step)
                            }
                        };
                        (2..=far).find_map(|step| {
                            let y = stands(at(step)?)?;
                            let more = step.max(3);
                            let on = at(step + more)
                                .and_then(&stands)
                                .map_or(y, |further| y + (y - further) * step as f64 / more as f64);
                            Some((step as f64, on))
                        })
                    };
                    let y = if near.is_empty() {
                        let far = (0.45 * slot) as usize;
                        match (beside(far, false), beside(far, true)) {
                            (Some((_, before)), Some((_, after))) => Some((before + after) / 2.0),
                            (Some((_, y)), None) | (None, Some((_, y))) => Some(y),
                            _ => None,
                        }
                    } else {
                        Some(near.iter().sum::<f64>() / near.len() as f64)
                    };
                    y.map_or(Value::Null, |y| json!(rounded(value_at(y), per_pixel)))
                })
                .collect();
            // A line runs on across the plot: what stands in fewer than
            // half of the columns it reaches across is no series but the
            // pieces of a line of the grid, parted where the lines of the
            // chart cross it. Nor is a grey lot whose pieces are all level.
            let (x0, x1) = of.iter().fold((usize::MAX, 0), |(x0, x1), r| {
                let b = regions.list[*r].bounds;
                (x0.min(b[0]), x1.max(b[2]))
            });
            let stood = (x0..=x1).filter(|x| stands(*x).is_some()).count();
            let level: usize = of
                .iter()
                .map(|r| &regions.list[*r])
                .filter(|region| ((region.bounds[3] - region.bounds[1] + 1) as f64) < 0.3 * em)
                .map(|region| region.area)
                .sum();
            let grid = chroma(*colour) < 60 && 10 * level >= 9 * of_area(of);
            // Nor what reaches down to the axis and lies level along it
            // at every category: the axis, where the bars on it tint its
            // line.
            let heights: Vec<f64> = categories
                .iter()
                .filter_map(|(x0, x1, _)| stands((((x0 + x1) / 2.0) as usize).min(width - 1)))
                .collect();
            let axis = bottom + foot_gap >= axis_top
                && !heights.is_empty()
                && heights
                    .iter()
                    .all(|y| (y - heights[0]).abs() <= 2.0 && axis_top as f64 - y <= em);
            if values.iter().all(Value::is_null) || 2 * stood < x1 - x0 + 1 || grid || axis {
                continue;
            }
            let mut record = Map::new();
            record.insert("type".into(), json!("line"));
            if let Some(name) = named(*colour, &|other| of.contains(&other) || barred(other)) {
                record.insert("name".into(), json!(name));
            }
            record.insert("color".into(), json!(hex(*colour)));
            record.insert("values".into(), json!(values));
            series.push(Value::Object(record));
        }
        let read = series.iter().any(|s| {
            s["values"]
                .as_array()
                .is_some_and(|v| v.iter().filter(|v| !v.is_null()).count() >= 2)
        });
        if !read {
            return None;
        }
        let kinds: Vec<&str> = series.iter().filter_map(|s| s["type"].as_str()).collect();
        let kind = match (kinds.contains(&"bar"), kinds.contains(&"line")) {
            (true, true) => "combo",
            (false, true) => "line",
            _ => "bar",
        };
        let measure = |n: f64| (n * scale).round() as i64;
        let mut chart = json!({
            "type": kind,
            "plot": [measure(plot[0]), measure(plot[1]), measure(plot[2] - plot[0]), measure(plot[3] - plot[1])],
            "value_axis": {
                "min": low,
                "max": high,
                "per_pixel": (per_pixel.abs() / scale * 1e6).round() / 1e6
            },
            "categories": categories.iter().map(|c| c.2.clone()).collect::<Vec<_>>(),
            "series": series
        });
        if stacked {
            chart["stacked"] = json!(true);
        }
        Some(chart)
    };
    axes.into_iter().take(8).find_map(on)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::canvas::{BLACK, Canvas};

    const BLUE: [u8; 3] = [68, 114, 196];
    const ORANGE: [u8; 3] = [237, 125, 49];

    fn word(text: &str, rect: [f64; 4], line: usize) -> Word {
        Word {
            text: text.into(),
            rect,
            line,
        }
    }

    /// The chart in `canvas`, its text 16 pixels high.
    fn chart_of(canvas: &Canvas) -> Option<Value> {
        let regions = Regions::of(canvas.width, canvas.height, &canvas.pixels, 5);
        find(&regions, &canvas.words, 16.0, 1.0)
    }

    /// A canvas with the axes of a chart: the value axis at the left, from
    /// 30 down, the axis along the foot at 280 from 80 to 500, and the
    /// numbers `labels` along the value axis, each in the middle of its
    /// height, their right ends at 70.
    fn axes(width: usize, labels: &[(&str, i64)]) -> Canvas {
        let mut canvas = Canvas::new(width, 340);
        canvas.line((80, 30), (80, 280), 2, BLACK);
        canvas.line((80, 280), (500, 280), 2, BLACK);
        for (n, (text, y)) in labels.iter().enumerate() {
            canvas.word(text, (70 - 10 * text.len() as i64, y - 8), n, BLACK);
        }
        canvas
    }

    /// Bars from the axis, `heights` high, one a category, named under it.
    fn bars(canvas: &mut Canvas, heights: &[i64], colour: [u8; 3]) {
        for (n, height) in heights.iter().enumerate() {
            let x = 120 + 130 * n as i64;
            canvas.fill([x, 280 - height, x + 39, 279], colour);
            canvas.word(["Q1", "Q2", "Q3"][n], (x + 10, 292), 10, BLACK);
        }
    }

    const ZERO_TO_HUNDRED: [(&str, i64); 3] = [("0", 280), ("50", 180), ("100", 80)];

    #[test]
    fn a_number_is_read_with_its_separators_sign_and_unit() {
        for (text, value) in [
            ("1500", Some(1500.0)),
            ("1,500", Some(1500.0)),
            ("1.5", Some(1.5)),
            ("-3", Some(-3.0)),
            ("－3", Some(-3.0)),
            ("▲2", Some(-2.0)),
            ("12%", Some(12.0)),
            ("¥1,000", Some(1000.0)),
            ("$ 20", Some(20.0)),
            ("１２．５", Some(12.5)),
            ("", None),
            ("%", None),
            ("Q1", None),
            ("1a", None),
            ("1.2.3", None),
        ] {
            assert_eq!(number(text), value, "{text}");
        }
    }

    #[test]
    fn a_number_read_in_parts_is_made_whole() {
        // 1 , 500 close together on one line.
        let words = [
            word("1", [0.0, 0.0, 8.0, 16.0], 0),
            word(",", [9.0, 2.0, 3.0, 16.0], 0),
            word("500", [13.0, 0.0, 24.0, 16.0], 0),
        ];
        let whole = whole_numbers(&words, 16.0);
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].text, "1,500");
        assert_eq!(whole[0].rect, [0.0, 0.0, 37.0, 18.0]);
        // Three digits after one to three, the separator not read.
        let texts = |words: &[Word]| -> Vec<String> {
            whole_numbers(words, 16.0)
                .into_iter()
                .map(|word| word.text)
                .collect()
        };
        let pair = |before: &str, after: &str, gap: f64, line: usize| {
            let width = 8.0 * before.chars().count() as f64;
            [
                word(before, [0.0, 0.0, width, 16.0], 0),
                word(after, [width + gap, 0.0, 24.0, 16.0], line),
            ]
        };
        assert_eq!(texts(&pair("12", "345", 4.0, 0)), ["12345"]);
        // Not where the first begins with a nought, is four digits long,
        // stands on another line or too far off.
        assert_eq!(texts(&pair("0", "500", 4.0, 0)), ["0", "500"]);
        assert_eq!(texts(&pair("1234", "567", 4.0, 0)), ["1234", "567"]);
        assert_eq!(texts(&pair("12", "345", 4.0, 1)), ["12", "345"]);
        assert_eq!(texts(&pair("12", "345", 12.5, 0)), ["12345"]);
        assert_eq!(texts(&pair("12", "345", 13.0, 0)), ["12", "345"]);
        // Nor where the second is no number.
        assert_eq!(texts(&pair("12", "abc", 4.0, 0)), ["12", "abc"]);
    }

    #[test]
    fn a_value_is_rounded_to_the_fineness_of_a_pixel_of_the_axis() {
        for (value, per_pixel, rounded_to) in [
            (123.456, 0.5, 123.5),
            (123.456, -0.5, 123.5),
            (123.456, 5.0, 123.0),
            (1234.0, 25.0, 1230.0),
            (0.12345, 0.002, 0.123),
            (60.000_000_1, 0.5, 60.0),
        ] {
            assert_eq!(rounded(value, per_pixel), rounded_to, "{value} {per_pixel}");
        }
        // No value is written as minus nought.
        assert!(rounded(-0.04, 0.5).is_sign_positive());
    }

    #[test]
    fn bars_standing_on_the_axis_are_read_against_its_numbers() {
        let mut canvas = axes(520, &ZERO_TO_HUNDRED);
        bars(&mut canvas, &[120, 200, 80], BLUE);
        let chart = chart_of(&canvas).expect("a chart");
        assert_eq!(chart["type"], "bar", "{chart}");
        assert_eq!(chart["categories"], json!(["Q1", "Q2", "Q3"]), "{chart}");
        assert_eq!(
            chart["value_axis"],
            json!({"min": 0.0, "max": 100.0, "per_pixel": 0.5})
        );
        assert_eq!(chart["plot"], json!([80, 64, 422, 216]), "{chart}");
        let series = chart["series"].as_array().unwrap();
        assert_eq!(series.len(), 1, "{chart}");
        assert_eq!(series[0]["type"], "bar");
        assert_eq!(series[0]["color"], "4472C4");
        assert_eq!(series[0]["values"], json!([60.0, 100.0, 40.0]), "{chart}");
        assert!(series[0].get("name").is_none());
        assert!(chart.get("stacked").is_none());
        assert!(chart.get("horizontal").is_none());
    }

    #[test]
    fn a_series_is_named_by_the_words_beside_a_mark_of_its_colour() {
        let mut canvas = axes(620, &ZERO_TO_HUNDRED);
        bars(&mut canvas, &[120, 200, 80], BLUE);
        canvas.fill([520, 100, 531, 111], BLUE);
        canvas.word("Sales", (540, 98), 11, BLACK);
        let chart = chart_of(&canvas).expect("a chart");
        assert_eq!(chart["series"][0]["name"], "Sales", "{chart}");
        assert_eq!(chart["series"][0]["values"], json!([60.0, 100.0, 40.0]));
    }

    #[test]
    fn a_box_of_another_colour_on_a_bar_is_a_bar_stacked_on_it() {
        let mut canvas = axes(520, &ZERO_TO_HUNDRED);
        bars(&mut canvas, &[120, 160, 80], BLUE);
        // 20, 20 and 10 on each.
        for (n, (height, on)) in [(40, 120), (40, 160), (20, 80)].into_iter().enumerate() {
            let x = 120 + 130 * n as i64;
            canvas.fill([x, 280 - on - height, x + 39, 279 - on], ORANGE);
        }
        let chart = chart_of(&canvas).expect("a chart");
        assert_eq!(chart["stacked"], true, "{chart}");
        let values: Vec<(&str, &Value)> = chart["series"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["color"].as_str().unwrap(), &s["values"]))
            .collect();
        assert_eq!(
            values,
            [
                ("4472C4", &json!([60.0, 80.0, 40.0])),
                ("ED7D31", &json!([20.0, 20.0, 10.0]))
            ],
            "{chart}"
        );
    }

    #[test]
    fn a_line_across_the_plot_is_read_over_each_category() {
        let mut canvas = axes(520, &ZERO_TO_HUNDRED);
        // Through 60, 100 and 40 over Jan, Feb and Mar.
        let points = [(150, 159), (280, 79), (410, 199)];
        canvas.line(points[0], points[1], 2, BLUE);
        canvas.line(points[1], points[2], 2, BLUE);
        for (n, name) in ["Jan", "Feb", "Mar"].iter().enumerate() {
            canvas.word(name, (points[n].0 - 15, 292), 10, BLACK);
        }
        let chart = chart_of(&canvas).expect("a chart");
        assert_eq!(chart["type"], "line", "{chart}");
        assert_eq!(chart["categories"], json!(["Jan", "Feb", "Mar"]));
        let series = chart["series"].as_array().unwrap();
        assert_eq!(series.len(), 1, "{chart}");
        assert_eq!(series[0]["type"], "line");
        assert_eq!(series[0]["color"], "4472C4");
        // Each read to a pixel or so: half a unit each.
        let values: Vec<f64> = series[0]["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        for (read, meant) in values.iter().zip([60.0, 100.0, 40.0]) {
            assert!((read - meant).abs() <= 1.0, "{values:?}");
        }
    }

    #[test]
    fn one_misread_number_among_four_is_left_out_of_the_axis() {
        // 0, 50, 100, 150 a pixel each, 100 read as 700.
        let labels = [("0", 280), ("50", 230), ("700", 180), ("150", 130)];
        let mut canvas = axes(520, &labels);
        bars(&mut canvas, &[120, 60, 140], BLUE);
        let chart = chart_of(&canvas).expect("a chart");
        assert_eq!(
            chart["value_axis"],
            json!({"min": 0.0, "max": 150.0, "per_pixel": 1.0}),
            "{chart}"
        );
        assert_eq!(chart["series"][0]["values"], json!([120.0, 60.0, 140.0]));
    }

    #[test]
    fn numbers_that_are_no_even_rising_scale_of_three_or_more_make_no_chart() {
        let chart = |labels: &[(&str, i64)]| {
            let mut canvas = axes(520, labels);
            bars(&mut canvas, &[120, 200, 80], BLUE);
            chart_of(&canvas)
        };
        // Two numbers are too few to tell a scale by.
        assert!(chart(&[("0", 280), ("100", 80)]).is_none());
        // Numbers growing down the picture are those of a column of a table.
        assert!(chart(&[("100", 280), ("50", 180), ("0", 80)]).is_none());
        // Numbers far from even are no axis.
        assert!(chart(&[("0", 280), ("50", 250), ("100", 80)]).is_none());
        // The same picture with even numbers is a chart.
        assert!(chart(&ZERO_TO_HUNDRED).is_some());
    }

    #[test]
    fn a_picture_without_numbers_or_marks_shows_no_chart() {
        assert!(chart_of(&Canvas::new(200, 200)).is_none());
        // Axes and their numbers with nothing on them.
        assert!(chart_of(&axes(520, &ZERO_TO_HUNDRED)).is_none());
    }

    #[test]
    fn bars_lying_along_from_an_axis_at_the_left_are_read_turned() {
        // The axis upright at 99, the numbers 0, 50 and 100 in a row under
        // the plot, their middles at 101, 251 and 401: three pixels a unit.
        let mut canvas = Canvas::new(520, 340);
        canvas.line((99, 30), (99, 260), 2, BLACK);
        for (text, middle) in [("0", 101), ("50", 251), ("100", 401)] {
            canvas.word(text, (middle - 5 * text.len() as i64, 270), 9, BLACK);
        }
        for (n, (name, value)) in [("A", 60), ("B", 100), ("C", 40)].into_iter().enumerate() {
            let y = 50 + 70 * n as i64;
            canvas.fill([101, y, 100 + 3 * value, y + 29], BLUE);
            canvas.word(name, (80, y + 7), n, BLACK);
        }
        let chart = chart_of(&canvas).expect("a chart");
        assert_eq!(chart["type"], "bar", "{chart}");
        assert_eq!(chart["horizontal"], true, "{chart}");
        assert_eq!(chart["categories"], json!(["A", "B", "C"]), "{chart}");
        assert_eq!(
            chart["series"][0]["values"],
            json!([60.0, 100.0, 40.0]),
            "{chart}"
        );
    }
}
