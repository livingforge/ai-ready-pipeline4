//! The shapes of a picture and the lines joining them, however they were
//! found: which shape stands in which, which words are written in a shape
//! and which by a line, and the record an extraction keeps of them.
use super::raster::{Spans, hex};
use crate::document_source::page_layout::unspaced;
use serde_json::{Map, Value, json};

/// A shape: what it draws, the box it lies in (`[x0, y0, x1, y1]`), the
/// colours it is filled and outlined with where they are known, and the
/// rows of its pixels where it was found among pixels.
#[derive(Clone, Debug)]
pub(crate) struct Shape {
    pub geometry: &'static str,
    pub bounds: [f64; 4],
    pub fill: Option<[u8; 3]>,
    pub line: Option<[u8; 3]>,
    pub spans: Option<Spans>,
}

impl Shape {
    fn area(&self) -> f64 {
        (self.bounds[2] - self.bounds[0]) * (self.bounds[3] - self.bounds[1])
    }

    /// Whether the point `(x, y)` is in the shape.
    pub fn holds(&self, x: f64, y: f64) -> bool {
        let b = &self.bounds;
        if x < b[0] || x > b[2] || y < b[1] || y > b[3] {
            return false;
        }
        let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        let (rx, ry) = (
            ((b[2] - b[0]) / 2.0).max(f64::MIN_POSITIVE),
            ((b[3] - b[1]) / 2.0).max(f64::MIN_POSITIVE),
        );
        let (dx, dy) = ((x - cx).abs() / rx, (y - cy).abs() / ry);
        match (&self.spans, self.geometry) {
            (Some(spans), _) => spans.holds(x, y),
            (None, "ellipse") => dx * dx + dy * dy <= 1.0,
            (None, "diamond") => dx + dy <= 1.0,
            _ => true,
        }
    }
}

/// A line joining shapes: the shape at each of its ends (none where it ends
/// by itself), whether it has an arrowhead there, the points it ends at and
/// points along it.
#[derive(Clone, Debug)]
pub(crate) struct Connector {
    pub ends: [Option<usize>; 2],
    pub heads: [bool; 2],
    pub points: [[f64; 2]; 2],
    pub trace: Vec<[f64; 2]>,
}

/// Words a picture shows: their text, the box they lie in and the line of
/// text they are of.
#[derive(Clone, Debug)]
pub(crate) struct Label {
    pub text: String,
    pub bounds: [f64; 4],
    pub line: usize,
}

/// The shapes and connectors of a picture.
#[derive(Default)]
pub(crate) struct Graph {
    pub shapes: Vec<Shape>,
    pub connectors: Vec<Connector>,
}

/// Letters an engine reads the strokes of a line or an arrowhead as.
const STROKES: &str = "Il1|!+-_:;'¦†↑↓↕→←↔⇒⇐ー一十";

/// Whether a word is one letter that a line drawn in a picture is read as.
pub(crate) fn stroke_like(text: &str) -> bool {
    let mut letters = text.trim().chars();
    matches!((letters.next(), letters.next()), (Some(letter), None) if STROKES.contains(letter))
}

/// How far from a line, in heights of the text, its label may stand.
const LABEL_REACH: f64 = 1.0;
/// The widest gap, in heights of the text, between words of one label.
const LABEL_GAP: f64 = 1.5;

/// The text `labels` make: those of a row side by side, the rows from the
/// top down.
fn written(labels: &mut [&Label]) -> String {
    // The words whose middles are within half their height of each other
    // are of one row, whichever line of text the reading gave them to.
    let middle = |label: &Label| (label.bounds[1] + label.bounds[3]) / 2.0;
    labels.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
    let mut rows: Vec<Vec<&Label>> = vec![];
    for label in labels.iter() {
        match rows.last_mut() {
            Some(row)
                if (middle(label) - middle(row[0])).abs()
                    <= 0.5
                        * (label.bounds[3] - label.bounds[1])
                            .max(row[0].bounds[3] - row[0].bounds[1]) =>
            {
                row.push(label);
            }
            _ => rows.push(vec![label]),
        }
    }
    rows.into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.bounds[0].total_cmp(&b.bounds[0]));
            let mut text = String::new();
            for label in row {
                let apart = text.chars().next_back().zip(label.text.chars().next());
                if apart.is_some_and(|(a, b)| !unspaced(a) && !unspaced(b)) {
                    text.push(' ');
                }
                text.push_str(&label.text);
            }
            text
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The distance between a box and a point.
fn away(b: &[f64; 4], p: &[f64; 2]) -> f64 {
    let dx = (b[0] - p[0]).max(p[0] - b[2]).max(0.0);
    let dy = (b[1] - p[1]).max(p[1] - b[3]).max(0.0);
    dx.hypot(dy)
}

