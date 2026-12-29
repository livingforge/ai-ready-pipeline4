//! Shape operations on PowerPoint slides: a shape, picture or connector
//! changed (place, size, rotation, fill, line, name), added or deleted, and a
//! picture's image replaced. Places and sizes are in points on the slide, as
//! the extraction's drawings give them.
use super::slide_drawings::{self, Frame, Place};
use super::*;
use std::ops::Range;

const EMU_PER_POINT: f64 = 12_700.0;
const SHAPE_KINDS: &[&str] = &[
    "update_shape",
    "add_shape",
    "delete_shape",
    "add_picture",
    "replace_picture",
    "add_connector",
];
/// An edit of a part: a byte range and its replacement.
type Edit = (Range<usize>, String);

pub(super) const IMAGE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

/// Whether `value` is a shape operation.
pub fn is_shape_operation(value: &Value) -> bool {
    value["kind"]
        .as_str()
        .is_some_and(|kind| SHAPE_KINDS.contains(&kind))
}

/// What an operation sets on a shape. Places and sizes are points on the
/// slide, rotation degrees, colours `RRGGBB` or `none`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShapeProperties {
    pub left: Option<f64>,
    pub top: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub rotation: Option<f64>,
    pub fill: Option<String>,
    pub line: Option<String>,
    pub line_weight: Option<f64>,
    pub name: Option<String>,
}

impl ShapeProperties {
    fn parse(value: &Value) -> Result<Self> {
        let Some(object) = value.as_object() else {
            return Ok(Self::default());
        };
        let number = |key: &str, minimum: f64| -> Result<Option<f64>> {
            object
                .get(key)
                .map(|v| {
                    let n = v
                        .as_f64()
                        .with_context(|| format!("shape {key} must be a number"))?;
                    ensure!(
                        n.is_finite() && n >= minimum && n.abs() <= 100_000.0,
                        "shape {key} must be a number of points from {minimum} up to 100000"
                    );
                    Ok(n)
                })
                .transpose()
        };
        let color = |key: &str| -> Result<Option<String>> {
            object
                .get(key)
                .map(|v| {
                    let color =
                        string(v).with_context(|| format!("shape {key} must be RRGGBB or none"))?;
                    ensure!(
                        color == "none"
                            || (color.len() == 6
                                && color
                                    .bytes()
                                    .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))),
                        "shape {key} must be six uppercase hexadecimal digits (RRGGBB) or none"
                    );
                    Ok(color.to_owned())
                })
                .transpose()
        };
        let name = object
            .get("name")
            .map(|v| {
                let name = string(v).context("shape name must be a string")?;
                ensure!(!name.trim().is_empty(), "shape name must not be empty");
                Ok::<_, anyhow::Error>(name.to_owned())
            })
            .transpose()?;
        Ok(Self {
            left: number("left", -100_000.0)?,
            top: number("top", -100_000.0)?,
            width: number("width", 0.0)?,
            height: number("height", 0.0)?,
            rotation: object
                .get("rotation")
                .map(|v| v.as_f64().context("shape rotation must be degrees"))
                .transpose()?,
            fill: color("fill")?,
            line: color("line")?,
            line_weight: number("line_weight", 0.0)?,
            name,
        })
    }

    fn placed(&self) -> bool {
        self.left.is_some() && self.top.is_some() && self.width.is_some() && self.height.is_some()
    }

    /// Whether any of them places the shape.
    fn places(&self) -> bool {
        self.left.is_some()
            || self.top.is_some()
            || self.width.is_some()
            || self.height.is_some()
            || self.rotation.is_some()
    }

    /// `place` with what they set.
    fn placing(&self, mut place: Place) -> Place {
        for (value, set) in
            place
                .area
                .iter_mut()
                .zip([self.left, self.top, self.width, self.height])
        {
            if let Some(points) = set {
                *value = points * EMU_PER_POINT;
            }
        }
        place.rotation = self.rotation.unwrap_or(place.rotation);
        place
    }

    /// Sets what `later` sets.
    fn merge(&mut self, later: &Self) {
        fn set<T: Clone>(old: &mut Option<T>, new: &Option<T>) {
            if new.is_some() {
                old.clone_from(new);
            }
        }
        set(&mut self.left, &later.left);
        set(&mut self.top, &later.top);
        set(&mut self.width, &later.width);
        set(&mut self.height, &later.height);
        set(&mut self.rotation, &later.rotation);
        set(&mut self.fill, &later.fill);
        set(&mut self.line, &later.line);
        set(&mut self.line_weight, &later.line_weight);
        set(&mut self.name, &later.name);
    }
}

/// The two ends of a connector: a shape and its connection site.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectorEnd {
    pub shape: String,
    pub site: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShapeEdit {
    Update {
        shape: String,
        properties: ShapeProperties,
    },
    Add {
        name: String,
        shape_type: String,
        properties: ShapeProperties,
        text: Option<String>,
    },
    Delete {
        shape: String,
    },
    AddPicture {
        name: String,
        description: Option<String>,
        asset: String,
        properties: ShapeProperties,
    },
    ReplacePicture {
        shape: String,
        asset: String,
    },
    AddConnector {
        name: String,
        connector_type: String,
        begin: ConnectorEnd,
        end: ConnectorEnd,
        properties: ShapeProperties,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShapeOperation {
    pub id: String,
    pub slide: String,
    pub edit: ShapeEdit,
}

impl ShapeOperation {
    /// The image asset the operation adds, if any.
    pub fn asset(&self) -> Option<&str> {
        match &self.edit {
            ShapeEdit::AddPicture { asset, .. } | ShapeEdit::ReplacePicture { asset, .. } => {
                Some(asset)
            }
            _ => None,
        }
    }
}

/// The shape operation (its ID) an error comes from, as the context of it.
#[derive(Debug)]
pub struct FailedOperation(pub String);

impl std::fmt::Display for FailedOperation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "shape operation {}", self.0)
    }
}

