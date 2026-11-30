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
use std::collections::BTreeSet;

/// How far from the ground's colour what a chart draws is.
const INKED: i32 = 30;
/// How far apart the colours of one series may be.
const SAME: i32 = 28;
/// How much of its box a bar fills.
const FILLED: f64 = 0.85;
/// How far from even, as a share of the axis, its numbers may be.
const EVEN: f64 = 0.03;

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
    let mut pixels = vec![255u8; width * height * 4];
    for y in 0..width {
        for x in 0..height {
            let from = ((height - 1 - x) * width + (width - 1 - y)) * 4;
            pixels[(y * height + x) * 4..][..4].copy_from_slice(&regions.pixels[from..from + 4]);
        }
    }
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
    let fitted = |numbers: &[(&Word, f64)]| -> Option<(f64, f64, f64)> {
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
            (mv + per_pixel * (middle(word) - my) - value).abs() <= EVEN * (high - low)
        });
        (high > low && even).then_some((my, mv, per_pixel))
    };
    // One number misread among four or more is left out: the rest lie
    // evenly without it.
    let mut fit = fitted(&scale_numbers);
    if fit.is_none() && scale_numbers.len() >= 4 {
        for without in 0..scale_numbers.len() {
            let mut rest = scale_numbers.clone();
            rest.remove(without);
            if let Some(found) = fitted(&rest) {
                fit = Some(found);
                scale_numbers = rest;
                break;
            }
        }
    }
    let (my, mv, per_pixel) = fit?;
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
            .filter(|r| !regions.grounded(*r))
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
            b[3] + 5 >= axis_top && 2 * region.area >= w * h && 10 * foot >= 9 * w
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
                || ((b[1] as f64) < plot[1] - em && b[3] + 5 < axis_top)
                || b[3] > axis_y + 2
                || lettered(&b)
            {
                continue;
            }
            if b[3] + 5 < axis_top {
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
        let mut from = 0;
        while from < bars.len() {
            let under = bars[from].bounds;
            let colour = bars[from].colour;
            let stacked = boxes.iter().position(|(b, other)| {
                b[0].abs_diff(under[0]) <= 2
                    && b[2].abs_diff(under[2]) <= 2
                    && b[3] < under[1]
                    && under[1] - b[3] <= 4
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
        let mut strokes: Vec<([u8; 3], Vec<usize>, usize)> = vec![];
        // The colour of strokes is that of the largest of their areas.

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
            match strokes
                .iter_mut()
                .find(|(colour, ..)| apart(*colour, region.colour) <= SAME)
            {
                Some((_, of, area)) => {
                    of.push(r);
                    *area += region.area;
                }
                None => strokes.push((region.colour, vec![r], region.area)),
            }
        }
        for (colour, of, _) in &mut strokes {
            let most = of
                .iter()
                .max_by_key(|r| regions.list[**r].area)
                .expect("an area");
            *colour = regions.list[*most].colour;
        }
        // Strokes whose colours turn out alike are one lot: the first of a
        // lot met may have been an edge between two colours.
        let mut n = 0;
        while n < strokes.len() {
            let mut m = n + 1;
            while m < strokes.len() {
                if apart(strokes[n].0, strokes[m].0) <= SAME {
                    let (colour, of, area) = strokes.remove(m);
                    if area > strokes[n].2 {
                        strokes[n].0 = colour;
                    }
                    strokes[n].1.extend(of);
                    strokes[n].2 += area;
                } else {
                    m += 1;
                }
            }
            n += 1;
        }
        let between = |colour: [u8; 3], other: [u8; 3]| {
            (0..3).all(|i| {
                let (low, high) = (other[i].min(ground[i]), other[i].max(ground[i]));
                i32::from(colour[i]) >= i32::from(low) - 8
                    && i32::from(colour[i]) <= i32::from(high) + 8
            })
        };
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
                let (x0, x1) = of.iter().fold((usize::MAX, 0), |(x0, x1), r| {
                    let b = regions.list[*r].bounds;
                    (x0.min(b[0]), x1.max(b[2]))
                });
                // Nor is the edge of a bar a line.
                (x1.saturating_sub(x0)) as f64 >= 0.5 * plot_width
                    && !strokes
                        .iter()
                        .any(|(other, _, more)| more > area && between(*colour, *other))
                    && !colours
                        .iter()
                        .any(|bar| apart(*colour, *bar) <= SAME || between(*colour, *bar))
                    && !seam(*colour, of, *area)
                    && !lettering(*colour, of)
            })
            .collect();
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
            let values: Vec<Value> = categories
                .iter()
                .map(|(x0, x1, _)| {
                    let x = ((x0 + x1) / 2.0) as usize;
                    let (mut sum, mut count) = (0.0, 0.0);
                    for x in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        for y in top..=bottom {
                            if of.contains(&(regions.label[y * width + x] as usize)) {
                                sum += y as f64 + 0.5;
                                count += 1.0;
                            }
                        }
                    }
                    if count > 0.0 {
                        json!(rounded(value_at(sum / count), per_pixel))
                    } else {
                        Value::Null
                    }
                })
                .collect();
            // What crosses no category is no series: a line of the grid.
            if values.iter().all(Value::is_null) {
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