impl Graph {
    /// The shape each shape stands in: the smallest one its box lies in.
    pub fn inside(&self) -> Vec<Option<usize>> {
        let within = |a: &[f64; 4], b: &[f64; 4]| {
            a[0] >= b[0] - 1.0 && a[1] >= b[1] - 1.0 && a[2] <= b[2] + 1.0 && a[3] <= b[3] + 1.0
        };
        (0..self.shapes.len())
            .map(|i| {
                let shape = &self.shapes[i];
                (0..self.shapes.len())
                    .filter(|j| {
                        *j != i
                            && self.shapes[*j].area() > shape.area()
                            && within(&shape.bounds, &self.shapes[*j].bounds)
                    })
                    .min_by(|a, b| self.shapes[*a].area().total_cmp(&self.shapes[*b].area()))
            })
            .collect()
    }

    /// The shapes in the order they are read, and the connectors by the
    /// shapes they join.
    fn sort(&mut self, em: f64) {
        let mut order: Vec<usize> = (0..self.shapes.len()).collect();
        // Shapes whose middles are within a height of text of each other
        // are of one row.
        let middle = |shape: &Shape| (shape.bounds[1] + shape.bounds[3]) / 2.0;
        order.sort_by(|a, b| middle(&self.shapes[*a]).total_cmp(&middle(&self.shapes[*b])));
        let mut rows: Vec<(usize, f64)> = vec![];
        let (mut row, mut top) = (0, f64::MIN);
        for i in &order {
            let y = middle(&self.shapes[*i]);
            if y - top > em {
                row += 1;
                top = y;
            }
            rows.push((row, self.shapes[*i].bounds[0]));
        }
        let mut keyed: Vec<(usize, (usize, f64))> = order.into_iter().zip(rows).collect();
        keyed.sort_by(|a, b| a.1.0.cmp(&b.1.0).then(a.1.1.total_cmp(&b.1.1)));
        let mut place = vec![0; self.shapes.len()];
        for (new, (old, _)) in keyed.iter().enumerate() {
            place[*old] = new;
        }
        let shapes: Vec<Shape> = keyed
            .iter()
            .map(|(old, _)| self.shapes[*old].clone())
            .collect();
        self.shapes = shapes;
        for connector in &mut self.connectors {
            for end in &mut connector.ends {
                *end = end.map(|old| place[old]);
            }
        }
        let key = |end: Option<usize>| end.unwrap_or(usize::MAX);
        self.connectors.sort_by(|a, b| {
            (key(a.ends[0]), key(a.ends[1]))
                .cmp(&(key(b.ends[0]), key(b.ends[1])))
                .then(a.points[0][1].total_cmp(&b.points[0][1]))
                .then(a.points[0][0].total_cmp(&b.points[0][0]))
        });
    }

