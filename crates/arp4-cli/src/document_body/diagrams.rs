//! Diagrams of a content page: drawings joined by lines, written as one
//! `diagram` element at the place of the first of their elements. The texts
//! of its shapes and lines are its only values; its shapes, where they are and
//! what each line joins follow the original's drawings. A check box is
//! written the same way as one `checkbox` element: its label, the only value
//! it holds, with its state and the cell it is linked to.
use super::*;

/// The kind of the element a diagram is written as.
pub(crate) const DIAGRAM: &str = "diagram";
/// The kind of the element a check box is written as.
pub(crate) const CHECKBOX: &str = "checkbox";

/// What a check box shows besides its label: whether the original saved it
/// checked (`None` when mixed, neither on nor off), and the cell it is
/// linked to, as the original names it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CheckBox {
    pub(crate) checked: Option<bool>,
    pub(crate) linked_cell: Option<String>,
}

/// A shape of a diagram: its key, the name of its geometry, where it is on
/// the page, the shape holding it, and the elements of its text, by their
/// places in a page's metadata (`T` = `usize`) or by their IDs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DiagramShape<T = usize> {
    pub(crate) key: String,
    pub(crate) name: String,
    pub(crate) at: Option<String>,
    pub(crate) inside: Option<String>,
    pub(crate) texts: Vec<T>,
}

/// What an end of a line meets: a shape of the diagram by its key, or
/// something else (a cell, a picture, nothing) by its label; `near` when the
/// original does not connect it and it meets what it touches or lies on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LineEnd {
    Shape { key: String, near: bool },
    Other { label: String, near: bool },
}

/// The arrowheads of a line: at its end, at its start, at both, or none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Arrow {
    Forward,
    Backward,
    Both,
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DiagramLine<T = usize> {
    pub(crate) start: LineEnd,
    pub(crate) end: LineEnd,
    pub(crate) arrow: Arrow,
    pub(crate) dashed: bool,
    pub(crate) texts: Vec<T>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Diagram<T = usize> {
    pub(crate) at: Option<String>,
    pub(crate) shapes: Vec<DiagramShape<T>>,
    pub(crate) lines: Vec<DiagramLine<T>>,
    /// Set for a check box, written alone as a `checkbox` element: its one
    /// shape is the box and holds the label, and it has no lines.
    pub(crate) check_box: Option<CheckBox>,
    /// Its elements: its drawings, and for a page the texts of its shapes
    /// and lines too.
    pub(crate) members: Vec<T>,
}

/// The diagrams of a page, by the places of their elements, and what is
/// read of its visuals: of each picture written as an element, by its place,
/// and of the visuals of the page no element is written for. These readings
/// follow the pictures and the structure interpretation: a page writes them,
/// and they are checked, not taken, when it is read.
#[derive(Default)]
pub(crate) struct Diagrams {
    list: Vec<Diagram>,
    of: HashMap<usize, usize>,
    readings: HashMap<usize, std::sync::Arc<Ordered<'static>>>,
    visuals: Option<Ordered<'static>>,
}

/// The member of a page holding the readings of its visuals no element is
/// written for.
pub(crate) const VISUALS: &str = "visuals";

impl Diagrams {
    pub(crate) fn new(mut list: Vec<Diagram>) -> Result<Self> {
        let mut of = HashMap::default();
        for (index, diagram) in list.iter_mut().enumerate() {
            diagram.members.sort_unstable();
            diagram.members.dedup();
            ensure!(!diagram.members.is_empty(), "diagram without elements");
            for &place in &diagram.members {
                ensure!(of.insert(place, index).is_none(), "element in two diagrams");
            }
        }
        Ok(Self {
            list,
            of,
            readings: HashMap::default(),
            visuals: None,
        })
    }

    /// These with the readings `readings` of the pictures written as
    /// elements, by their places, and `visuals` of the page's other visuals.
    pub(crate) fn read(
        mut self,
        readings: HashMap<usize, std::sync::Arc<Ordered<'static>>>,
        visuals: &[std::sync::Arc<Ordered<'static>>],
    ) -> Self {
        self.readings = readings;
        self.visuals = (!visuals.is_empty())
            .then(|| Ordered::List(visuals.iter().map(|v| (**v).clone()).collect()));
        self
    }

    /// What is read of the picture written as the element at `place`.
    pub(crate) fn reading(&self, place: usize) -> Option<&Ordered<'static>> {
        self.readings.get(&place).map(|reading| &**reading)
    }

    /// What is read of the visuals of the page no element is written for.
    pub(crate) fn visuals(&self) -> Option<&Ordered<'static>> {
        self.visuals.as_ref()
    }

    /// The value of the element of the kind `kind` at `place` as the page
    /// holds it, read from `value` as a page writes it: null for a picture
    /// or a shape written with what is read of it, which is checked to be
    /// what the original and the structure interpretation give. A page that
    /// leaves it out (null) is taken too, and writes it when written again.
    pub(crate) fn held(&self, place: usize, kind: &str, value: Value) -> Result<Value> {
        let Some(reading) = self.reading(place) else {
            return Ok(value);
        };
        ensure!(
            value.is_null() || value == reading.to_json(),
            "what is written of the {kind} follows the original and the structure interpretation; \
             leave it as written and change it with `spec structure edit` and `documents structure-save`"
        );
        Ok(Value::Null)
    }

    /// Takes the readings of the page's other visuals out of the members
    /// `fields` of a page as written, checked like [`Diagrams::held`]; a
    /// page may leave them out.
    pub(crate) fn take_visuals(&self, fields: &mut serde_json::Map<String, Value>) -> Result<()> {
        let written = fields.remove(VISUALS);
        ensure!(
            written.is_none() || written == self.visuals.as_ref().map(Ordered::to_json),
            "the readings under {VISUALS} follow the pictures and the structure interpretation; \
             leave them as written and change them with `spec structure edit` and `documents structure-save`"
        );
        Ok(())
    }

    /// The diagram holding the element at `place`, and whether the element
    /// is its first, where the diagram is written.
    pub(crate) fn of(&self, place: usize) -> Option<(&Diagram, bool)> {
        let diagram = &self.list[*self.of.get(&place)?];
        Some((diagram, diagram.members[0] == place))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.list.is_empty() && self.readings.is_empty()
    }
}