/// The shape operations among `values`, in order.
pub fn parse_shape_operations(values: &[Value]) -> Result<Vec<ShapeOperation>> {
    let mut operations: Vec<ShapeOperation> = vec![];
    for value in values.iter().filter(|value| is_shape_operation(value)) {
        let id = string(&value["id"])?;
        identifier(id)?;
        ensure!(
            !crate::data::blank(string(&value["reason"])?),
            "operation reason required"
        );
        let slide = string(&value["slide"])?.to_owned();
        let properties = ShapeProperties::parse(&value["properties"])
            .with_context(|| format!("shape operation {id}"))?;
        let name = || -> Result<String> {
            let name = string(&value["name"]).context("the new shape needs a name")?;
            ensure!(!name.trim().is_empty(), "the new shape needs a name");
            Ok(name.to_owned())
        };
        let asset = || -> Result<String> {
            let asset = string(&value["asset"])?;
            ensure!(
                asset.starts_with("assets/")
                    && !asset.contains('\\')
                    && !asset
                        .split('/')
                        .any(|part| part.is_empty() || part == "." || part == ".."),
                "picture asset must be a project assets path"
            );
            Ok(asset.to_owned())
        };
        let end = |key: &str| -> Result<ConnectorEnd> {
            Ok(ConnectorEnd {
                shape: string(&value[key]["shape"])?.to_owned(),
                site: u32::try_from(
                    value[key]["site"]
                        .as_u64()
                        .context("connection site must be a number")?,
                )?,
            })
        };
        let edit = match string(&value["kind"])? {
            "update_shape" => {
                ensure!(
                    properties != ShapeProperties::default(),
                    "update_shape {id} changes no property"
                );
                ShapeEdit::Update {
                    shape: string(&value["shape"])?.to_owned(),
                    properties,
                }
            }
            "add_shape" => {
                ensure!(
                    properties.placed(),
                    "add_shape {id} takes left, top, width and height"
                );
                let shape_type = string(&value["shape_type"])?.to_owned();
                ensure!(
                    matches!(
                        shape_type.as_str(),
                        "rectangle" | "rounded_rectangle" | "ellipse" | "textbox" | "line"
                    ),
                    "shape_type must be rectangle, rounded_rectangle, ellipse, textbox or line"
                );
                let text = value["text"].as_str().map(str::to_owned);
                ensure!(
                    text.is_none() || shape_type != "line",
                    "a line holds no text"
                );
                ensure!(
                    !text
                        .iter()
                        .flat_map(|text| text.chars())
                        .any(|c| c.is_control() && c != '\n' && c != '\t'),
                    "shape text must not hold control characters but line breaks and tabs"
                );
                ShapeEdit::Add {
                    name: name()?,
                    shape_type,
                    properties,
                    text,
                }
            }
            "delete_shape" => ShapeEdit::Delete {
                shape: string(&value["shape"])?.to_owned(),
            },
            "add_picture" => {
                ensure!(
                    properties.placed(),
                    "add_picture {id} takes left, top, width and height"
                );
                ShapeEdit::AddPicture {
                    name: name()?,
                    description: value["description"].as_str().map(str::to_owned),
                    asset: asset()?,
                    properties,
                }
            }
            "replace_picture" => ShapeEdit::ReplacePicture {
                shape: string(&value["shape"])?.to_owned(),
                asset: asset()?,
            },
            "add_connector" => {
                let connector_type = string(&value["connector_type"])?.to_owned();
                ensure!(
                    matches!(connector_type.as_str(), "straight" | "elbow" | "curve"),
                    "connector_type must be straight, elbow or curve"
                );
                ShapeEdit::AddConnector {
                    name: name()?,
                    connector_type,
                    begin: end("begin")?,
                    end: end("end")?,
                    properties,
                }
            }
            other => bail!("unknown shape operation {other}"),
        };
        operations.push(ShapeOperation {
            id: id.to_owned(),
            slide,
            edit,
        });
    }
    Ok(operations)
}

fn emu(points: f64) -> i64 {
    (points * EMU_PER_POINT).round() as i64
}

/// The shape properties element of an object (`p:spPr`, `p:grpSpPr`).
fn shape_properties<'a, 'input>(node: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    node.children().find(|n| {
        n.has_tag_name((PRESENTATION, "spPr")) || n.has_tag_name((PRESENTATION, "grpSpPr"))
    })
}

/// The children of DrawingML shape properties in schema order (CT_ShapeProperties).
const SHAPE_ORDER: [&str; 15] = [
    "xfrm",
    "custGeom",
    "prstGeom",
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
    "ln",
    "effectLst",
    "effectDag",
    "scene3d",
    "sp3d",
    "extLst",
];
/// The children of line properties in schema order (CT_LineProperties).
const LINE_ORDER: [&str; 12] = [
    "noFill",
    "solidFill",
    "gradFill",
    "pattFill",
    "prstDash",
    "custDash",
    "round",
    "bevel",
    "miter",
    "headEnd",
    "tailEnd",
    "extLst",
];
const FILLS: [&str; 6] = [
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
];

/// Whether the fill `color` (`RRGGBB`, or `none`) is dark enough for light
/// text: its relative luminance is below a half.
fn dark(color: &str) -> bool {
    let channel = |at: usize| {
        u8::from_str_radix(color.get(at..at + 2).unwrap_or("FF"), 16).map_or(1.0, |v| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        })
    };
    color != "none" && 0.2126 * channel(0) + 0.7152 * channel(2) + 0.0722 * channel(4) < 0.5
}

fn fill_xml(color: &str) -> String {
    if color == "none" {
        "<a:noFill/>".into()
    } else {
        format!("<a:solidFill><a:srgbClr val=\"{color}\"/></a:solidFill>")
    }
}

/// A transform element `name` for `place`, with `members` (the box a group
/// lays its members out in) after its own.
fn xfrm_xml(name: &str, place: &Place, members: &str) -> String {
    let [x, y, w, h] = place.area.map(|v| v.round() as i64);
    let rotation = (place.rotation * 60_000.0).round() as i64;
    let mut attributes = String::new();
    if rotation != 0 {
        attributes.push_str(&format!(" rot=\"{rotation}\""));
    }
    for (flip, name) in place.flips.iter().zip(["flipH", "flipV"]) {
        if *flip {
            attributes.push_str(&format!(" {name}=\"1\""));
        }
    }
    format!(
        "<{name}{attributes}><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/>{members}</{name}>"
    )
}

/// The line of a new object, or nothing when the operation gives none.
fn line_xml(properties: &ShapeProperties) -> String {
    if properties.line.is_none() && properties.line_weight.is_none() {
        return String::new();
    }
    let weight = properties
        .line_weight
        .map(|w| format!(" w=\"{}\"", emu(w)))
        .unwrap_or_default();
    let color = properties.line.as_deref().map(fill_xml).unwrap_or_default();
    format!("<a:ln{weight}>{color}</a:ln>")
}

/// Gives the columns (`gridCol`, `w`) or rows (`tr`, `h`) of the table
/// `table` sizes that add up to `total` in the proportions they have.
fn scaled_table(
    source: &str,
    table: Node<'_, '_>,
    (element, attribute): (&str, &str),
    total: f64,
) -> Result<Vec<Edit>> {
    let parts: Vec<_> = table
        .children()
        .flat_map(|n| {
            // The columns are in the table's grid, the rows in the table.
            let inner = n.has_tag_name((DRAWING, "tblGrid"));
            std::iter::once(n).chain(n.children().filter(move |_| inner))
        })
        .filter(|n| n.has_tag_name((DRAWING, element)))
        .collect();
    let sizes: Vec<f64> = parts
        .iter()
        .map(|n| {
            n.attribute(attribute)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0)
        })
        .collect();
    let old: f64 = sizes.iter().sum();
    let (mut before, mut passed) = (0, 0.0);
    let mut edits = vec![];
    for (node, size) in parts.iter().zip(sizes) {
        passed += if old > 0.0 {
            size / old
        } else {
            1.0 / parts.len() as f64
        };
        let end = (passed * total).round() as i64;
        let size = format!("{attribute}=\"{}\"", end - before);
        before = end;
        edits.push(match node.attributes().find(|a| a.name() == attribute) {
            Some(old) => (old.range(), size),
            None => {
                let at = node.range().start + crate::fonts::opening_tag(source, *node)?.len();
                (at..at, format!(" {size}"))
            }
        });
    }
    Ok(edits)
}

