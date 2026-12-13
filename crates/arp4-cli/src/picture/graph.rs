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