/// A value written with its members in a set order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ordered<'v> {
    Map(Vec<(&'static str, Ordered<'v>)>),
    List(Vec<Ordered<'v>>),
    /// A list written on one line, such as a row of a table.
    Row(Vec<Ordered<'v>>),
    Text(String),
    Flag(Option<bool>),
    Value(&'v Value),
    /// A value held, such as a number a picture's chart shows.
    Held(Value),
}

impl Ordered<'_> {
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::Map(members) => Value::Object(
                members
                    .iter()
                    .map(|(key, value)| ((*key).to_owned(), value.to_json()))
                    .collect(),
            ),
            Self::List(items) | Self::Row(items) => {
                Value::Array(items.iter().map(Ordered::to_json).collect())
            }
            Self::Text(text) => Value::String(text.clone()),
            Self::Flag(flag) => json!(flag),
            Self::Value(value) => (*value).clone(),
            Self::Held(value) => value.clone(),
        }
    }
}

impl Serialize for Ordered<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Map(members) => {
                let mut map = s.serialize_map(Some(members.len()))?;
                for (key, value) in members {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
            Self::List(items) => {
                let mut seq = s.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Row(items) => serde_saphyr::FlowSeq(items).serialize(s),
            Self::Text(text) => s.serialize_str(text),
            Self::Flag(flag) => flag.serialize(s),
            Self::Value(value) => value.serialize(s),
            Self::Held(value) => value.serialize(s),
        }
    }
}