/// The edits that leave the object `node` of `source` as `change` says, its
/// picture showing the image of `relationship`, and the rows of its table
/// adding up to `rows`.
fn updated(
    source: &str,
    node: Node<'_, '_>,
    change: &Change<'_>,
    relationship: Option<&str>,
    rows: Option<f64>,
) -> Result<Vec<Edit>> {
    let properties = &change.set;
    let mut edits = vec![];
    if let Some(name) = &properties.name {
        let element = slide_drawings::properties(node).context("shape without properties")?;
        let opening = crate::fonts::opening_tag(source, element)?;
        let renamed = format!(
            "{} name=\"{}\"",
            crate::fonts::without_attribute(opening, "name")?,
            crate::fonts::attribute_text(name)
        );
        edits.push((
            element.range().start..element.range().start + opening.len(),
            renamed,
        ));
    }
    if let Some(relationship) = relationship {
        let blip = node
            .descendants()
            .find(|n| n.has_tag_name((DRAWING, "blip")))
            .context("picture without an image")?;
        edits.extend(crate::excel::shown_image(
            source,
            blip,
            relationship,
            "PowerPoint",
        )?);
    }
    if node.has_tag_name((PRESENTATION, "graphicFrame")) {
        let Some(place) = &change.place else {
            return Ok(edits);
        };
        // A graphic frame (table, chart) keeps its place in `p:xfrm`.
        let xfrm = node
            .children()
            .find(|n| n.has_tag_name((PRESENTATION, "xfrm")))
            .context("graphic frame without a place")?;
        let name = crate::fonts::qualified_name(source, xfrm);
        edits.push((xfrm.range(), xfrm_xml(name, place, "")));
        // A table is drawn in the sizes of its columns and rows.
        if let Some(table) = node
            .descendants()
            .find(|n| n.has_tag_name((DRAWING, "tbl")))
        {
            if properties.width.is_some() {
                edits.extend(scaled_table(
                    source,
                    table,
                    ("gridCol", "w"),
                    place.area[2],
                )?);
            }
            if let Some(rows) = rows {
                edits.extend(scaled_table(source, table, ("tr", "h"), rows)?);
            }
        }
        return Ok(edits);
    }
    let lined = properties.line.is_some() || properties.line_weight.is_some();
    if change.place.is_none() && properties.fill.is_none() && !lined {
        return Ok(edits);
    }
    let spec = shape_properties(node).context("shape without shape properties")?;
    let name = crate::fonts::qualified_name(source, spec).to_owned();
    let mut children = crate::fonts::children_of(source, spec);
    if let Some(place) = &change.place {
        // A group keeps the child extent its shapes are laid out in.
        let members: String = spec
            .children()
            .find(|n| n.has_tag_name((DRAWING, "xfrm")))
            .into_iter()
            .flat_map(|old| old.children())
            .filter(|n| n.has_tag_name((DRAWING, "chOff")) || n.has_tag_name((DRAWING, "chExt")))
            .map(|n| source[n.range()].to_owned())
            .collect();
        children.retain(|(child, _)| child != "xfrm");
        crate::fonts::insert_ordered(
            &mut children,
            ("xfrm".into(), xfrm_xml("a:xfrm", place, &members)),
            &SHAPE_ORDER,
        );
    }
    if let Some(fill) = &properties.fill {
        children.retain(|(child, _)| !FILLS.contains(&child.as_str()));
        crate::fonts::insert_ordered(
            &mut children,
            ("solidFill".into(), fill_xml(fill)),
            &SHAPE_ORDER,
        );
    }
    if lined {
        let existing = spec.children().find(|n| n.has_tag_name((DRAWING, "ln")));
        let mut line_children = existing
            .map(|l| crate::fonts::children_of(source, l))
            .unwrap_or_default();
        let mut opening = match existing {
            Some(line) => crate::fonts::opening_tag(source, line)?.to_owned(),
            None => "<a:ln".to_owned(),
        };
        if let Some(weight) = properties.line_weight {
            opening = format!(
                "{} w=\"{}\"",
                crate::fonts::without_attribute(&opening, "w")?,
                emu(weight)
            );
        }
        if let Some(color) = &properties.line {
            line_children.retain(|(child, _)| !FILLS.contains(&child.as_str()));
            crate::fonts::insert_ordered(
                &mut line_children,
                ("solidFill".into(), fill_xml(color)),
                &LINE_ORDER,
            );
        }
        let line = if line_children.is_empty() {
            format!("{opening}/>")
        } else {
            format!(
                "{opening}>{}</a:ln>",
                line_children
                    .into_iter()
                    .map(|(_, xml)| xml)
                    .collect::<String>()
            )
        };
        children.retain(|(child, _)| child != "ln");
        crate::fonts::insert_ordered(&mut children, ("ln".into(), line), &SHAPE_ORDER);
    }
    let opening = crate::fonts::opening_tag(source, spec)?;
    let content: String = children.into_iter().map(|(_, xml)| xml).collect();
    edits.push((spec.range(), format!("{opening}>{content}</{name}>")));
    Ok(edits)
}

/// The point of a shape with geometry `geometry` its connection site `site`
/// is at, as DrawingML numbers them: from its middle in halves of its box.
fn site(geometry: &str, site: u32) -> Result<(f64, f64)> {
    Ok(match geometry {
        "rect" | "roundRect" => match site {
            0 => (0.0, -1.0),
            1 => (-1.0, 0.0),
            2 => (0.0, 1.0),
            3 => (1.0, 0.0),
            _ => bail!(
                "a rectangle has connection sites 0 (top), 1 (left), 2 (bottom) and 3 (right)"
            ),
        },
        "ellipse" => {
            ensure!(
                site < 8,
                "an ellipse has connection sites 0 (top) to 7, counterclockwise"
            );
            // Counterclockwise from the top, every 45 degrees.
            let angle = std::f64::consts::FRAC_PI_2 + f64::from(site) * std::f64::consts::FRAC_PI_4;
            (angle.cos(), -angle.sin())
        }
        other => bail!(
            "connectors join rectangles, rounded rectangles and ellipses; the shape is {other}"
        ),
    })
}

/// The DrawingML preset geometry of a new shape's type.
fn geometry(shape_type: &str) -> &'static str {
    match shape_type {
        "rounded_rectangle" => "roundRect",
        "ellipse" => "ellipse",
        "line" => "line",
        _ => "rect",
    }
}

/// An object of the slide: one there, or the one an operation adds, by its
/// place among the added.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Object<'x, 'i> {
    There(Node<'x, 'i>),
    New(usize),
}

/// What the operations so far make of an object of the slide.
#[derive(Default)]
struct Change<'o> {
    /// The last operation on it. None for a connector following the shapes
    /// it joins.
    operation: Option<&'o str>,
    /// Its place in the coordinates of the group holding it, once set.
    place: Option<Place>,
    /// What they set, the last of each.
    set: ShapeProperties,
    asset: Option<&'o str>,
    /// How many row operations were recorded when the last height was set.
    rows: usize,
}