    /// The record of the shapes and of the connectors, with the words of
    /// `labels` each holds: a word in a shape is the shape's, unless the
    /// shape holds other shapes and the word stands by a line in it; a word
    /// in no shape is that of the line it stands by. Measures are given
    /// `scale` times what they were found as, and `em` is the height of the
    /// text.
    pub fn record(mut self, labels: &[Label], em: f64, scale: f64) -> (Vec<Value>, Vec<Value>) {
        // A line with an arrowhead at one end runs to that end.
        for connector in &mut self.connectors {
            if connector.heads == [true, false] {
                connector.ends.swap(0, 1);
                connector.points.swap(0, 1);
                connector.heads = [false, true];
            }
        }
        self.sort(em);
        let inside = self.inside();
        let holds: Vec<bool> = (0..self.shapes.len())
            .map(|i| inside.contains(&Some(i)))
            .collect();
        // The shape each word is in, and the words of a line of text that
        // stand together in one shape (or in none) as one label.
        let within = |label: &Label| {
            let b = &label.bounds;
            let centre = [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0];
            (0..self.shapes.len())
                .filter(|i| self.shapes[*i].holds(centre[0], centre[1]))
                .min_by(|a, b| self.shapes[*a].area().total_cmp(&self.shapes[*b].area()))
        };
        // A letter read where a line runs is the line, misread: a dashed
        // arrow is read as 1 or +.
        let drawn = |label: &Label| {
            stroke_like(&label.text)
                && self.connectors.iter().any(|connector| {
                    connector
                        .trace
                        .iter()
                        .any(|point| away(&label.bounds, point) <= 1.0)
                })
        };
        let mut order: Vec<(&Label, Option<usize>)> = labels
            .iter()
            .filter(|label| !drawn(label))
            .map(|label| (label, within(label)))
            .collect();
        order.sort_by(|a, b| {
            a.0.line
                .cmp(&b.0.line)
                .then(a.0.bounds[0].total_cmp(&b.0.bounds[0]))
        });
        let mut phrases: Vec<(Label, Option<usize>)> = vec![];
        for (label, shape) in order {
            match phrases.last_mut() {
                Some((phrase, held))
                    if phrase.line == label.line
                        && *held == shape
                        && label.bounds[0] - phrase.bounds[2] <= LABEL_GAP * em =>
                {
                    let apart = phrase
                        .text
                        .chars()
                        .next_back()
                        .zip(label.text.chars().next());
                    if apart.is_some_and(|(a, b)| !unspaced(a) && !unspaced(b))
                        && label.bounds[0] - phrase.bounds[2] > super::SPACE * em
                    {
                        phrase.text.push(' ');
                    }
                    phrase.text.push_str(&label.text);
                    phrase.bounds = [
                        phrase.bounds[0].min(label.bounds[0]),
                        phrase.bounds[1].min(label.bounds[1]),
                        phrase.bounds[2].max(label.bounds[2]),
                        phrase.bounds[3].max(label.bounds[3]),
                    ];
                }
                _ => phrases.push((label.clone(), shape)),
            }
        }
        let mut of_shape: Vec<Vec<&Label>> = vec![vec![]; self.shapes.len()];
        let mut of_line: Vec<Vec<&Label>> = vec![vec![]; self.connectors.len()];
        for (label, shape) in &phrases {
            let b = &label.bounds;
            let shape = *shape;
            let line = || {
                (0..self.connectors.len())
                    .map(|i| {
                        let nearest = self.connectors[i]
                            .trace
                            .iter()
                            .map(|p| away(b, p))
                            .fold(f64::MAX, f64::min);
                        (i, nearest)
                    })
                    .filter(|(_, nearest)| *nearest <= LABEL_REACH * em)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            };
            match shape {
                Some(shape) if !holds[shape] => of_shape[shape].push(label),
                Some(shape) => match line() {
                    Some(line) => of_line[line].push(label),
                    None => of_shape[shape].push(label),
                },
                None => {
                    if let Some(line) = line() {
                        of_line[line].push(label);
                    }
                }
            }
        }
        let name = |i: usize| format!("s{}", i + 1);
        let measure = |n: f64| (n * scale).round() as i64;
        let shapes = self
            .shapes
            .iter()
            .enumerate()
            .map(|(i, shape)| {
                let b = &shape.bounds;
                let mut record = Map::new();
                record.insert("id".into(), json!(name(i)));
                record.insert("geometry".into(), json!(shape.geometry));
                record.insert(
                    "box".into(),
                    json!([
                        measure(b[0]),
                        measure(b[1]),
                        measure(b[2] - b[0]),
                        measure(b[3] - b[1])
                    ]),
                );
                let text = written(&mut of_shape[i]);
                if !text.is_empty() {
                    record.insert("text".into(), json!(text));
                }
                if let Some(fill) = shape.fill {
                    record.insert("fill".into(), json!(hex(fill)));
                }
                if let Some(line) = shape.line {
                    record.insert("line".into(), json!(hex(line)));
                }
                if let Some(outer) = inside[i] {
                    record.insert("inside".into(), json!(name(outer)));
                }
                Value::Object(record)
            })
            .collect();
        let connectors = self
            .connectors
            .iter()
            .enumerate()
            .map(|(i, connector)| {
                let mut record = Map::new();
                record.insert("id".into(), json!(format!("c{}", i + 1)));
                for (key, end) in ["from", "to"].iter().zip(connector.ends) {
                    if let Some(end) = end {
                        record.insert((*key).into(), json!(name(end)));
                    }
                }
                record.insert(
                    "arrow".into(),
                    json!(match connector.heads {
                        [false, false] => "none",
                        [true, true] => "both",
                        _ => "to",
                    }),
                );
                record.insert(
                    "points".into(),
                    json!(
                        connector
                            .points
                            .iter()
                            .map(|p| [measure(p[0]), measure(p[1])])
                            .collect::<Vec<_>>()
                    ),
                );
                let text = written(&mut of_line[i]);
                if !text.is_empty() {
                    record.insert("text".into(), json!(text));
                }
                Value::Object(record)
            })
            .collect();
        (shapes, connectors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EM: f64 = 10.0;

    fn shape(geometry: &'static str, bounds: [f64; 4]) -> Shape {
        Shape {
            geometry,
            bounds,
            fill: None,
            line: None,
            spans: None,
        }
    }

    fn label(text: &str, bounds: [f64; 4], line: usize) -> Label {
        Label {
            text: text.into(),
            bounds,
            line,
        }
    }

    /// A straight connector, traced a unit at a time.
    fn connector(ends: [Option<usize>; 2], heads: [bool; 2], points: [[f64; 2]; 2]) -> Connector {
        let [a, b] = points;
        let steps = (a[0] - b[0]).hypot(a[1] - b[1]).ceil().max(1.0) as usize;
        let trace = (0..=steps)
            .map(|step| {
                let t = step as f64 / steps as f64;
                [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
            })
            .collect();
        Connector {
            ends,
            heads,
            points,
            trace,
        }
    }

    #[test]
    fn a_shape_holds_what_its_outline_does_not_only_its_box() {
        let rect = shape("rect", [0.0, 0.0, 100.0, 50.0]);
        assert!(rect.holds(0.0, 0.0) && rect.holds(100.0, 50.0));
        assert!(!rect.holds(100.1, 25.0) && !rect.holds(50.0, -0.1));
        let ellipse = shape("ellipse", [0.0, 0.0, 100.0, 50.0]);
        assert!(ellipse.holds(50.0, 25.0) && ellipse.holds(100.0, 25.0));
        assert!(!ellipse.holds(5.0, 5.0));
        // A quarter of the way along and down is on a diamond's side.
        let diamond = shape("diamond", [0.0, 0.0, 100.0, 50.0]);
        assert!(diamond.holds(25.0, 12.5) && diamond.holds(50.0, 0.0));
        assert!(!diamond.holds(24.0, 12.0));
        // A shape of no width holds the line it is.
        let flat = shape("ellipse", [5.0, 0.0, 5.0, 10.0]);
        assert!(flat.holds(5.0, 5.0));
        assert!(!flat.holds(5.1, 5.0));
    }

    #[test]
    fn a_shape_found_among_pixels_holds_what_its_rows_cover() {
        let mut found = shape("rect", [0.0, 10.0, 100.0, 13.0]);
        found.spans = Some(Spans {
            top: 10,
            rows: vec![Some((0, 4)), None, Some((2, 3))],
        });
        // A pixel reaches a unit past where it starts.
        assert!(found.holds(4.5, 10.0) && found.holds(2.0, 12.9));
        assert!(!found.holds(5.5, 10.0));
        assert!(!found.holds(1.0, 11.0));
        assert!(!found.holds(50.0, 10.0));
    }

    #[test]
    fn one_letter_like_a_stroke_is_read_as_a_line() {
        for text in ["|", " 1 ", "→", "ー", "+", "l"] {
            assert!(stroke_like(text), "{text}");
        }
        for text in ["", " ", "11", "a", "A", "|-"] {
            assert!(!stroke_like(text), "{text}");
        }
    }

    #[test]
    fn a_shape_stands_in_the_smallest_shape_its_box_lies_in() {
        let graph = Graph {
            shapes: vec![
                shape("rect", [0.0, 0.0, 100.0, 100.0]),
                shape("rect", [10.0, 10.0, 60.0, 60.0]),
                shape("ellipse", [20.0, 20.0, 30.0, 30.0]),
                shape("rect", [200.0, 0.0, 210.0, 10.0]),
                // Out of the largest by less than a unit.
                shape("rect", [70.0, -0.5, 100.5, 20.0]),
            ],
            connectors: vec![],
        };
        assert_eq!(graph.inside(), [None, Some(0), Some(1), None, Some(0)]);
        // Of two alike, neither is in the other.
        let twins = Graph {
            shapes: vec![shape("rect", [0.0, 0.0, 10.0, 10.0]); 2],
            connectors: vec![],
        };
        assert_eq!(twins.inside(), [None, None]);
        assert!(Graph::default().inside().is_empty());
    }

    #[test]
    fn shapes_are_named_by_rows_from_the_top_and_connectors_follow_them() {
        let graph = Graph {
            shapes: vec![
                shape("rect", [100.0, 0.0, 140.0, 20.0]),
                // Its middle is lower by less than the text is high: of
                // the same row, and to the left.
                shape("rect", [0.0, 4.0, 40.0, 24.0]),
                shape("rect", [0.0, 100.0, 40.0, 120.0]),
            ],
            connectors: vec![
                connector(
                    [None, Some(1)],
                    [false, false],
                    [[0.0, 300.0], [20.0, 24.0]],
                ),
                connector(
                    [Some(0), Some(2)],
                    [false, false],
                    [[120.0, 20.0], [20.0, 100.0]],
                ),
                connector(
                    [Some(1), Some(0)],
                    [false, false],
                    [[40.0, 18.0], [100.0, 18.0]],
                ),
                connector(
                    [Some(1), Some(0)],
                    [false, false],
                    [[40.0, 8.0], [100.0, 8.0]],
                ),
            ],
        };
        let (shapes, connectors) = graph.record(&[], EM, 1.0);
        let boxes: Vec<_> = shapes
            .iter()
            .map(|s| (s["id"].clone(), s["box"].clone()))
            .collect();
        assert_eq!(
            boxes,
            [
                (json!("s1"), json!([0, 4, 40, 20])),
                (json!("s2"), json!([100, 0, 40, 20])),
                (json!("s3"), json!([0, 100, 40, 20]))
            ]
        );
        let joins: Vec<_> = connectors
            .iter()
            .map(|c| {
                (
                    c["id"].clone(),
                    c.get("from").cloned(),
                    c.get("to").cloned(),
                )
            })
            .collect();
        // By the shapes they join, then from the top down; one from no
        // shape last.
        assert_eq!(
            joins,
            [
                (json!("c1"), Some(json!("s1")), Some(json!("s2"))),
                (json!("c2"), Some(json!("s1")), Some(json!("s2"))),
                (json!("c3"), Some(json!("s2")), Some(json!("s3"))),
                (json!("c4"), None, Some(json!("s1")))
            ]
        );
        assert_eq!(connectors[0]["points"], json!([[40, 8], [100, 8]]));
    }

    #[test]
    fn a_line_with_its_arrowhead_at_its_start_runs_the_other_way() {
        let shapes = vec![
            shape("rect", [0.0, 0.0, 40.0, 20.0]),
            shape("rect", [100.0, 0.0, 140.0, 20.0]),
        ];
        let arrows = [
            ([true, false], "to", "s2", [[100, 10], [40, 10]]),
            ([false, true], "to", "s1", [[40, 10], [100, 10]]),
            ([true, true], "both", "s1", [[40, 10], [100, 10]]),
            ([false, false], "none", "s1", [[40, 10], [100, 10]]),
        ];
        for (heads, arrow, from, points) in arrows {
            let graph = Graph {
                shapes: shapes.clone(),
                connectors: vec![connector(
                    [Some(0), Some(1)],
                    heads,
                    [[40.0, 10.0], [100.0, 10.0]],
                )],
            };
            let (_, connectors) = graph.record(&[], EM, 1.0);
            let c = &connectors[0];
            assert_eq!(c["arrow"], arrow, "{heads:?}");
            assert_eq!(c["from"], from, "{heads:?}");
            assert_eq!(c["points"], json!(points), "{heads:?}");
        }
    }

    #[test]
    fn measures_are_scaled_and_rounded_and_colours_given_in_hex() {
        let mut filled = shape("roundRect", [0.6, 1.2, 10.6, 6.2]);
        filled.fill = Some([255, 0, 16]);
        filled.line = Some([0, 0, 0]);
        let graph = Graph {
            shapes: vec![filled],
            connectors: vec![connector(
                [Some(0), None],
                [false, false],
                [[10.6, 3.0], [40.2, 3.0]],
            )],
        };
        let (shapes, connectors) = graph.record(&[], EM, 2.0);
        assert_eq!(
            shapes[0],
            json!({
                "id": "s1",
                "geometry": "roundRect",
                "box": [1, 2, 20, 10],
                "fill": "FF0010",
                "line": "000000"
            })
        );
        assert_eq!(
            connectors[0],
            json!({"id": "c1", "from": "s1", "arrow": "none", "points": [[21, 6], [80, 6]]})
        );
    }

    #[test]
    fn a_word_is_its_shapes_unless_the_shape_holds_others_and_it_stands_by_a_line() {
        let graph = Graph {
            shapes: vec![
                shape("rect", [0.0, 0.0, 300.0, 200.0]),
                shape("rect", [20.0, 80.0, 80.0, 120.0]),
                shape("rect", [200.0, 80.0, 260.0, 120.0]),
            ],
            connectors: vec![connector(
                [Some(1), Some(2)],
                [false, true],
                [[80.0, 100.0], [200.0, 100.0]],
            )],
        };
        let labels = [
            label("Zone", [10.0, 5.0, 40.0, 15.0], 0),
            label("A", [45.0, 95.0, 55.0, 105.0], 1),
            // Of one line with A, but in another shape.
            label("B", [225.0, 95.0, 235.0, 105.0], 1),
            label("I", [240.0, 95.0, 244.0, 105.0], 1),
            label("yes", [130.0, 88.0, 145.0, 96.0], 2),
            // A letter read where the line runs is the line.
            label("1", [100.0, 97.0, 105.0, 103.0], 3),
            label("far", [400.0, 400.0, 420.0, 410.0], 4),
        ];
        let (shapes, connectors) = graph.record(&labels, EM, 1.0);
        let texts: Vec<_> = shapes.iter().map(|s| s.get("text").cloned()).collect();
        assert_eq!(
            texts,
            [Some(json!("Zone")), Some(json!("A")), Some(json!("B I"))]
        );
        assert_eq!(shapes[1]["inside"], "s1");
        assert!(shapes[0].get("inside").is_none());
        assert_eq!(connectors[0]["text"], "yes");
        // Away from every line, a word in a shape holding others is its own.
        let (shapes, connectors) = Graph {
            shapes: vec![
                shape("rect", [0.0, 0.0, 300.0, 200.0]),
                shape("rect", [20.0, 80.0, 80.0, 120.0]),
            ],
            connectors: vec![],
        }
        .record(&[label("yes", [130.0, 88.0, 145.0, 96.0], 0)], EM, 1.0);
        assert_eq!(shapes[0]["text"], "yes");
        assert!(connectors.is_empty());
    }

    #[test]
    fn the_words_of_a_shape_are_spaced_as_written_and_their_rows_kept() {
        let graph = Graph {
            shapes: vec![shape("rect", [0.0, 0.0, 100.0, 100.0])],
            connectors: vec![],
        };
        let labels = [
            // Read from the bottom up, and out of order along a line.
            label("x", [10.0, 60.0, 15.0, 70.0], 0),
            label("y", [16.0, 60.0, 21.0, 70.0], 0),
            label("world", [45.0, 40.0, 75.0, 50.0], 1),
            label("Hello", [10.0, 40.0, 40.0, 50.0], 1),
            label("東京", [10.0, 10.0, 30.0, 20.0], 2),
            label("駅", [32.0, 10.0, 42.0, 20.0], 2),
        ];
        let (shapes, _) = graph.record(&labels, EM, 1.0);
        assert_eq!(shapes[0]["text"], "東京駅\nHello world\nxy");
    }

    #[test]
    fn an_empty_graph_records_nothing() {
        let (shapes, connectors) =
            Graph::default().record(&[label("lost", [0.0, 0.0, 10.0, 10.0], 0)], EM, 1.0);
        assert!(shapes.is_empty() && connectors.is_empty());
    }
}
