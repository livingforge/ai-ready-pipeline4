//! The shapes, pictures, connectors, groups and graphic frames of a slide as
//! the drawings of its extraction sheet, like those of an Excel sheet: an ID
//! (`<slide part>#<cNvPr id>`), where it is on the slide in points, its
//! geometry, fill, line, text and font, and the image or chart it shows.
use super::slide_fonts::SlideFonts;
use super::*;
use crate::fonts::{Color, ColorContext};
use std::cell::OnceCell;

const EMU_PER_POINT: f64 = 12_700.0;
const CHART: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

/// Whether `node` is a drawing object of a shape tree.
pub(super) fn object(node: Node<'_, '_>) -> bool {
    node.tag_name().namespace() == Some(PRESENTATION)
        && matches!(
            node.tag_name().name(),
            "sp" | "pic" | "cxnSp" | "grpSp" | "graphicFrame"
        )
}

/// Whether `node` is in an `mc:AlternateContent` branch after one holding a
/// drawing object. A reader shows the first branch it reads, and PowerPoint
/// writes the object again in the fallback for older readers.
fn in_later_branch(node: Node<'_, '_>) -> bool {
    node.ancestors().any(|branch| {
        alternate_branch(branch)
            && branch
                .prev_siblings()
                .skip(1)
                .any(|earlier| alternate_branch(earlier) && earlier.descendants().any(object))
    })
}

/// The drawing objects of the shape tree `tree` a reader shows, in order.
pub(super) fn objects_of<'a, 'input>(
    tree: Node<'a, 'input>,
) -> impl Iterator<Item = Node<'a, 'input>> {
    tree.descendants()
        .filter(|n| object(*n) && !hidden_copy(*n, "pptx") && !in_later_branch(*n))
}

/// The non-visual properties (`p:cNvPr`) of an object.
pub(super) fn properties<'a, 'input>(node: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|n| n.tag_name().name().starts_with("nv"))?
        .children()
        .find(|n| n.has_tag_name((PRESENTATION, "cNvPr")))
}

/// The transform (`a:xfrm` / `p:xfrm`) of an object.
fn transform<'a, 'input>(node: Node<'a, 'input>) -> Option<Node<'a, 'input>> {
    let shape = node.children().find(|n| {
        n.has_tag_name((PRESENTATION, "spPr")) || n.has_tag_name((PRESENTATION, "grpSpPr"))
    });
    shape
        .and_then(|s| s.children().find(|n| n.has_tag_name((DRAWING, "xfrm"))))
        .or_else(|| {
            node.children()
                .find(|n| n.has_tag_name((PRESENTATION, "xfrm")))
        })
}

fn pair(node: Option<Node<'_, '_>>, x: &str, y: &str) -> Option<(f64, f64)> {
    let node = node?;
    Some((
        node.attribute(x)?.parse().ok()?,
        node.attribute(y)?.parse().ok()?,
    ))
}

/// Where an object is: its box in EMU as it is before its turn, its turn in
/// degrees clockwise about the middle of the box, and whether it is flipped
/// across and down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Place {
    pub area: [f64; 4],
    pub rotation: f64,
    pub flips: [bool; 2],
}

impl Place {
    /// The place the transform of `node` gives it, in the coordinates of the
    /// group holding it. None for a placeholder placed by its layout.
    pub fn read(node: Node<'_, '_>) -> Option<Self> {
        let xfrm = transform(node)?;
        let child = |name: &str| xfrm.children().find(|n| n.has_tag_name((DRAWING, name)));
        let (x, y) = pair(child("off"), "x", "y")?;
        let (w, h) = pair(child("ext"), "cx", "cy")?;
        Some(Self {
            area: [x, y, w, h],
            ..Self::turn(node)
        })
    }

    /// The turn and flips the transform of `node` gives it, with an empty box.
    pub fn turn(node: Node<'_, '_>) -> Self {
        let xfrm = transform(node);
        let attribute = |name: &str| xfrm.and_then(|x| x.attribute(name));
        Self {
            area: [0.0; 4],
            rotation: attribute("rot")
                .and_then(|r| r.parse::<f64>().ok())
                .map_or(0.0, |r| r / 60_000.0),
            flips: ["flipH", "flipV"]
                .map(|name| attribute(name).is_some_and(|v| matches!(v, "1" | "true"))),
        }
    }