/// An object an operation adds, as the operations so far leave it.
struct Added<'o, 'x, 'i> {
    id: u64,
    operation: &'o str,
    place: Place,
    /// Its name and what draws it.
    set: ShapeProperties,
    kind: New<'o, 'x, 'i>,
}

enum New<'o, 'x, 'i> {
    Shape {
        shape_type: &'o str,
        text: Option<&'o str>,
    },
    Picture {
        description: Option<&'o str>,
        asset: &'o str,
    },
    Connector {
        connector_type: &'o str,
        /// The shapes it runs between, with the site of each and its point.
        ends: [(Object<'x, 'i>, u32, (f64, f64)); 2],
    },
}

/// The shapes of a slide as the operations taken one after another leave
/// them. The part is written from this once all are taken, so that each
/// shape is written once however many of them change it.
struct Shapes<'o, 'x, 'i> {
    part: &'o str,
    /// The part the slide was copied from, whose drawing IDs name its shapes.
    origin: &'o str,
    by_id: BTreeMap<u64, Node<'x, 'i>>,
    changes: BTreeMap<Node<'x, 'i>, Change<'o>>,
    /// The drawing ID the next object added takes.
    next: u64,
    added: Vec<Added<'o, 'x, 'i>>,
    by_operation: BTreeMap<&'o str, usize>,
    /// Those deleted, with the operation that did.
    deleted: BTreeMap<Object<'x, 'i>, &'o str>,
    /// The connectors joined to each object.
    joined: BTreeMap<Object<'x, 'i>, Vec<Object<'x, 'i>>>,
    /// Where the objects start whose text the slide's content holds.
    with_text: BTreeSet<usize>,
}

/// The drawing ID (`p:cNvPr`) of an object.
pub(super) fn drawing_id(node: Node<'_, '_>) -> Option<u64> {
    slide_drawings::properties(node)?
        .attribute("id")?
        .parse()
        .ok()
}

/// The ends of the connector `node` of the slide that join a shape: whether
/// it is the last end, the ID of the shape and the site.
fn joins(node: Node<'_, '_>) -> impl Iterator<Item = (usize, u64, u32)> {
    node.descendants().filter_map(|n| {
        let end = if n.has_tag_name((DRAWING, "stCxn")) {
            0
        } else if n.has_tag_name((DRAWING, "endCxn")) {
            1
        } else {
            return None;
        };
        Some((
            end,
            n.attribute("id")?.parse().ok()?,
            n.attribute("idx").and_then(|i| i.parse().ok()).unwrap_or(0),
        ))
    })
}

/// The preset geometry of an object of the slide.
fn preset<'x>(node: Node<'x, '_>) -> Option<&'x str> {
    shape_properties(node)?
        .children()
        .find(|n| n.has_tag_name((DRAWING, "prstGeom")))?
        .attribute("prst")
}

impl<'o, 'x, 'i> Shapes<'o, 'x, 'i> {
    /// The object `name` names: a drawing ID, or the operation adding it.
    fn resolve(&self, name: &str) -> Result<Object<'x, 'i>> {
        let object = match self.by_operation.get(name) {
            Some(added) => Object::New(*added),
            None => {
                let (owner, id) = name
                    .rsplit_once('#')
                    .with_context(|| format!("{name} is not a shape: name it by its drawing ID (<slide part>#<id>) or by the operation that adds it"))?;
                ensure!(
                    owner == self.part || owner == self.origin,
                    "{name} is a shape of another slide"
                );
                let id: u64 = id
                    .parse()
                    .with_context(|| format!("{name} is not a drawing ID"))?;
                Object::There(
                    *self
                        .by_id
                        .get(&id)
                        .with_context(|| format!("{name} is not a shape of the slide"))?,
                )
            }
        };
        if let Some(by) = self.deleted_by(object) {
            bail!(
                "{name} is deleted by operation {by}; take that operation back with documents operations remove to keep the shape"
            );
        }
        Ok(object)
    }