/// A text value as a label shows it: on one line.
fn shown(value: &Value) -> String {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Diagram {
    /// The kind of the element it is written as.
    pub(crate) fn kind(&self) -> &'static str {
        if self.check_box.is_some() {
            CHECKBOX
        } else {
            DIAGRAM
        }
    }

    /// Why an element of it may not be written apart from it.
    pub(crate) fn written_apart(&self) -> &'static str {
        if self.check_box.is_some() {
            "a check box is written as one checkbox element with its label; edit the label there"
        } else {
            "the drawings lines join, a group holds or a shape encloses are written as one diagram; edit their texts there"
        }
    }

    /// Where the diagram is, as messages name it.
    fn name(&self) -> String {
        let kind = if self.check_box.is_some() {
            "check box"
        } else {
            "diagram"
        };
        match (&self.at, self.shapes.first()) {
            (Some(at), _) => format!("{kind} at {at}"),
            (None, Some(shape)) => format!("{kind} of {}", shape.key),
            (None, None) => kind.into(),
        }
    }

    /// The body of the diagram, `text` giving the value of each element of
    /// a text by its place.
    pub(crate) fn body<'v>(
        &self,
        text: &dyn Fn(usize) -> Result<&'v Value>,
    ) -> Result<Ordered<'v>> {
        let texts = |places: &[usize]| -> Result<Option<Ordered<'v>>> {
            Ok(match places {
                [] => None,
                [place] => Some(Ordered::Value(text(*place)?)),
                places => Some(Ordered::List(
                    places
                        .iter()
                        .map(|place| Ok(Ordered::Value(text(*place)?)))
                        .collect::<Result<_>>()?,
                )),
            })
        };
        if let Some(check_box) = &self.check_box {
            let mut members = vec![];
            if let Some(text) = texts(self.shapes.first().map_or(&[], |s| &s.texts))? {
                members.push(("text", text));
            }
            members.push(("checked", Ordered::Flag(check_box.checked)));
            if let Some(cell) = &check_box.linked_cell {
                members.push(("linked_cell", Ordered::Text(cell.clone())));
            }
            if let Some(at) = &self.at {
                members.push(("at", Ordered::Text(at.clone())));
            }
            return Ok(Ordered::Map(members));
        }
        // A shape by its text, or by its key when it has none or another
        // shape shows the same.
        let mut labels: HashMap<&str, String> = HashMap::default();
        let mut counts: HashMap<String, usize> = HashMap::default();
        for shape in &self.shapes {
            let label = shape
                .texts
                .iter()
                .map(|&place| Ok(shown(text(place)?)))
                .collect::<Result<Vec<_>>>()?
                .join(" ")
                .trim()
                .to_owned();
            *counts.entry(label.clone()).or_default() += 1;
            labels.insert(&shape.key, label);
        }
        let label = |key: &str| -> String {
            match labels.get(key) {
                Some(label) if label.is_empty() => key.to_owned(),
                Some(label) if counts[label] > 1 => format!("{label}({key})"),
                Some(label) => label.clone(),
                None => key.to_owned(),
            }
        };
        let end_label = |end: &LineEnd| -> (String, bool) {
            match end {
                LineEnd::Shape { key, near } => (label(key), *near),
                LineEnd::Other { label, near } => (label.clone(), *near),
            }
        };
        let mut shapes = vec![];
        for shape in &self.shapes {
            let mut members = vec![
                ("id", Ordered::Text(shape.key.clone())),
                ("shape", Ordered::Text(shape.name.clone())),
            ];
            if let Some(at) = &shape.at {
                members.push(("at", Ordered::Text(at.clone())));
            }
            if let Some(inside) = &shape.inside {
                members.push(("in", Ordered::Text(inside.clone())));
            }
            if let Some(text) = texts(&shape.texts)? {
                members.push(("text", text));
            }
            shapes.push(Ordered::Map(members));
        }
        let mut lines = vec![];
        for line in &self.lines {
            let (start, end) = (end_label(&line.start), end_label(&line.end));
            let (first, second, mark) = match line.arrow {
                Arrow::Forward => (start, end, "→"),
                Arrow::Backward => (end, start, "→"),
                Arrow::Both => (start, end, "↔"),
                Arrow::None => (start, end, "—"),
            };
            let mut written = format!("{} {mark} {}", first.0, second.0);
            let mut notes = vec![];
            if line.dashed {
                notes.push("破線".to_owned());
            }
            match (first.1, second.1) {
                (true, true) => notes.push("両端は近接で推定".into()),
                (true, false) => notes.push(format!("{}側は近接で推定", first.0)),
                (false, true) => notes.push(format!("{}側は近接で推定", second.0)),
                (false, false) => {}
            }
            if !notes.is_empty() {
                written.push_str(&format!("（{}）", notes.join("・")));
            }
            lines.push(match texts(&line.texts)? {
                Some(text) => Ordered::Map(vec![("line", Ordered::Text(written)), ("text", text)]),
                None => Ordered::Text(written),
            });
        }
        let mut members = vec![];
        if let Some(at) = &self.at {
            members.push(("at", Ordered::Text(at.clone())));
        }
        if !shapes.is_empty() {
            members.push(("shapes", Ordered::List(shapes)));
        }
        if !lines.is_empty() {
            members.push(("lines", Ordered::List(lines)));
        }
        Ok(Ordered::Map(members))
    }

    /// The values of the elements of the diagram, by their places, read from
    /// its body `value`: the texts it holds, after checking that the rest of
    /// it is as the original's drawings make it.
    pub(crate) fn values(&self, value: Value) -> Result<Vec<(usize, Value)>> {
        let name = self.name();
        let changed = || {
            format!(
                "{name}: its shapes and lines follow the original's drawings; edit only their texts"
            )
        };
        ensure!(
            value.is_object(),
            "{name} must be a map of {}",
            if self.check_box.is_some() {
                "its label and state"
            } else {
                "its shapes and lines"
            }
        );
        let mut texts: HashMap<usize, Value> = HashMap::default();
        let mut take = |item: &Value, places: &[usize], owner: &str| -> Result<()> {
            let text = &item["text"];
            match places {
                [] => ensure!(item.get("text").is_none(), "{owner} has no text"),
                [place] => {
                    ensure!(item.get("text").is_some(), "{owner} lost its text");
                    ensure!(
                        scalar(text),
                        "the text of {owner} must be text, a number, a boolean or null"
                    );
                    texts.insert(*place, text.clone());
                }
                places => {
                    let given = text
                        .as_array()
                        .filter(|given| given.len() == places.len())
                        .with_context(|| {
                            format!(
                                "{owner} must keep its {} paragraphs as a list",
                                places.len()
                            )
                        })?;
                    for (place, text) in places.iter().zip(given) {
                        ensure!(
                            scalar(text),
                            "the paragraphs of {owner} must be text, numbers, booleans or null"
                        );
                        texts.insert(*place, text.clone());
                    }
                }
            }
            Ok(())
        };
        if self.check_box.is_some() {
            take(&value, self.shapes.first().map_or(&[], |s| &s.texts), &name)?;
            let expected = self
                .body(&|place| texts.get(&place).context("check box label missing"))?
                .to_json();
            ensure!(
                expected == value,
                "{name}: its state, linked cell and place follow the original's check box; edit only its text"
            );
            return Ok(self
                .members
                .iter()
                .map(|place| (*place, texts.remove(place).unwrap_or(Value::Null)))
                .collect());
        }
        let shapes = value["shapes"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        ensure!(shapes.len() == self.shapes.len(), changed());
        for (shape, item) in self.shapes.iter().zip(shapes) {
            ensure!(item["id"] == shape.key.as_str(), changed());
            take(item, &shape.texts, &format!("shape {}", shape.key))?;
        }
        let lines = value["lines"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        ensure!(lines.len() == self.lines.len(), changed());
        for (index, (line, item)) in self.lines.iter().zip(lines).enumerate() {
            if !line.texts.is_empty() || item.is_object() {
                take(item, &line.texts, &format!("line {} of {name}", index + 1))?;
            }
        }
        let expected = self
            .body(&|place| texts.get(&place).context("diagram text missing"))?
            .to_json();
        // What a line joins is written with the texts of the shapes, which
        // an edit of a text leaves behind until the page is written again.
        let mut value = value;
        if let (Some(given), Some(lines)) = (
            value.get_mut("lines").and_then(Value::as_array_mut),
            expected["lines"].as_array(),
        ) {
            for (given, line) in given.iter_mut().zip(lines) {
                match (given, line) {
                    (given @ Value::String(_), Value::String(_)) => *given = line.clone(),
                    (Value::Object(given), Value::Object(line)) if given.contains_key("line") => {
                        given.insert("line".into(), line["line"].clone());
                    }
                    _ => {}
                }
            }
        }
        ensure!(expected == value, changed());
        Ok(self
            .members
            .iter()
            .map(|place| (*place, texts.remove(place).unwrap_or(Value::Null)))
            .collect())
    }
}

/// The elements `elements` of a content page as the metadata places them: a
/// page writes the elements of each diagram together at the place of the
/// first, and this puts each of them back in its own place.
pub(crate) fn expand(
    elements: Vec<BodyElement>,
    metadata: &[Meta],
    diagrams: &Diagrams,
) -> Result<Vec<BodyElement>> {
    if diagrams.is_empty()
        && elements
            .iter()
            .all(|e| !matches!(e.kind, DIAGRAM | CHECKBOX))
    {
        return Ok(elements);
    }
    let mut written = elements.into_iter();
    let mut pending: HashMap<usize, Value> = HashMap::default();
    let mut out = Vec::with_capacity(metadata.len());
    for (place, e) in metadata.iter().enumerate() {
        let kind = BodyElement::kind_named(string(&e["type"])?).context("unknown element type")?;
        if let Some(value) = pending.remove(&place) {
            out.push(BodyElement { kind, value });
            continue;
        }
        let element = written.next().context("element count changed")?;
        if matches!(element.kind, DIAGRAM | CHECKBOX) {
            let (diagram, first) = diagrams.of(place).with_context(|| {
                format!(
                    "a {} is written where the original's drawings make none",
                    element.kind
                )
            })?;
            ensure!(
                first && diagram.kind() == element.kind,
                "element count changed"
            );
            pending.extend(diagram.values(element.value)?);
            let value = pending.remove(&place).context("diagram element missing")?;
            out.push(BodyElement { kind, value });
        } else {
            if let Some((diagram, _)) = diagrams.of(place) {
                bail!(diagram.written_apart());
            }
            let value = diagrams.held(place, element.kind, element.value)?;
            out.push(BodyElement {
                kind: element.kind,
                value,
            });
        }
    }
    ensure!(written.next().is_none(), "element count changed");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(key: &str, inside: Option<&str>, texts: &[usize]) -> DiagramShape {
        DiagramShape {
            key: key.to_owned(),
            name: "rect".to_owned(),
            at: None,
            inside: inside.map(str::to_owned),
            texts: texts.to_vec(),
        }
    }

    fn end(key: &str, near: bool) -> LineEnd {
        LineEnd::Shape {
            key: key.to_owned(),
            near,
        }
    }

    fn line(start: LineEnd, finish: LineEnd, arrow: Arrow) -> DiagramLine {
        DiagramLine {
            start,
            end: finish,
            arrow,
            dashed: false,
            texts: vec![],
        }
    }

    /// Shapes s1 (text at 1), s2 (2 and 3) in s3 (no text) and s4 (4), and a
    /// line with the text at 5; the drawing itself is at 0.
    fn flow(lines: Vec<DiagramLine>) -> Diagram {
        Diagram {
            at: Some("B2:D9".to_owned()),
            shapes: vec![
                shape("s1", None, &[1]),
                shape("s2", Some("s3"), &[2, 3]),
                shape("s3", None, &[]),
                shape("s4", None, &[4]),
            ],
            lines,
            check_box: None,
            members: vec![0, 1, 2, 3, 4, 5],
        }
    }

    fn texts() -> Vec<Value> {
        vec![
            Value::Null,
            json!("受付"),
            json!("検品\n担当"),
            json!(3),
            json!("受付"),
            json!("はい"),
        ]
    }

    fn body(diagram: &Diagram, texts: &[Value]) -> Value {
        diagram.body(&|place| Ok(&texts[place])).unwrap().to_json()
    }

    #[test]
    fn a_line_is_written_by_the_texts_of_what_it_joins() {
        let mut dashed = line(end("s2", true), end("s3", false), Arrow::Backward);
        dashed.dashed = true;
        let mut labelled = line(end("s1", false), end("s2", false), Arrow::Forward);
        labelled.texts = vec![5];
        let cell = LineEnd::Other {
            label: "セルA1".to_owned(),
            near: true,
        };
        let diagram = flow(vec![
            labelled,
            dashed,
            line(end("s4", true), end("s2", true), Arrow::Both),
            line(end("s4", false), cell, Arrow::None),
            line(end("lost", false), end("s3", false), Arrow::Forward),
        ]);
        assert_eq!(
            body(&diagram, &texts()),
            json!({
                "at":"B2:D9",
                "shapes":[
                    {"id":"s1","shape":"rect","text":"受付"},
                    {"id":"s2","shape":"rect","in":"s3","text":["検品\n担当",3]},
                    {"id":"s3","shape":"rect"},
                    {"id":"s4","shape":"rect","text":"受付"}],
                "lines":[
                    // Two shapes show 受付, and are told by their keys.
                    {"line":"受付(s1) → 検品 担当 3","text":"はい"},
                    "s3 → 検品 担当 3（破線・検品 担当 3側は近接で推定）",
                    "受付(s4) ↔ 検品 担当 3（両端は近接で推定）",
                    "受付(s4) — セルA1（セルA1側は近接で推定）",
                    "lost → s3"]
            })
        );
    }

    /// The texts are what a page edits; a line may still name its shapes by
    /// the texts they had.
    #[test]
    fn the_texts_of_an_edited_diagram_are_read_back() {
        let mut labelled = line(end("s1", false), end("s2", false), Arrow::Forward);
        labelled.texts = vec![5];
        let diagram = flow(vec![
            labelled,
            line(end("s2", false), end("s4", false), Arrow::Forward),
        ]);
        let mut edited = body(&diagram, &texts());
        edited["shapes"][0]["text"] = json!("申請");
        edited["shapes"][1]["text"][1] = json!(false);
        edited["lines"][0]["text"] = Value::Null;
        assert_eq!(
            diagram.values(edited).unwrap(),
            [
                (0, Value::Null),
                (1, json!("申請")),
                (2, json!("検品\n担当")),
                (3, json!(false)),
                (4, json!("受付")),
                (5, Value::Null),
            ]
        );
    }

    #[test]
    fn what_follows_the_drawings_is_not_edited() {
        let diagram = flow(vec![line(
            end("s1", false),
            end("s2", false),
            Arrow::Forward,
        )]);
        let written = body(&diagram, &texts());
        let refused = |change: &dyn Fn(&mut Value)| {
            let mut edited = written.clone();
            change(&mut edited);
            format!("{:#}", diagram.values(edited).unwrap_err())
        };
        let follows = "its shapes and lines follow the original's drawings";
        for (change, told) in [
            (
                &(|v: &mut Value| v["shapes"][0]["shape"] = json!("ellipse"))
                    as &dyn Fn(&mut Value),
                follows,
            ),
            (&|v| v["shapes"][0]["id"] = json!("s9"), follows),
            (&|v| v["at"] = json!("A1"), follows),
            (&|v| v["more"] = json!(1), follows),
            (
                &|v| drop(v["shapes"].as_array_mut().unwrap().pop()),
                follows,
            ),
            (
                &|v| v["lines"].as_array_mut().unwrap().push(json!("a → b")),
                follows,
            ),
            (
                &|v| v["shapes"][2]["text"] = json!("x"),
                "shape s3 has no text",
            ),
            (
                &|v| drop(v["shapes"][0].as_object_mut().unwrap().remove("text")),
                "shape s1 lost its text",
            ),
            (&|v| v["shapes"][0]["text"] = json!(["x"]), "must be text"),
            (
                &|v| v["shapes"][1]["text"] = json!(["x"]),
                "must keep its 2 paragraphs",
            ),
            (
                &|v| v["shapes"][1]["text"] = json!([{}, 1]),
                "the paragraphs of shape s2 must be text",
            ),
            (
                &|v| *v = json!("図"),
                "must be a map of its shapes and lines",
            ),
        ] {
            let error = refused(change);
            assert!(error.contains(told), "{told}: {error}");
            assert!(
                error.contains("diagram at B2:D9") || error.contains("shape s"),
                "{error}"
            );
        }
    }

    fn check_box(texts: &[usize]) -> Diagram {
        Diagram {
            at: None,
            shapes: vec![shape("c1", None, texts)],
            lines: vec![],
            check_box: Some(CheckBox {
                checked: Some(true),
                linked_cell: Some("B4".to_owned()),
            }),
            members: vec![0],
        }
    }

    #[test]
    fn of_a_check_box_the_label_alone_is_edited() {
        let diagram = check_box(&[0]);
        let written = body(&diagram, &[json!("確認済み")]);
        assert_eq!(
            written,
            json!({"text":"確認済み","checked":true,"linked_cell":"B4"})
        );
        assert_eq!(diagram.kind(), CHECKBOX);
        let mut edited = written.clone();
        edited["text"] = json!("承認済み");
        assert_eq!(diagram.values(edited).unwrap(), [(0, json!("承認済み"))]);
        let mut turned = written;
        turned["checked"] = json!(false);
        let error = diagram.values(turned).unwrap_err().to_string();
        assert!(error.contains("check box of c1: its state"), "{error}");
        let mixed = Diagram {
            check_box: Some(CheckBox {
                checked: None,
                linked_cell: None,
            }),
            ..check_box(&[])
        };
        assert_eq!(body(&mixed, &[]), json!({"checked":null}));
    }

    #[test]
    fn an_element_is_of_one_diagram() {
        let diagrams = Diagrams::new(vec![flow(vec![])]).unwrap();
        assert!(diagrams.of(0).unwrap().1);
        assert!(!diagrams.of(4).unwrap().1);
        assert!(diagrams.of(6).is_none());
        assert!(!diagrams.is_empty());
        assert!(Diagrams::new(vec![check_box(&[0]), flow(vec![])]).is_err());
        let mut empty = check_box(&[]);
        empty.members.clear();
        assert!(Diagrams::new(vec![empty]).is_err());
    }

    /// What is read of a picture is written and checked, and not taken as a
    /// value of the document.
    #[test]
    fn the_readings_of_pictures_are_checked_and_left_out() {
        let reading = Ordered::Map(vec![("text", Ordered::Text("図".to_owned()))]);
        let diagrams = Diagrams::default().read(
            HashMap::from_iter([(2, std::sync::Arc::new(reading.clone()))]),
            &[std::sync::Arc::new(reading)],
        );
        assert_eq!(diagrams.held(1, "picture", json!("x")).unwrap(), "x");
        for written in [json!({"text":"図"}), Value::Null] {
            assert_eq!(diagrams.held(2, "picture", written).unwrap(), Value::Null);
        }
        assert!(diagrams.held(2, "picture", json!({"text":"別"})).is_err());
        let mut page = json!({"visuals":[{"text":"図"}],"page":1});
        let fields = page.as_object_mut().unwrap();
        diagrams.take_visuals(fields).unwrap();
        assert_eq!(fields.len(), 1);
        diagrams.take_visuals(fields).unwrap();
        fields.insert("visuals".to_owned(), json!([]));
        assert!(diagrams.take_visuals(fields).is_err());
    }
}
