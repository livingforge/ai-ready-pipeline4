//! The controls a picture of a screen shows: among the boxes found in it,
//! those as high as a line or two of text are fields to type in (empty, or
//! their text at the left), lists to choose from (a mark at the right end)
//! and buttons (their text in the middle); the words before or over a
//! field name it. A picture whose boxes lines join is a diagram, and has
//! no controls.
use super::{
    Word,
    raster::{Regions, apart},
};
use crate::document_source::page_layout::unspaced;
use serde_json::{Map, Value, json};

/// The least and most a control is high, in heights of the text.
const HIGH: [f64; 2] = [1.2, 3.4];
/// The least a field is wide, in heights of the text and of itself.
const FIELD: [f64; 2] = [4.0, 2.2];
/// The most a button is wide, in heights of the text.
const BUTTON: f64 = 16.0;
/// How far before a field, and how far over it, its name may stand, in
/// heights of the text.
const NAMED: [f64; 2] = [14.0, 1.4];

/// A run of words of one line of text: its text and its box.
struct Phrase {
    text: String,
    bounds: [f64; 4],
}

/// The words of each line of text that stand together.
fn phrases(words: &[Word], em: f64) -> Vec<Phrase> {
    let mut order: Vec<&Word> = words.iter().collect();
    order.sort_by(|a, b| a.line.cmp(&b.line).then(a.rect[0].total_cmp(&b.rect[0])));
    let mut found: Vec<(usize, Phrase)> = vec![];
    for word in order {
        let r = &word.rect;
        match found.last_mut() {
            Some((line, phrase)) if *line == word.line && r[0] - phrase.bounds[2] <= em => {
                let apart = phrase
                    .text
                    .chars()
                    .next_back()
                    .zip(word.text.chars().next());
                if apart.is_some_and(|(a, b)| !unspaced(a) && !unspaced(b))
                    && r[0] - phrase.bounds[2] > super::SPACE * em
                {
                    phrase.text.push(' ');
                }
                phrase.text.push_str(&word.text);
                phrase.bounds = [
                    phrase.bounds[0].min(r[0]),
                    phrase.bounds[1].min(r[1]),
                    phrase.bounds[2].max(r[0] + r[2]),
                    phrase.bounds[3].max(r[1] + r[3]),
                ];
            }
            _ => found.push((
                word.line,
                Phrase {
                    text: word.text.clone(),
                    bounds: [r[0], r[1], r[0] + r[2], r[1] + r[3]],
                },
            )),
        }
    }
    found.into_iter().map(|(_, phrase)| phrase).collect()
}