    /// The operation that deleted `object`, or a group holding it.
    fn deleted_by(&self, object: Object<'x, 'i>) -> Option<&'o str> {
        match object {
            Object::New(_) => self.deleted.get(&object).copied(),
            Object::There(node) => node
                .ancestors()
                .find_map(|n| self.deleted.get(&Object::There(n)).copied()),
        }
    }

    fn add(
        &mut self,
        operation: &'o str,
        place: Place,
        set: &ShapeProperties,
        name: &str,
        kind: New<'o, 'x, 'i>,
    ) {
        self.by_operation.insert(operation, self.added.len());
        self.added.push(Added {
            id: self.next,
            operation,
            place,
            set: ShapeProperties {
                name: Some(name.to_owned()),
                ..set.clone()
            },
            kind,
        });
        self.next += 1;
    }

    /// What names `object` in an operation.
    fn name(&self, object: Object<'x, 'i>) -> String {
        match object {
            Object::New(added) => self.added[added].operation.to_owned(),
            Object::There(node) => {
                format!("{}#{}", self.origin, drawing_id(node).unwrap_or_default())
            }
        }
    }

    /// The groups holding `node`, the nearest first, where they are now.
    fn frames(&self, node: Node<'x, 'i>) -> Vec<Frame> {
        slide_drawings::groups_of(node)
            .filter_map(|group| Frame::of(group, self.own_place(group)))
            .collect()
    }

    /// Where `node` is now in the coordinates of the group holding it.
    fn own_place(&self, node: Node<'x, 'i>) -> Option<Place> {
        self.changes
            .get(&node)
            .and_then(|change| change.place)
            .or_else(|| Place::read(node))
    }

    /// Where `object` is now on the slide. A connector the operations add
    /// is where the shapes it joins are.
    fn place(&self, object: Object<'x, 'i>) -> Option<Place> {
        match object {
            Object::There(node) => {
                let own = self.own_place(node)?;
                Some(
                    self.frames(node)
                        .iter()
                        .fold(own, |place, frame| frame.outside(place)),
                )
            }
            Object::New(added) => {
                let added = &self.added[added];
                match &added.kind {
                    New::Connector { ends, .. } => {
                        let [from, to] = ends
                            .each_ref()
                            .map(|(shape, _, at)| self.place(*shape).map(|p| p.point(*at)));
                        Some(added.place.between(from?, to?))
                    }
                    _ => Some(added.place),
                }
            }
        }
    }

    /// Puts `node` at `place` on the slide.
    fn put(&mut self, node: Node<'x, 'i>, place: Place) -> Result<()> {
        let own = self
            .frames(node)
            .iter()
            .rev()
            .fold(place, |place, frame| frame.inside(place));
        ensure!(
            own.area.iter().all(|v| v.is_finite()),
            "a group holding the shape has no width or height, so the shape cannot be placed in it"
        );
        self.changes.entry(node).or_default().place = Some(own);
        Ok(())
    }

    fn update(
        &mut self,
        operation: &'o str,
        object: Object<'x, 'i>,
        properties: &ShapeProperties,
        rows: usize,
    ) -> Result<()> {
        let connector = match object {
            Object::There(node) => {
                ensure!(
                    !(node.has_tag_name((PRESENTATION, "graphicFrame"))
                        || node.has_tag_name((PRESENTATION, "grpSp")))
                        || properties.fill.is_none()
                            && properties.line.is_none()
                            && properties.line_weight.is_none(),
                    "fill and line apply to shapes, pictures and connectors; a group or graphic frame has none"
                );
                node.has_tag_name((PRESENTATION, "cxnSp"))
            }
            Object::New(added) => matches!(self.added[added].kind, New::Connector { .. }),
        };
        ensure!(
            !connector || properties.fill.is_none(),
            "a connector has no fill; --line gives its color"
        );
        if properties.places() {
            ensure!(
                !connector || matches!(object, Object::There(_)),
                "a connector runs between the shapes it joins; move those"
            );
            let place = match self.place(object) {
                Some(place) => place,
                // A placeholder placed by its layout keeps its own turn.
                None => {
                    ensure!(
                        properties.placed(),
                        "the shape takes its place from the slide layout; give left, top, width and height together"
                    );
                    match object {
                        Object::There(node) => Place::turn(node),
                        Object::New(_) => Place::default(),
                    }
                }
            };
            let place = properties.placing(place);
            match object {
                Object::There(node) => self.put(node, place)?,
                Object::New(added) => self.added[added].place = place,
            }
        }
        match object {
            Object::There(node) => {
                let change = self.changes.entry(node).or_default();
                change.operation = Some(operation);
                change.set.merge(properties);
                if properties.height.is_some() {
                    change.rows = rows;
                }
            }
            Object::New(added) => self.added[added].set.merge(properties),
        }
        Ok(())
    }

    fn delete(&mut self, operation: &'o str, name: &str, object: Object<'x, 'i>) -> Result<()> {
        // The object with those a group holds, which go with it.
        let gone: Vec<Object<'x, 'i>> = match object {
            Object::New(_) => vec![object],
            Object::There(node) => {
                ensure!(
                    !node
                        .descendants()
                        .any(|n| self.with_text.contains(&n.range().start)),
                    "{name} shows text of the slide's content; delete its paragraphs with documents rows delete and apply first, or delete the shape in PowerPoint"
                );
                node.descendants()
                    .filter(|n| slide_drawings::object(*n))
                    .map(Object::There)
                    .collect()
            }
        };
        let within: BTreeSet<_> = gone.iter().copied().collect();
        // A connector an earlier operation deleted joins nothing.
        let joined: BTreeSet<String> = gone
            .iter()
            .filter_map(|object| self.joined.get(object))
            .flatten()
            .filter(|connector| {
                !within.contains(connector) && self.deleted_by(**connector).is_none()
            })
            .map(|connector| self.name(*connector))
            .collect();
        ensure!(
            joined.is_empty(),
            "{name} is joined by a connector ({}); delete the connector first",
            joined.into_iter().collect::<Vec<_>>().join(", ")
        );
        self.deleted.insert(object, operation);
        Ok(())
    }

    /// Runs the connectors of the slide to the shapes the operations moved,
    /// as PowerPoint does, but those an operation places itself.
    fn follow(&mut self) -> Result<()> {
        if self.changes.values().all(|change| change.place.is_none()) {
            return Ok(());
        }
        let connectors: Vec<Node<'x, 'i>> = self
            .by_id
            .values()
            .copied()
            .filter(|n| n.has_tag_name((PRESENTATION, "cxnSp")))
            .collect();
        for connector in connectors {
            if self
                .changes
                .get(&connector)
                .is_some_and(|change| change.set.places())
                || self.deleted_by(Object::There(connector)).is_some()
            {
                continue;
            }
            let (Some(old), Some(now)) = (
                slide_drawings::slide_place(connector),
                self.place(Object::There(connector)),
            ) else {
                continue;
            };
            let corners = [(-1.0, -1.0), (1.0, 1.0)];
            let stays = corners.map(|corner| now.point(corner));
            let mut ends = stays;
            for (end, id, index) in joins(connector) {
                let Some(shape) = self.by_id.get(&id).copied() else {
                    continue;
                };
                let Some(there) = self.place(Object::There(shape)) else {
                    continue;
                };
                ends[end] = match slide_drawings::slide_place(shape) {
                    // The end keeps the point of the shape it is at.
                    Some(was) => there.point(was.at(old.point(corners[end]))),
                    // A placeholder its layout placed so far.
                    None => match site(preset(shape).unwrap_or("rect"), index) {
                        Ok(at) => there.point(at),
                        Err(_) => continue,
                    },
                };
            }
            let moved = stays
                .iter()
                .zip(&ends)
                .any(|(a, b)| (a.0 - b.0).abs() > 1.0 || (a.1 - b.1).abs() > 1.0);
            if moved {
                self.put(connector, now.between(ends[0], ends[1]))?;
            }
        }
        Ok(())
    }
}

/// An object the written slide is checked for.
pub(super) struct Expected {
    /// What names it in a message.
    what: String,
    pub(super) id: u64,
    /// None for an object deleted.
    shown: Option<Shown>,
}

struct Shown {
    /// Its place on the slide, when an operation or a shape it joins set it.
    place: Option<Place>,
    set: ShapeProperties,
    asset: Option<String>,
    /// The IDs of the shapes a new connector joins.
    joins: Option<[Option<u64>; 2]>,
}

/// What the shape operations on a slide make of it.
pub(super) struct ShapedSlide {
    pub edits: Vec<Edit>,
    pub expected: Vec<Expected>,
    /// The lines of text of the added shapes, in order.
    pub texts: Vec<String>,
}