    fn center(&self) -> (f64, f64) {
        let [x, y, w, h] = self.area;
        (x + w / 2.0, y + h / 2.0)
    }

    /// The point `at` of the object, counted from its middle in halves of its
    /// box (-1 to 1), as its flips and its turn place it.
    pub fn point(&self, at: (f64, f64)) -> (f64, f64) {
        let sign = |flip: bool| if flip { -1.0 } else { 1.0 };
        let (cx, cy) = self.center();
        let (dx, dy) = turned(
            (
                at.0 * sign(self.flips[0]) * self.area[2] / 2.0,
                at.1 * sign(self.flips[1]) * self.area[3] / 2.0,
            ),
            self.rotation,
        );
        (cx + dx, cy + dy)
    }

    /// The point of the object at `point`: the reverse of [`Place::point`].
    pub fn at(&self, point: (f64, f64)) -> (f64, f64) {
        let (cx, cy) = self.center();
        let (dx, dy) = turned((point.0 - cx, point.1 - cy), -self.rotation);
        let part = |d: f64, size: f64, flip: bool| {
            let part = if size == 0.0 { 0.0 } else { d * 2.0 / size };
            if flip { -part } else { part }
        };
        (
            part(dx, self.area[2], self.flips[0]),
            part(dy, self.area[3], self.flips[1]),
        )
    }

    /// The line of this place's turn from `start` to `end`: its box and flips.
    pub fn between(&self, start: (f64, f64), end: (f64, f64)) -> Self {
        let (dx, dy) = turned((end.0 - start.0, end.1 - start.1), -self.rotation);
        let (w, h) = (dx.abs(), dy.abs());
        // A line along an axis keeps the flip it has across it.
        let flip = |d: f64, old: bool| if d.abs() < 0.5 { old } else { d < 0.0 };
        Self {
            area: [
                (start.0 + end.0 - w) / 2.0,
                (start.1 + end.1 - h) / 2.0,
                w,
                h,
            ],
            rotation: self.rotation,
            flips: [flip(dx, self.flips[0]), flip(dy, self.flips[1])],
        }
    }
}

/// The vector `(x, y)` turned by `degrees` clockwise on the slide.
fn turned((x, y): (f64, f64), degrees: f64) -> (f64, f64) {
    if degrees == 0.0 {
        return (x, y);
    }
    let (sin, cos) = degrees.to_radians().sin_cos();
    (x * cos - y * sin, x * sin + y * cos)
}

/// A group: its place, and the box its members are laid out in
/// (`a:chOff`, `a:chExt`), which its own box shows scaled, flipped and turned.
pub(super) struct Frame {
    place: Place,
    members: [f64; 4],
}

impl Frame {
    /// The frame of the group `node` at `place`. None for a group that does
    /// not map its members.
    pub fn of(node: Node<'_, '_>, place: Option<Place>) -> Option<Self> {
        let xfrm = transform(node)?;
        let child = |name: &str| xfrm.children().find(|n| n.has_tag_name((DRAWING, name)));
        let (x, y) = pair(child("chOff"), "x", "y")?;
        let (w, h) = pair(child("chExt"), "cx", "cy")?;
        Some(Self {
            place: place?,
            members: [x, y, w, h],
        })
    }

    fn scales(&self) -> [f64; 2] {
        [2, 3].map(|i| {
            if self.members[i] == 0.0 {
                1.0
            } else {
                self.place.area[i] / self.members[i]
            }
        })
    }

    fn plain(&self) -> bool {
        self.place.rotation == 0.0 && self.place.flips == [false; 2]
    }

    /// The turn of a member turned by `rotation`, or back again: a group
    /// flipped one way turns its members the other way round.
    fn mirrored(&self, rotation: f64) -> f64 {
        if self.place.flips[0] == self.place.flips[1] {
            rotation
        } else {
            -rotation
        }
    }