/// The controls among the `shapes` recorded of a picture (their measures
/// `scale` times those of its pixels), with the shapes that are none:
/// nothing where the picture shows no field.
pub(crate) fn find(
    regions: &Regions<'_>,
    words: &[Word],
    shapes: &[Value],
    em: f64,
    scale: f64,
) -> Option<(Vec<Value>, Vec<Value>)> {
    let width = regions.width;
    let holds: Vec<&Value> = shapes
        .iter()
        .filter_map(|shape| shape.get("inside"))
        .collect();
    let phrases = phrases(words, em);
    let mut controls: Vec<(usize, &'static str, [f64; 4])> = vec![];
    for (n, shape) in shapes.iter().enumerate() {
        if !matches!(shape["geometry"].as_str(), Some("rect" | "roundRect"))
            || holds.contains(&&shape["id"])
        {
            continue;
        }
        let measure: Vec<f64> = shape["box"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_f64().map(|n| n / scale))
            .collect();
        let [x, y, w, h] = measure[..] else { continue };
        if h < HIGH[0] * em || h > HIGH[1] * em {
            continue;
        }
        let b = [x, y, x + w, y + h];
        // The words in the box, and the box of them.
        let within: Vec<&Word> = words
            .iter()
            .filter(|word| {
                let (cx, cy) = (
                    word.rect[0] + word.rect[2] / 2.0,
                    word.rect[1] + word.rect[3] / 2.0,
                );
                cx >= b[0] && cx <= b[2] && cy >= b[1] && cy <= b[3]
            })
            .collect();
        let text = [
            within.iter().map(|w| w.rect[0]).fold(f64::MAX, f64::min),
            within
                .iter()
                .map(|w| w.rect[0] + w.rect[2])
                .fold(f64::MIN, f64::max),
        ];
        // A mark at the right end, where no word is: something drawn in
        // the square there, on the colour most of it has.
        let marked = {
            let side = h.min(w / 3.0);
            let (x0, x1) = ((b[2] - side) as usize, (b[2] - 2.0) as usize);
            let (y0, y1) = ((b[1] + 2.0) as usize, (b[3] - 2.0) as usize);
            let worded = within
                .iter()
                .any(|word| word.rect[0] + word.rect[2] > x0 as f64);
            let mut colours = vec![];
            for y in y0..y1.min(regions.height) {
                for x in x0..x1.min(width) {
                    colours.push(regions.colour(y * width + x));
                }
            }
            let key = |c: &[u8; 3]| {
                (usize::from(c[0] >> 5) << 6)
                    | (usize::from(c[1] >> 5) << 3)
                    | usize::from(c[2] >> 5)
            };
            let mut shades = [0usize; 512];
            for colour in &colours {
                shades[key(colour)] += 1;
            }
            let most = (0..512).max_by_key(|shade| shades[*shade]).unwrap_or(0);
            let plain = colours.iter().find(|c| key(c) == most);
            let drawn = plain.map_or(0, |plain| {
                colours.iter().filter(|c| apart(**c, *plain) >= 60).count()
            });
            let inside = !worded
                && 100 * drawn >= 2 * colours.len().max(1)
                && 100 * drawn <= 35 * colours.len();
            // Or on a button of its own against the end of the box, as
            // Windows draws it: dark strokes in the square past the end.
            let fill = regions.colour(
                ((b[1] + 3.0) as usize).min(regions.height - 1) * width
                    + ((b[0] + 3.0) as usize).min(width - 1),
            );
            // The edge of the box itself, dark from top to bottom, is no
            // stroke of a mark, and neither is what reaches the top, the
            // bottom or the far side of the square: the next box.
            let mut past = 0;
            let mut dark = 0;
            let mut apart_from_mark = false;
            let rows = y0..y1.min(regions.height);
            let columns = (b[2] as usize + 1)..((b[2] + h) as usize).min(width);
            for x in columns.clone() {
                let strokes: Vec<usize> = rows
                    .clone()
                    .filter(|y| apart(regions.colour(y * width + x), fill) >= 150)
                    .collect();
                past += rows.len();
                if 10 * strokes.len() < 7 * rows.len() {
                    dark += strokes.len();
                    apart_from_mark |= (x + 1 == columns.end && !strokes.is_empty())
                        || strokes
                            .iter()
                            .any(|y| *y < rows.start + 2 || *y + 2 >= rows.end);
                }
            }
            inside || (dark >= 4 && 100 * dark <= 30 * past && !apart_from_mark)
        };
        // What is drawn in a box no word was read in: where its strokes
        // start and end. A button's words stand in its middle, read or not.
        let drawn = {
            let fill = regions.colour(
                ((b[1] + 3.0) as usize).min(regions.height - 1) * width
                    + ((b[0] + 3.0) as usize).min(width - 1),
            );
            let mut ends: Option<(usize, usize)> = None;
            for y in (b[1] + 4.0) as usize..((b[3] - 4.0).max(0.0) as usize).min(regions.height) {
                for x in (b[0] + 4.0) as usize..((b[2] - 4.0).max(0.0) as usize).min(width) {
                    if apart(regions.colour(y * width + x), fill) >= 100 {
                        ends = Some(ends.map_or((x, x), |(a, c)| (a.min(x), c.max(x))));
                    }
                }
            }
            ends
        };
        let wide = w >= FIELD[0] * em && w >= FIELD[1] * h;
        let kind = if within.is_empty() {
            let centred = drawn.is_some_and(|(from, to)| {
                let (before, after) = (from as f64 - b[0], b[2] - to as f64);
                (before - after).abs() <= (0.15 * w).max(0.6 * em) && before >= em
            });
            match (wide, marked) {
                (true, true) => "select",
                _ if centred && w <= BUTTON * em => "button",
                (true, false) => "input",
                _ => continue,
            }
        } else {
            let (before, after) = (text[0] - b[0], b[2] - text[1]);
            let centred = (before - after).abs() <= (0.15 * w).max(0.6 * em);
            if marked && wide {
                "select"
            } else if centred && w <= BUTTON * em {
                "button"
            } else if wide && before < after {
                "input"
            } else {
                continue;
            }
        };
        controls.push((n, kind, b));
    }
    if !controls
        .iter()
        .any(|(_, kind, _)| matches!(*kind, "input" | "select"))
    {
        return None;
    }
    let measure = |n: f64| (n * scale).round() as i64;
    let found = controls
        .iter()
        .map(|(n, kind, b)| {
            let shape = &shapes[*n];
            let mut record = Map::new();
            record.insert("kind".into(), json!(kind));
            record.insert(
                "box".into(),
                json!([
                    measure(b[0]),
                    measure(b[1]),
                    measure(b[2] - b[0]),
                    measure(b[3] - b[1])
                ]),
            );
            if let Some(text) = shape.get("text") {
                record.insert("text".into(), text.clone());
            }
            if *kind != "button" {
                // The words before the field on its row, else those over
                // its left end.
                let middle = (b[1] + b[3]) / 2.0;
                let before = phrases
                    .iter()
                    .filter(|p| {
                        p.bounds[1] <= middle
                            && p.bounds[3] >= middle
                            && p.bounds[2] <= b[0] + 2.0
                            && b[0] - p.bounds[2] <= NAMED[0] * em
                    })
                    .min_by(|p, q| (b[0] - p.bounds[2]).total_cmp(&(b[0] - q.bounds[2])));
                let over = || {
                    phrases
                        .iter()
                        .filter(|p| {
                            p.bounds[3] <= b[1] + 2.0
                                && b[1] - p.bounds[3] <= NAMED[1] * em
                                && p.bounds[0] >= b[0] - em
                                && p.bounds[0] <= (b[0] + b[2]) / 2.0
                        })
                        .min_by(|p, q| (b[1] - p.bounds[3]).total_cmp(&(b[1] - q.bounds[3])))
                };
                if let Some(name) = before.or_else(over) {
                    record.insert("label".into(), json!(name.text));
                }
            }
            if let Some(outer) = shape.get("inside") {
                record.insert("inside".into(), outer.clone());
            }
            Value::Object(record)
        })
        .collect();
    let rest = shapes
        .iter()
        .enumerate()
        .filter(|(n, _)| !controls.iter().any(|(control, ..)| control == n))
        .map(|(_, shape)| shape.clone())
        .collect();
    Some((found, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::canvas::{BLACK, Canvas};

    /// The height of the text the tests' pictures are read with: the
    /// height of the canvas's words. A control is 19.2 to 54.4 pixels high.
    const EM: f64 = 16.0;
    const GREY: [u8; 3] = [122; 3];

    /// The box `[x, y, w, h]` inside an outline drawn about it, recorded as
    /// a rectangle with the id `id`.
    fn rect(canvas: &mut Canvas, id: &str, [x, y, w, h]: [i64; 4]) -> Value {
        canvas.outline([x - 2, y - 2, x + w, y + h], GREY);
        json!({"id": id, "geometry": "rect", "box": [x, y, w, h]})
    }

    fn controls(canvas: &Canvas, shapes: &[Value]) -> Option<(Vec<Value>, Vec<Value>)> {
        controls_at(canvas, shapes, 1.0)
    }

    fn controls_at(
        canvas: &Canvas,
        shapes: &[Value],
        scale: f64,
    ) -> Option<(Vec<Value>, Vec<Value>)> {
        let regions = Regions::of(canvas.width, canvas.height, &canvas.pixels, 5);
        find(&regions, &canvas.words, shapes, EM, scale)
    }

    /// The kinds of the controls found and their labels.
    fn kinds(canvas: &Canvas, shapes: &[Value]) -> Vec<(String, Option<String>)> {
        controls(canvas, shapes)
            .map(|(found, _)| found)
            .unwrap_or_default()
            .iter()
            .map(|c| {
                (
                    c["kind"].as_str().unwrap().to_string(),
                    c.get("label").map(|l| l.as_str().unwrap().to_string()),
                )
            })
            .collect()
    }

    fn word(text: &str, rect: [f64; 4], line: usize) -> Word {
        Word {
            text: text.into(),
            rect,
            line,
        }
    }

    #[test]
    fn the_words_of_a_line_close_together_are_one_phrase() {
        let words = [
            word("date", [56.0, 0.0, 40.0, 16.0], 0),
            word("Order", [0.0, 0.0, 50.0, 16.0], 0),
            word("注文", [0.0, 30.0, 32.0, 16.0], 1),
            word("日", [36.0, 30.0, 16.0, 16.0], 1),
            // A gap wider than a text height parts the line.
            word("Total", [200.0, 0.0, 50.0, 16.0], 0),
        ];
        let found: Vec<(String, [f64; 4])> = phrases(&words, EM)
            .into_iter()
            .map(|phrase| (phrase.text, phrase.bounds))
            .collect();
        assert_eq!(
            found,
            [
                ("Order date".to_string(), [0.0, 0.0, 96.0, 16.0]),
                ("Total".to_string(), [200.0, 0.0, 250.0, 16.0]),
                ("注文日".to_string(), [0.0, 30.0, 52.0, 46.0]),
            ]
        );
    }

    /// A screen has a field to type in or a list to choose from: buttons
    /// alone are no screen.
    #[test]
    fn a_picture_without_a_field_is_no_screen() {
        let mut canvas = Canvas::new(300, 120);
        assert!(controls(&canvas, &[]).is_none());
        let button = rect(&mut canvas, "s1", [100, 40, 80, 30]);
        canvas.word("OK", (130, 47), 0, BLACK);
        assert!(controls(&canvas, &[button]).is_none());
    }

    #[test]
    fn an_empty_wide_box_is_a_field_named_by_the_words_before_it() {
        let mut canvas = Canvas::new(360, 120);
        canvas.word("Name", (40, 47), 0, BLACK);
        let field = rect(&mut canvas, "s1", [120, 40, 200, 30]);
        let ellipse = json!({"id": "s2", "geometry": "ellipse", "box": [20, 90, 40, 20]});
        let (found, rest) = controls(&canvas, &[field, ellipse.clone()]).unwrap();
        assert_eq!(
            found,
            [json!({"kind": "input", "box": [120, 40, 200, 30], "label": "Name"})]
        );
        assert_eq!(rest, [ellipse]);
    }

    /// With text 16 high a control is from 19.2 to 54.4 pixels high, and a
    /// field 64 pixels wide and 2.2 times as wide as high.
    #[test]
    fn a_box_is_a_field_only_of_the_height_and_width_of_one() {
        let field = |w: i64, h: i64| {
            let mut canvas = Canvas::new(360, 120);
            let shape = rect(&mut canvas, "s1", [40, 30, w, h]);
            kinds(&canvas, &[shape]).len()
        };
        assert_eq!(field(200, 19), 0);
        assert_eq!(field(200, 20), 1);
        assert_eq!(field(200, 54), 1);
        assert_eq!(field(200, 55), 0);
        assert_eq!(field(66, 30), 1);
        assert_eq!(field(65, 30), 0);
    }

    #[test]
    fn where_the_text_of_a_box_stands_tells_a_field_from_a_button() {
        let kind = |x: i64| {
            let mut canvas = Canvas::new(360, 120);
            let field = rect(&mut canvas, "s1", [120, 40, 200, 30]);
            canvas.word("abc", (x, 47), 0, BLACK);
            kinds(&canvas, &[field])
        };
        // At its left: a field with text typed in.
        assert_eq!(kind(126), [("input".to_string(), None)]);
        // At its right: neither, and no field makes no screen.
        assert!(kind(284).is_empty());
        // In its middle: a button, which has no label, beside a field.
        let mut canvas = Canvas::new(360, 160);
        let field = rect(&mut canvas, "s1", [120, 40, 200, 30]);
        let button = rect(&mut canvas, "s2", [120, 100, 200, 30]);
        canvas.word("abc", (205, 107), 1, BLACK);
        canvas.word("Find", (40, 107), 1, BLACK);
        assert_eq!(
            kinds(&canvas, &[field, button]),
            [("input".to_string(), None), ("button".to_string(), None)]
        );
    }

    /// A button whose words were not read shows strokes in its middle,
    /// clear of its ends by a text height.
    #[test]
    fn a_box_with_strokes_in_its_middle_and_no_words_read_is_a_button() {
        let mut canvas = Canvas::new(360, 160);
        let field = rect(&mut canvas, "s1", [120, 40, 200, 30]);
        let button = rect(&mut canvas, "s2", [120, 100, 80, 30]);
        canvas.fill([150, 108, 170, 120], BLACK);
        assert_eq!(
            kinds(&canvas, &[field, button]),
            [("input".to_string(), None), ("button".to_string(), None)]
        );
    }

    #[test]
    fn a_field_with_a_mark_drawn_at_its_right_end_is_a_list_to_choose_from() {
        let mut canvas = Canvas::new(360, 120);
        let field = rect(&mut canvas, "s1", [120, 40, 200, 30]);
        canvas.polygon(&[(296, 50), (310, 50), (303, 59)], BLACK);
        assert_eq!(kinds(&canvas, &[field]), [("select".to_string(), None)]);
    }

    /// Without words before it on its row, a field is named by those over
    /// its left end, no more than 1.4 text heights over it.
    #[test]
    fn a_field_is_named_by_the_words_over_it_where_none_stand_before_it() {
        let label = |over: i64, before: bool| {
            let mut canvas = Canvas::new(360, 160);
            let field = rect(&mut canvas, "s1", [120, 80, 200, 30]);
            canvas.word("Mail", (122, 78 - over - 16), 0, BLACK);
            if before {
                canvas.word("Name", (40, 87), 1, BLACK);
            }
            kinds(&canvas, &[field]).remove(0).1
        };
        assert_eq!(label(4, false).as_deref(), Some("Mail"));
        assert_eq!(label(20, false).as_deref(), Some("Mail"));
        assert_eq!(label(26, false), None);
        assert_eq!(label(4, true).as_deref(), Some("Name"));
    }

    /// A box that holds other shapes is a frame, not a control; a control
    /// in it keeps the frame it is inside.
    #[test]
    fn a_box_holding_another_is_no_control_and_a_control_keeps_its_frame() {
        let mut canvas = Canvas::new(560, 100);
        let frame = rect(&mut canvas, "s1", [20, 20, 500, 50]);
        let mut field = rect(&mut canvas, "s2", [120, 30, 200, 30]);
        field["inside"] = json!("s1");
        let (found, rest) = controls(&canvas, &[frame.clone(), field]).unwrap();
        assert_eq!(
            found,
            [json!({"kind": "input", "box": [120, 30, 200, 30], "inside": "s1"})]
        );
        assert_eq!(rest, [frame]);
    }

    /// The shapes are recorded at a scale; the pixels are looked at as
    /// found, and the controls recorded at the shapes' scale.
    #[test]
    fn the_controls_are_recorded_at_the_scale_of_the_shapes_with_their_text() {
        let mut canvas = Canvas::new(360, 120);
        canvas.word("Name", (40, 47), 0, BLACK);
        rect(&mut canvas, "s1", [120, 40, 200, 30]);
        let shape = json!({"id": "s1", "geometry": "rect", "box": [240, 80, 400, 60], "text": "x"});
        let (found, _) = controls_at(&canvas, &[shape], 2.0).unwrap();
        assert_eq!(
            found,
            [json!({"kind": "input", "box": [240, 80, 400, 60], "text": "x", "label": "Name"})]
        );
    }
}