/// The edits the shape `operations` make to slide `part` (`source`, `xml`).
/// `origin` is the part the slide was copied from, whose drawing IDs name its
/// shapes too; `layout` is its text, whose shapes cannot be deleted; `rows`
/// are the row operations on it, and `rows_before` gives how many of them were
/// recorded before a shape operation; `pictures` gives the relationship ID of
/// each picture asset in the slide.
#[allow(clippy::too_many_arguments)]
pub(super) fn slide_edits<'o>(
    source: &str,
    xml: &Document<'_>,
    part: &'o str,
    origin: &'o str,
    operations: &[&'o ShapeOperation],
    layout: &slide_text::SlideLayout<'_, '_>,
    rows: &[&crate::excel::StructuralOperation],
    rows_before: impl Fn(&str) -> usize,
    pictures: &BTreeMap<String, String>,
) -> Result<ShapedSlide> {
    let tree = xml
        .descendants()
        .find(|n| n.has_tag_name((PRESENTATION, "spTree")))
        .context("slide without a shape tree")?;
    let mut by_id: BTreeMap<u64, Node<'_, '_>> = BTreeMap::new();
    for node in slide_drawings::objects_of(tree) {
        if let Some(id) = drawing_id(node) {
            by_id.entry(id).or_insert(node);
        }
    }
    let mut joined: BTreeMap<Object<'_, '_>, Vec<Object<'_, '_>>> = BTreeMap::new();
    for node in by_id
        .values()
        .filter(|n| n.has_tag_name((PRESENTATION, "cxnSp")))
    {
        for (_, id, _) in joins(*node) {
            if let Some(shape) = by_id.get(&id) {
                joined
                    .entry(Object::There(*shape))
                    .or_default()
                    .push(Object::There(*node));
            }
        }
    }
    let next = xml
        .descendants()
        .filter(|n| n.has_tag_name((PRESENTATION, "cNvPr")))
        .filter_map(|n| n.attribute("id")?.parse::<u64>().ok())
        .max()
        .unwrap_or(1)
        + 1;
    let mut shapes = Shapes {
        part,
        origin,
        by_id,
        changes: BTreeMap::new(),
        next,
        added: vec![],
        by_operation: BTreeMap::new(),
        deleted: BTreeMap::new(),
        joined,
        with_text: layout
            .blocks
            .iter()
            .flat_map(|b| b.runs.iter().copied().chain(b.empty))
            .filter_map(|n| {
                n.ancestors().find(|a| {
                    slide_drawings::object(*a) && !a.has_tag_name((PRESENTATION, "grpSp"))
                })
            })
            .map(|n| n.range().start)
            .collect(),
    };
    for operation in operations {
        let id = operation.id.as_str();
        let mut take = || -> Result<()> {
            match &operation.edit {
                ShapeEdit::Update { shape, properties } => {
                    let object = shapes.resolve(shape)?;
                    shapes.update(id, object, properties, rows_before(id))?;
                }
                ShapeEdit::Delete { shape } => {
                    let object = shapes.resolve(shape)?;
                    shapes.delete(id, shape, object)?;
                }
                ShapeEdit::Add {
                    name,
                    shape_type,
                    properties,
                    text,
                } => {
                    let place = properties.placing(Place::default());
                    let kind = New::Shape {
                        shape_type,
                        text: text.as_deref(),
                    };
                    shapes.add(id, place, properties, name, kind);
                }
                ShapeEdit::AddPicture {
                    name,
                    description,
                    asset,
                    properties,
                } => {
                    let place = properties.placing(Place::default());
                    let kind = New::Picture {
                        description: description.as_deref(),
                        asset,
                    };
                    shapes.add(id, place, properties, name, kind);
                }
                ShapeEdit::ReplacePicture { shape, asset: new } => match shapes.resolve(shape)? {
                    Object::There(node) => {
                        ensure!(
                            node.has_tag_name((PRESENTATION, "pic")),
                            "{shape} is not a picture"
                        );
                        let change = shapes.changes.entry(node).or_default();
                        change.operation = Some(id);
                        change.asset = Some(new);
                    }
                    Object::New(added) => match &mut shapes.added[added].kind {
                        New::Picture { asset, .. } => *asset = new,
                        _ => bail!("{shape} is not a picture"),
                    },
                },
                ShapeEdit::AddConnector {
                    name,
                    connector_type,
                    begin,
                    end,
                    properties,
                } => {
                    let mut ends = vec![];
                    for end in [begin, end] {
                        let object = shapes.resolve(&end.shape)?;
                        let geometry = match object {
                            Object::There(node) => preset(node).unwrap_or("custom"),
                            Object::New(added) => match &shapes.added[added].kind {
                                New::Shape { shape_type, .. } => geometry(shape_type),
                                New::Picture { .. } => "rect",
                                New::Connector { .. } => "a connector",
                            },
                        };
                        let at = site(geometry, end.site)?;
                        ensure!(
                            shapes.place(object).is_some(),
                            "{} takes its place from the slide layout; place it first",
                            end.shape
                        );
                        ends.push((object, end.site, at));
                    }
                    for (object, ..) in &ends {
                        shapes
                            .joined
                            .entry(*object)
                            .or_default()
                            .push(Object::New(shapes.added.len()));
                    }
                    let kind = New::Connector {
                        connector_type,
                        ends: [ends[0], ends[1]],
                    };
                    shapes.add(id, Place::default(), properties, name, kind);
                }
            }
            Ok(())
        };
        take().with_context(|| FailedOperation(id.to_owned()))?;
    }
    shapes.follow()?;

    let relationship = |asset: &str| -> Result<&str> {
        pictures
            .get(asset)
            .map(String::as_str)
            .context("picture asset missing")
    };
    let mut result = ShapedSlide {
        edits: vec![],
        expected: vec![],
        texts: vec![],
    };
    // The heights of the tables after the first row operations, by their count.
    let mut heights: BTreeMap<usize, BTreeMap<usize, f64>> = BTreeMap::new();
    for (node, change) in &shapes.changes {
        if shapes.deleted_by(Object::There(*node)).is_some() {
            continue;
        }
        let what = match change.operation {
            Some(operation) => format!("shape operation {operation}"),
            None => format!("connector {}", shapes.name(Object::There(*node))),
        };
        let image = change.asset.map(relationship).transpose()?;
        // The rows add up to the height with those inserted and deleted
        // before it was set, which copy and lose rows as scaled here.
        let total = match (change.set.height, change.place) {
            (Some(_), Some(place)) if change.rows == 0 => Some(place.area[3]),
            (Some(_), Some(place)) => {
                let mut of = |count: usize| -> Result<Option<f64>> {
                    if let std::collections::btree_map::Entry::Vacant(entry) = heights.entry(count)
                    {
                        entry.insert(layout.table_heights(&rows[..count])?);
                    }
                    Ok(node
                        .descendants()
                        .find_map(|n| heights[&count].get(&n.range().start).copied())
                        .filter(|height| *height > 0.0))
                };
                let share = match (of(0)?, of(change.rows)?) {
                    (Some(original), Some(then)) => original / then,
                    _ => 1.0,
                };
                Some(place.area[3] * share)
            }
            _ => None,
        };
        result
            .edits
            .extend(updated(source, *node, change, image, total).with_context(|| what.clone())?);
        result.expected.push(Expected {
            what,
            id: drawing_id(*node).context("shape without an ID")?,
            shown: Some(Shown {
                place: change
                    .place
                    .and_then(|_| shapes.place(Object::There(*node))),
                set: change.set.clone(),
                asset: change.asset.map(str::to_owned),
                joins: None,
            }),
        });
    }
    for (object, operation) in &shapes.deleted {
        let Object::There(node) = object else {
            continue;
        };
        result.expected.push(Expected {
            what: format!("shape operation {operation}"),
            id: drawing_id(*node).context("shape without an ID")?,
            shown: None,
        });
        // One in a deleted group goes with it.
        if node
            .ancestors()
            .skip(1)
            .all(|n| !shapes.deleted.contains_key(&Object::There(n)))
        {
            result.edits.push((node.range(), String::new()));
        }
    }
    let prefix = crate::fonts::prefix_of(crate::fonts::qualified_name(source, tree)).to_owned();
    let mut added = String::new();
    for (index, shape) in shapes.added.iter().enumerate() {
        let object = Object::New(index);
        if shapes.deleted.contains_key(&object) {
            continue;
        }
        let place = shapes.place(object).context("new shape without a place")?;
        let mut shown = Shown {
            place: Some(place),
            set: shape.set.clone(),
            asset: None,
            joins: None,
        };
        added.push_str(&match &shape.kind {
            New::Shape { shape_type, text } => {
                result.texts.extend(
                    text.unwrap_or_default()
                        .split('\n')
                        .filter(|l| !l.is_empty())
                        .map(str::to_owned),
                );
                new_shape(&prefix, shape, &place, shape_type, text.unwrap_or_default())?
            }
            New::Picture { description, asset } => {
                shown.asset = Some((*asset).to_owned());
                new_picture(&prefix, shape, &place, *description, relationship(asset)?)
            }
            New::Connector {
                connector_type,
                ends,
            } => {
                let joined = ends.map(|(shape, site, _)| {
                    let id = match shape {
                        Object::There(node) => drawing_id(node),
                        Object::New(added) => Some(shapes.added[added].id),
                    };
                    (id, site)
                });
                shown.joins = Some(joined.map(|(id, _)| id));
                new_connector(&prefix, shape, &place, connector_type, joined)
            }
        });
        result.expected.push(Expected {
            what: format!("shape operation {}", shape.operation),
            id: shape.id,
            shown: Some(shown),
        });
    }
    if !added.is_empty() {
        let end = tree
            .children()
            .find(|n| n.has_tag_name((PRESENTATION, "extLst")))
            .map_or_else(
                || tree.range().start + source[tree.range()].rfind("</").unwrap_or(0),
                |n| n.range().start,
            );
        result.edits.push((end..end, added));
    }
    Ok(result)
}