    /// Where a member at `place` is in the coordinates the group is in.
    pub fn outside(&self, place: Place) -> Place {
        let [sx, sy] = self.scales();
        let [x, y, w, h] = place.area;
        let scaled = Place {
            area: [
                self.place.area[0] + (x - self.members[0]) * sx,
                self.place.area[1] + (y - self.members[1]) * sy,
                w * sx,
                h * sy,
            ],
            ..place
        };
        if self.plain() {
            return scaled;
        }
        let ((cx, cy), (gx, gy)) = (scaled.center(), self.place.center());
        let sign = |flip: bool| if flip { -1.0 } else { 1.0 };
        let (dx, dy) = turned(
            (
                (cx - gx) * sign(self.place.flips[0]),
                (cy - gy) * sign(self.place.flips[1]),
            ),
            self.place.rotation,
        );
        let [_, _, w, h] = scaled.area;
        Place {
            area: [gx + dx - w / 2.0, gy + dy - h / 2.0, w, h],
            rotation: (self.place.rotation + self.mirrored(place.rotation)).rem_euclid(360.0),
            flips: [0, 1].map(|i| place.flips[i] != self.place.flips[i]),
        }
    }

    /// Where an object at `place`, in the coordinates the group is in, is as
    /// a member of it: the reverse of [`Frame::outside`].
    pub fn inside(&self, place: Place) -> Place {
        let mut own = place;
        if !self.plain() {
            let ((cx, cy), (gx, gy)) = (place.center(), self.place.center());
            let (dx, dy) = turned((cx - gx, cy - gy), -self.place.rotation);
            let sign = |flip: bool| if flip { -1.0 } else { 1.0 };
            let [_, _, w, h] = place.area;
            own = Place {
                area: [
                    gx + dx * sign(self.place.flips[0]) - w / 2.0,
                    gy + dy * sign(self.place.flips[1]) - h / 2.0,
                    w,
                    h,
                ],
                rotation: self
                    .mirrored(place.rotation - self.place.rotation)
                    .rem_euclid(360.0),
                flips: [0, 1].map(|i| place.flips[i] != self.place.flips[i]),
            };
        }
        let [sx, sy] = self.scales();
        let [x, y, w, h] = own.area;
        Place {
            area: [
                self.members[0] + (x - self.place.area[0]) / sx,
                self.members[1] + (y - self.place.area[1]) / sy,
                w / sx,
                h / sy,
            ],
            ..own
        }
    }
}

/// The groups holding `node`, the nearest first.
pub(super) fn groups_of<'a, 'input>(
    node: Node<'a, 'input>,
) -> impl Iterator<Item = Node<'a, 'input>> {
    node.ancestors()
        .skip(1)
        .filter(|n| n.has_tag_name((PRESENTATION, "grpSp")))
}

/// Where an object is on the slide, mapped out of the groups that hold it.
pub(super) fn slide_place(node: Node<'_, '_>) -> Option<Place> {
    let place = Place::read(node)?;
    Some(
        groups_of(node)
            .filter_map(|group| Frame::of(group, Place::read(group)))
            .fold(place, |place, frame| frame.outside(place)),
    )
}

fn points(emu: f64) -> Value {
    crate::fonts::size_value(emu / EMU_PER_POINT)
}

fn attributes(node: Node<'_, '_>) -> Value {
    Value::Object(
        node.attributes()
            .map(|a| (a.name().to_owned(), json!(a.value())))
            .collect(),
    )
}

/// A fill (`a:noFill`, `a:solidFill`) among `node`'s children: `none`, a
/// colour, or None for other fills (gradients, pictures, patterns).
fn fill_of(node: Node<'_, '_>, context: &ColorContext<'_>) -> Option<Value> {
    for child in node.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "noFill" => return Some(json!("none")),
            "solidFill" => {
                return Some(
                    child
                        .children()
                        .find(Node::is_element)
                        .and_then(|c| crate::fonts::drawing_color(c, context))
                        .map_or(Value::Null, |color| match color {
                            Color::Rgb { rgb, .. } => json!(rgb),
                            Color::Auto => Value::Null,
                        }),
                );
            }
            "gradFill" | "blipFill" | "pattFill" | "grpFill" => return Some(Value::Null),
            _ => {}
        }
    }
    None
}