/// The name of an added object as an attribute value.
fn name_xml(shape: &Added<'_, '_, '_>) -> String {
    crate::fonts::attribute_text(shape.set.name.as_deref().unwrap_or_default())
}

fn new_shape(
    prefix: &str,
    shape: &Added<'_, '_, '_>,
    place: &Place,
    shape_type: &str,
    text: &str,
) -> Result<String> {
    let id = shape.id;
    let mut spec = format!(
        "{}<a:prstGeom prst=\"{}\"><a:avLst/></a:prstGeom>",
        xfrm_xml("a:xfrm", place, ""),
        geometry(shape_type)
    );
    if let Some(fill) = &shape.set.fill {
        spec.push_str(&fill_xml(fill));
    } else if shape_type == "textbox" {
        spec.push_str("<a:noFill/>");
    }
    spec.push_str(&line_xml(&shape.set));
    // New shapes take PowerPoint's default shape style: accent fill,
    // darker outline and light text; a text box has none. Light text
    // goes with a dark fill only: without a fill or on a light one
    // the text takes the slide's text colour, so that it shows.
    let text_color = match shape.set.fill.as_deref() {
        _ if shape_type == "line" => "tx1",
        None => "lt1",
        Some(fill) if dark(fill) => "lt1",
        Some(_) => "tx1",
    };
    let style = if shape_type == "textbox" {
        String::new()
    } else {
        format!(
            "<{prefix}style><a:lnRef idx=\"{}\"><a:schemeClr val=\"accent1\"><a:shade val=\"50000\"/></a:schemeClr></a:lnRef><a:fillRef idx=\"{}\"><a:schemeClr val=\"accent1\"/></a:fillRef><a:effectRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"{}\"/></a:fontRef></{prefix}style>",
            if shape_type == "line" { 1 } else { 2 },
            if shape_type == "line" { 0 } else { 1 },
            text_color,
        )
    };
    let body = if shape_type == "line" {
        String::new()
    } else {
        let paragraphs: String = text
            .split('\n')
            .map(|line| {
                if line.is_empty() {
                    Ok("<a:p><a:endParaRPr lang=\"ja-JP\"/></a:p>".to_owned())
                } else {
                    Ok(format!(
                        "<a:p><a:r><a:rPr lang=\"ja-JP\"/><a:t>{}</a:t></a:r></a:p>",
                        xml_text(line)?
                    ))
                }
            })
            .collect::<Result<_>>()?;
        let anchor = if shape_type == "textbox" {
            ""
        } else {
            " anchor=\"ctr\""
        };
        format!(
            "<{prefix}txBody><a:bodyPr wrap=\"square\" rtlCol=\"0\"{anchor}/><a:lstStyle/>{paragraphs}</{prefix}txBody>"
        )
    };
    let text_box = if shape_type == "textbox" {
        " txBox=\"1\""
    } else {
        ""
    };
    Ok(format!(
        "<{prefix}sp><{prefix}nvSpPr><{prefix}cNvPr id=\"{id}\" name=\"{}\"/><{prefix}cNvSpPr{text_box}/><{prefix}nvPr/></{prefix}nvSpPr><{prefix}spPr>{spec}</{prefix}spPr>{style}{body}</{prefix}sp>",
        name_xml(shape)
    ))
}

fn new_picture(
    prefix: &str,
    shape: &Added<'_, '_, '_>,
    place: &Place,
    description: Option<&str>,
    relationship: &str,
) -> String {
    let id = shape.id;
    let description = description
        .map(|d| format!(" descr=\"{}\"", crate::fonts::attribute_text(d)))
        .unwrap_or_default();
    let fill = shape.set.fill.as_deref().map(fill_xml).unwrap_or_default();
    format!(
        "<{prefix}pic><{prefix}nvPicPr><{prefix}cNvPr id=\"{id}\" name=\"{}\"{description}/><{prefix}cNvPicPr><a:picLocks noChangeAspect=\"1\"/></{prefix}cNvPicPr><{prefix}nvPr/></{prefix}nvPicPr><{prefix}blipFill><a:blip r:embed=\"{relationship}\"/><a:stretch><a:fillRect/></a:stretch></{prefix}blipFill><{prefix}spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>{fill}{}</{prefix}spPr></{prefix}pic>",
        name_xml(shape),
        xfrm_xml("a:xfrm", place, ""),
        line_xml(&shape.set)
    )
}

fn new_connector(
    prefix: &str,
    shape: &Added<'_, '_, '_>,
    place: &Place,
    connector_type: &str,
    joined: [(Option<u64>, u32); 2],
) -> String {
    let id = shape.id;
    let preset = match connector_type {
        "elbow" => "bentConnector3",
        "curve" => "curvedConnector3",
        _ => "straightConnector1",
    };
    let [from, to] =
        joined.map(|(id, site)| format!("id=\"{}\" idx=\"{site}\"", id.unwrap_or_default()));
    format!(
        "<{prefix}cxnSp><{prefix}nvCxnSpPr><{prefix}cNvPr id=\"{id}\" name=\"{}\"/><{prefix}cNvCxnSpPr><a:stCxn {from}/><a:endCxn {to}/></{prefix}cNvCxnSpPr><{prefix}nvPr/></{prefix}nvCxnSpPr><{prefix}spPr>{}<a:prstGeom prst=\"{preset}\"><a:avLst/></a:prstGeom>{}</{prefix}spPr><{prefix}style><a:lnRef idx=\"1\"><a:schemeClr val=\"accent1\"/></a:lnRef><a:fillRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:fillRef><a:effectRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"tx1\"/></a:fontRef></{prefix}style></{prefix}cxnSp>",
        name_xml(shape),
        xfrm_xml("a:xfrm", place, ""),
        line_xml(&shape.set)
    )
}

/// The IDs of the relationships the slide `xml` names.
pub(super) fn named_relationships(xml: &Document<'_>) -> BTreeSet<String> {
    xml.descendants()
        .flat_map(|node| node.attributes())
        .filter(|a| a.namespace() == Some(REL))
        .map(|a| a.value().to_owned())
        .collect()
}

/// Takes the images each slide (its part) names no more from its
/// relationships (`unused`, by ID), and from the package those nothing names
/// any more: a picture replaced or deleted leaves its image nowhere.
pub(super) fn drop_unused_images(
    parts: &BTreeMap<String, Vec<u8>>,
    patched: &mut BTreeMap<String, Vec<u8>>,
    removed: &mut BTreeSet<String>,
    unused: &BTreeMap<String, BTreeSet<String>>,
) -> Result<()> {
    let relationships_of = |part: &str| {
        let (directory, file) = part.rsplit_once('/').unwrap_or(("", part));
        format!("{directory}/_rels/{file}.rels")
    };
    let mut images = BTreeSet::new();
    for (slide, unused) in unused.iter().filter(|(_, unused)| !unused.is_empty()) {
        let part = relationships_of(slide);
        let Some(bytes) = patched.get(&part).or_else(|| parts.get(&part)) else {
            continue;
        };
        let (text, encoding) = part_text(bytes)?;
        let xml = Document::parse(&text)?;
        let mut edits = vec![];
        for node in xml.root_element().children() {
            if node.attribute("Type").is_some_and(|kind| kind == IMAGE)
                && node.attribute("TargetMode") != Some("External")
                && node.attribute("Id").is_some_and(|id| unused.contains(id))
                && let Some(target) = node.attribute("Target")
            {
                edits.push((node.range(), String::new()));
                images.insert(crate::excel::relationship_target(slide, target)?);
            }
        }
        if edits.is_empty() {
            continue;
        }
        let written = splice(&text, edits, "relationships")?;
        let written = encode_part(&written, encoding);
        patched.insert(part, written);
    }
    if images.is_empty() {
        return Ok(());
    }
    // An image stays while a relationship names its file.
    let file = |part: &str| part.rsplit('/').next().unwrap_or(part).to_lowercase();
    let mut named = BTreeSet::new();
    let relationships = parts
        .iter()
        .filter(|(name, _)| !patched.contains_key(*name) && !removed.contains(*name))
        .chain(patched.iter())
        .filter(|(name, _)| name.ends_with(".rels"));
    for (_, bytes) in relationships {
        let (text, _) = part_text(bytes)?;
        let xml = Document::parse(&text)?;
        named.extend(
            xml.root_element()
                .children()
                .filter_map(|n| n.attribute("Target"))
                .map(file),
        );
    }
    images.retain(|image| !named.contains(&file(image)));
    // An image given and dropped by the operations is not in the original.
    images.retain(|image| {
        patched.remove(image);
        parts.contains_key(image)
    });
    let types = "[Content_Types].xml";
    if let Some(bytes) = patched.get(types).or_else(|| parts.get(types)) {
        let (text, encoding) = part_text(bytes)?;
        let xml = Document::parse(&text)?;
        let edits: Vec<Edit> = xml
            .root_element()
            .children()
            .filter(|n| {
                n.attribute("PartName")
                    .is_some_and(|part| images.contains(part.trim_start_matches('/')))
            })
            .map(|n| (n.range(), String::new()))
            .collect();
        if !edits.is_empty() {
            let written = encode_part(&splice(&text, edits, "content type")?, encoding);
            patched.insert(types.to_owned(), written);
        }
    }
    removed.extend(images);
    Ok(())
}

/// Reads the written presentation back and checks the shapes `expected` of
/// each slide (`order` names them as written).
pub(super) fn ensure_read_back(
    output: &Path,
    order: &[String],
    expected: &BTreeMap<String, Vec<Expected>>,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let written = Source::open(output)?;
    let written = written.sheets();
    let sheets: BTreeMap<&str, &Value> = written
        .iter()
        .filter_map(|sheet| Some((sheet["name"].as_str()?, sheet)))
        .collect();
    let positions: BTreeMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index + 1))
        .collect();
    let close =
        |value: &Value, expected: f64| value.as_f64().is_some_and(|v| (v - expected).abs() < 0.01);
    for (slide, expected) in expected {
        let position = positions
            .get(slide.as_str())
            .with_context(|| format!("{slide} is not in the written presentation"))?;
        let mut drawings: BTreeMap<u64, &Value> = BTreeMap::new();
        for drawing in sheets
            .get(format!("slide-{position}").as_str())
            .and_then(|sheet| sheet["drawings"].as_array())
            .into_iter()
            .flatten()
        {
            if let Some(id) = drawing["id"]
                .as_str()
                .and_then(|id| id.rsplit_once('#')?.1.parse().ok())
            {
                drawings.entry(id).or_insert(drawing);
            }
        }
        for object in expected {
            let fail = |what: &str| -> anyhow::Error {
                anyhow::anyhow!(
                    "{} does not read back: {what}; nothing is written",
                    object.what
                )
            };
            let drawing = drawings.get(&object.id);
            let Some(shown) = &object.shown else {
                ensure!(drawing.is_none(), fail("the shape is still there"));
                continue;
            };
            let drawing = drawing.ok_or_else(|| fail("the shape is missing"))?;
            if let Some(place) = &shown.place {
                let anchor = &drawing["anchor"];
                let [left, top, width, height] = place.area.map(|v| v / EMU_PER_POINT);
                let turned = anchor["rotation"].as_f64().is_some_and(|rotation| {
                    let apart = (rotation - place.rotation).rem_euclid(360.0);
                    apart < 0.01 || apart > 359.99
                });
                ensure!(
                    close(&anchor["left"], left)
                        && close(&anchor["top"], top)
                        && close(&anchor["width"], width)
                        && close(&anchor["height"], height)
                        && turned,
                    fail(&format!("its place is {anchor}"))
                );
            }
            if let Some(fill) = &shown.set.fill {
                ensure!(
                    drawing["fill"] == fill.as_str(),
                    fail(&format!("its fill is {}", drawing["fill"]))
                );
            }
            let line = &drawing["line"];
            ensure!(
                shown
                    .set
                    .line
                    .as_ref()
                    .is_none_or(|color| line["color"] == color.as_str())
                    && shown
                        .set
                        .line_weight
                        .is_none_or(|weight| close(&line["width"], weight)),
                fail(&format!("its line is {line}"))
            );
            if let Some(name) = &shown.set.name {
                ensure!(drawing["name"] == name.as_str(), fail("its name differs"));
            }
            if let Some(joins) = &shown.joins {
                let targets: Vec<Option<u64>> = drawing["connections"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| c["target"].as_str()?.rsplit_once('#')?.1.parse().ok())
                    .collect();
                ensure!(targets == joins, fail("it joins other shapes"));
            }
            if let Some(asset) = &shown.asset {
                let bytes = assets.get(asset).context("picture asset missing")?;
                ensure!(
                    drawing["image"]["sha256"] == hash(bytes).as_str(),
                    fail("its image differs from the asset")
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::dark;

    #[test]
    fn light_text_goes_on_dark_fills_only() {
        for (fill, expected) in [
            ("1F4E79", true),
            ("FF0000", true),
            ("4472C4", true),
            ("FFFFFF", false),
            ("FFFF00", false),
            ("D9D9D9", false),
            ("none", false),
        ] {
            assert_eq!(dark(fill), expected, "{fill}");
        }
    }
}