/// The colour a shape style reference (`a:fillRef`, `a:lnRef`) gives, or
/// `none` for index 0.
fn style_color(style: Option<Node<'_, '_>>, name: &str, context: &ColorContext<'_>) -> Value {
    let Some(reference) =
        style.and_then(|s| s.children().find(|n| n.has_tag_name((DRAWING, name))))
    else {
        return Value::Null;
    };
    if reference.attribute("idx") == Some("0") {
        return json!("none");
    }
    reference
        .children()
        .find(Node::is_element)
        .and_then(|c| crate::fonts::drawing_color(c, context))
        .map_or(Value::Null, |color| match color {
            Color::Rgb { rgb, .. } => json!(rgb),
            Color::Auto => Value::Null,
        })
}

/// The drawings of slide `part` (`xml`), with `images` (by part) giving the
/// bytes of the pictures they show and `fonts` the fonts of their text.
pub(super) fn drawings(
    parts: &BTreeMap<String, Vec<u8>>,
    images: &BTreeMap<String, Vec<u8>>,
    part: &str,
    xml: &Document<'_>,
    fonts: &SlideFonts,
) -> Result<Vec<Value>> {
    let context = fonts.color_context();
    let mut objects = vec![];
    // The slide's relationships, read when a picture or chart first names one.
    let rels_text = OnceCell::new();
    let rels_xml = OnceCell::new();
    let relationships = OnceCell::new();
    let relation_target = |id: &str| -> Result<String> {
        let by_id = match relationships.get() {
            Some(by_id) => by_id,
            None => {
                let text = match rels_text.get() {
                    Some(text) => text,
                    None => {
                        let (directory, filename) = part.rsplit_once('/').unwrap_or(("", part));
                        let text = xml_part(parts, &format!("{directory}/_rels/{filename}.rels"))?;
                        rels_text.get_or_init(|| text)
                    }
                };
                let xml = match rels_xml.get() {
                    Some(xml) => xml,
                    None => {
                        let xml = Document::parse(text)?;
                        rels_xml.get_or_init(|| xml)
                    }
                };
                relationships.get_or_init(|| relationships_by_id(xml))
            }
        };
        relation_target_with(parts, images, part, by_id, id)
    };
    let Some(tree) = xml
        .descendants()
        .find(|n| n.has_tag_name((PRESENTATION, "spTree")))
    else {
        return Ok(objects);
    };
    for node in objects_of(tree) {
        let property = properties(node);
        let raw_id = property.and_then(|p| p.attribute("id")).unwrap_or("0");
        let kind = match node.tag_name().name() {
            "sp" => "shape",
            "pic" => "picture",
            "cxnSp" => "connector",
            "grpSp" => "group",
            _ => "graphic",
        };
        let group = node
            .ancestors()
            .skip(1)
            .find(|n| n.has_tag_name((PRESENTATION, "grpSp")) && *n != tree)
            .and_then(properties)
            .and_then(|p| p.attribute("id"))
            .map(|id| format!("{part}#{id}"));
        let xfrm = transform(node);
        let anchor = match slide_place(node) {
            Some(place) => {
                let [left, top, width, height] = place.area.map(points);
                let mut anchor = json!({"kind":"slide","left":left,"top":top,"width":width,"height":height,
                    "rotation":crate::fonts::size_value(place.rotation)});
                // The transform holds the object's own flips; the groups
                // holding it may flip it once more.
                let own = Place::turn(node).flips;
                let flip: String = [("h", 0), ("v", 1)]
                    .iter()
                    .filter(|(_, i)| place.flips[*i] != own[*i])
                    .map(|(letter, _)| *letter)
                    .collect();
                if !flip.is_empty() {
                    anchor["group_flip"] = json!(flip);
                }
                anchor
            }
            // A placeholder without a transform sits where its layout puts it.
            None => {
                json!({"kind":"slide","left":null,"top":null,"width":null,"height":null,
                    "rotation":crate::fonts::size_value(Place::turn(node).rotation)})
            }
        };
        let transform = xfrm.map(|n| {
            let mut v = attributes(n);
            for child in n.children().filter(Node::is_element) {
                v[child.tag_name().name()] = attributes(child);
            }
            v
        });
        let shape_properties = node
            .children()
            .find(|n| n.has_tag_name((PRESENTATION, "spPr")));
        let style = node
            .children()
            .find(|n| n.has_tag_name((PRESENTATION, "style")));
        let body = node
            .children()
            .find(|n| n.has_tag_name((PRESENTATION, "txBody")));
        let text = body
            .map(|body| {
                body.children()
                    .filter(|n| n.has_tag_name((DRAWING, "p")))
                    .map(|p| {
                        p.descendants()
                            .filter_map(|n| {
                                if n.has_tag_name((DRAWING, "t")) {
                                    n.text()
                                } else if n.has_tag_name((DRAWING, "br")) {
                                    Some("\n")
                                } else {
                                    None
                                }
                            })
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let mut connections = vec![];
        if kind == "connector" {
            for c in node.descendants().filter(|n| {
                n.tag_name().namespace() == Some(DRAWING)
                    && matches!(n.tag_name().name(), "stCxn" | "endCxn")
            }) {
                connections.push(json!({"end":c.tag_name().name(),"target":c.attribute("id").map(|v|format!("{part}#{v}")),"site":c.attribute("idx"),"basis":"explicit"}));
            }
        }
        let mut image = Value::Null;
        let mut linked_image = Value::Null;
        // The picture a picture shows, or a shape or table fills itself with:
        // its own, not those of the objects of a group. A picture whose image
        // the package does not hold (missing, or outside it) shows none.
        if kind != "group"
            && let Some(blip) = node.descendants().find(|n| {
                n.has_tag_name((DRAWING, "blip"))
                    && n.ancestors().skip(1).find(|a| object(*a)) == Some(node)
            })
        {
            if let Some(media) = blip_embed(blip).and_then(|id| relation_target(id).ok())
                && let Some(bytes) = images.get(&media).or_else(|| parts.get(&media))
            {
                image = json!({"part":media,"sha256":hash(bytes)});
            }
            linked_image = json!(blip.attribute((REL, "link")));
        }
        let chart_part = node
            .descendants()
            .find(|n| n.has_tag_name((CHART, "chart")))
            .and_then(|n| n.attribute((REL, "id")))
            .map(&relation_target)
            .transpose()?;
        // A SmartArt graphic keeps its text in a data part, a chart its
        // titles in the chart: the text the object shows.
        let diagram = node
            .descendants()
            .find(|n| n.tag_name().name() == "relIds")
            .and_then(|n| n.attribute((REL, "dm")))
            .and_then(|id| relation_target(id).ok());
        let text = match (&diagram, &chart_part) {
            (Some(data), _) => super::diagram_text(parts, data),
            (None, Some(chart)) => super::chart_titles(parts, chart),
            (None, None) => text,
        };
        let placeholder = node
            .children()
            .find(|n| n.tag_name().name().starts_with("nv"))
            .and_then(|n| n.children().find(|n| n.has_tag_name((PRESENTATION, "nvPr"))))
            .and_then(|n| n.children().find(|n| n.has_tag_name((PRESENTATION, "ph"))))
            .map(|ph| json!({"type":ph.attribute("type").unwrap_or("obj"),"index":ph.attribute("idx")}));
        let mut object = json!({"id":format!("{part}#{raw_id}"),"part":part,"kind":kind,
            "macro":null,"control":null,
            "name":property.and_then(|n|n.attribute("name")).unwrap_or(""),"description":property.and_then(|n|n.attribute("descr")).unwrap_or(""),
            "text":text,"anchor":anchor,"group":group,"transform":transform,
            "geometry":shape_properties.and_then(|n|n.children().find(|n|n.has_tag_name((DRAWING,"prstGeom")))).and_then(|n|n.attribute("prst")),
            "connections":connections,"image":image,"linked_image":linked_image});
        if let Some(chart_part) = chart_part {
            object["chart_part"] = json!(chart_part);
        }
        if let Some(placeholder) = placeholder {
            object["placeholder"] = placeholder;
        }
        if matches!(kind, "shape" | "connector" | "picture") {
            let line = shape_properties
                .and_then(|p| p.children().find(|n| n.has_tag_name((DRAWING, "ln"))));
            object["fill"] = shape_properties
                .and_then(|p| fill_of(p, &context))
                .unwrap_or_else(|| style_color(style, "fillRef", &context));
            object["line"] = json!({
                "color": line
                    .and_then(|l| fill_of(l, &context))
                    .unwrap_or_else(|| style_color(style, "lnRef", &context)),
                "width": line
                    .and_then(|l| l.attribute("w"))
                    .and_then(|w| w.parse::<f64>().ok())
                    .map_or(Value::Null, points),
            });
            if let Some(line) = line {
                for (key, mark) in crate::excel::line_marks(line) {
                    object[key] = mark;
                }
            }
        }
        if kind == "shape" && !text.is_empty() {
            // A shape's text records no bold.
            let runs: Vec<_> = body
                .into_iter()
                .flat_map(crate::fonts::body_runs)
                .map(|(run, chars)| (run, false, chars))
                .collect();
            let (font, emphasis) = fonts.runs_font(&runs, None, None);
            object["font"] = font;
            if let Some(style) = emphasis.style() {
                object["style"] = style;
            }
        }
        objects.push(object);
    }
    Ok(objects)
}

/// The relationships of a relationships part by ID, the first of each.
fn relationships_by_id<'a, 'input>(
    xml: &'a Document<'input>,
) -> BTreeMap<&'a str, Node<'a, 'input>> {
    let mut by_id = BTreeMap::new();
    for rel in xml
        .descendants()
        .filter(|n| n.has_tag_name((PACKAGE_REL, "Relationship")))
    {
        if let Some(id) = rel.attribute("Id") {
            by_id.entry(id).or_insert(rel);
        }
    }
    by_id
}

/// The part the internal relationship `id` of `part` (`relationships`) names,
/// which may be a media part read apart from the XML parts (`images`).
fn relation_target_with(
    parts: &BTreeMap<String, Vec<u8>>,
    images: &BTreeMap<String, Vec<u8>>,
    part: &str,
    relationships: &BTreeMap<&str, Node<'_, '_>>,
    id: &str,
) -> Result<String> {
    let rel = *relationships
        .get(id)
        .context("missing Office relationship")?;
    ensure!(
        rel.attribute("TargetMode") != Some("External"),
        "external document part is not supported"
    );
    let target = rel
        .attribute("Target")
        .context("relationship target missing")?;
    resolve_target(part, target, |name| {
        parts.contains_key(name) || images.contains_key(name)
    })
}

/// The images a part shows, by part, and the parts its relationships name,
/// with the type of each.
type ShownImages = (Vec<String>, Vec<(String, String)>);

/// The images `part` shows, by part: those of its background, and with
/// `objects` those of its objects too, leaving out the branches of
/// `mc:AlternateContent` a reader does not show; and the parts its
/// relationships of each type name.
fn shown_images(
    parts: &BTreeMap<String, Vec<u8>>,
    media: &BTreeMap<String, Vec<u8>>,
    part: &str,
    objects: bool,
) -> ShownImages {
    let read = || -> Option<ShownImages> {
        let text = xml_part(parts, part).ok()?;
        let xml = Document::parse(&text).ok()?;
        let (directory, filename) = part.rsplit_once('/').unwrap_or(("", part));
        let rels_text = xml_part(parts, &format!("{directory}/_rels/{filename}.rels")).ok()?;
        let rels = Document::parse(&rels_text).ok()?;
        let by_id = relationships_by_id(&rels);
        let target = |id: &str| relation_target_with(parts, media, part, &by_id, id).ok();
        let images = xml
            .descendants()
            .filter(|n| {
                n.has_tag_name((DRAWING, "blip"))
                    && !in_later_branch(*n)
                    && !hidden_copy(*n, "pptx")
                    && (objects || n.ancestors().any(|a| a.has_tag_name((PRESENTATION, "bg"))))
            })
            .filter_map(|blip| target(blip_embed(blip)?))
            .collect();
        let related = by_id
            .iter()
            .filter_map(|(id, rel)| Some((rel.attribute("Type")?.to_owned(), target(id)?)))
            .collect();
        Some((images, related))
    };
    read().unwrap_or_default()
}

/// The images a presentation shows around the objects of its slides: the
/// background of each slide, the pictures and backgrounds of the layouts and
/// masters its slides use, and the pictures of their notes pages; by part,
/// each once, in the order the slides first show them.
pub(super) fn surrounding_images(
    parts: &BTreeMap<String, Vec<u8>>,
    media: &BTreeMap<String, Vec<u8>>,
    slides: &[String],
) -> Vec<String> {
    let mut found = vec![];
    let mut read = BTreeSet::new();
    let related = |relations: &[(String, String)], kind: &str| {
        relations
            .iter()
            .find(|(relation, _)| relation.ends_with(kind))
            .map(|(_, part)| part.clone())
    };
    for slide in slides {
        let (images, relations) = shown_images(parts, media, slide, false);
        found.extend(images);
        if let Some(layout) = related(&relations, "/slideLayout")
            && read.insert(layout.clone())
        {
            let (images, relations) = shown_images(parts, media, &layout, true);
            found.extend(images);
            if let Some(master) = related(&relations, "/slideMaster")
                && read.insert(master.clone())
            {
                found.extend(shown_images(parts, media, &master, true).0);
            }
        }
        if let Some(notes) = related(&relations, "/notesSlide") {
            found.extend(shown_images(parts, media, &notes, true).0);
        }
    }
    let mut seen = BTreeSet::new();
    found.retain(|part| seen.insert(part.clone()));
    found
}

/// The media parts of a presentation (`ppt/media/`), which the XML parts leave out.
pub(super) fn media(raw: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut archive = super::office_archive(raw)?;
    let mut media = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.into_owned();
        if !name.starts_with("ppt/media/") || entry.is_dir() {
            continue;
        }
        ensure!(
            entry.size() <= super::MAX_PART_BYTES,
            "PowerPoint image exceeds size budget"
        );
        let bytes = super::read_entry(&mut entry)?;
        media.insert(name, bytes);
    }
    Ok(media)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_scales_flips_and_turns_its_members_and_back() {
        let frame = Frame {
            place: Place {
                area: [100.0, 100.0, 200.0, 100.0],
                rotation: 90.0,
                flips: [true, false],
            },
            members: [0.0, 0.0, 100.0, 50.0],
        };
        // The member at the group's top left is at its top right when
        // flipped, and at the bottom right when then turned.
        let member = Place {
            area: [0.0, 0.0, 20.0, 10.0],
            rotation: 30.0,
            flips: [false, true],
        };
        let shown = frame.outside(member);
        assert_eq!(shown.rotation, 60.0);
        assert_eq!(shown.flips, [true, true]);
        for (value, expected) in shown.area.iter().zip([220.0, 220.0, 40.0, 20.0]) {
            assert!((value - expected).abs() < 1e-9, "{shown:?}");
        }
        let back = frame.inside(shown);
        assert_eq!((back.rotation, back.flips), (30.0, [false, true]));
        for (value, expected) in back.area.iter().zip(member.area) {
            assert!((value - expected).abs() < 1e-9, "{back:?}");
        }
        let point = shown.point((0.4, -1.0));
        let at = shown.at(point);
        assert!((at.0 - 0.4).abs() < 1e-9 && (at.1 + 1.0).abs() < 1e-9);
        // A line of the same turn between its corners is the shape's box.
        let line = shown.between(shown.point((-1.0, -1.0)), shown.point((1.0, 1.0)));
        assert_eq!(line.flips, shown.flips);
        for (value, expected) in line.area.iter().zip(shown.area) {
            assert!((value - expected).abs() < 1e-9, "{line:?}");
        }
    }
}
