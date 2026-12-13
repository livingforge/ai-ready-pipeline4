//! Pictures of the original showing another image (`replace_image`) and
//! pictures taken away (`delete_drawing`), written into the workbook the
//! other edits wrote. A picture keeps its place, size, crop and rotation and
//! shows the new image in them; one the row and column operations deleted
//! with its cells is gone already and is left so. The images no picture
//! shows any more leave the package with the relationships naming them.
use super::*;

const IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
const SVG: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// Writes `operations` into the workbook at `path` with the images `assets`
/// holds, and returns the parts they change.
pub(super) fn apply_picture_operations(
    path: &Path,
    operations: &[PictureOperation],
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<String>> {
    if operations.is_empty() {
        return Ok(vec![]);
    }
    let written = Workbook::open(path)?;
    let mut patched: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for operation in operations {
        let (part, number) = operation
            .drawing
            .rsplit_once('#')
            .context("drawing ID without its part")?;
        let Some(current) = patched.get(part).or_else(|| written.parts.get(part)) else {
            // The sheet holding the drawing was deleted.
            continue;
        };
        let text = std::str::from_utf8(current)?.to_owned();
        let changed = match &operation.asset {
            None => without_object(&text, number)?,
            Some(asset) => {
                if !shows_picture(&text, number, &operation.drawing)? {
                    continue;
                }
                let bytes = assets
                    .get(asset)
                    .with_context(|| format!("image asset missing: {asset}"))?;
                validate_image_asset(asset, bytes)?;
                let media = next_media_name(
                    |name| patched.get(name).or_else(|| written.parts.get(name)),
                    asset,
                    bytes,
                )?;
                if !patched.contains_key(&media) && !written.parts.contains_key(&media) {
                    patched.insert(media.clone(), bytes.clone());
                }
                let mut relationships = DrawingRelationships::read(&written.parts, &patched, part)?;
                let relationship = relationships.add(part, &media)?;
                relationships.write(&mut patched)?;
                Some(with_image(&text, number, &relationship)?)
            }
        };
        if let Some(changed) = changed {
            patched.insert(part.to_owned(), changed.into_bytes());
        }
    }
    let mut removed = BTreeSet::new();
    let drawings: Vec<String> = operations
        .iter()
        .filter_map(|operation| operation.drawing.rsplit_once('#'))
        .map(|(part, _)| part.to_owned())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    for part in &drawings {
        drop_unused_images(&written.parts, &mut patched, &mut removed, part)?;
    }
    patched.retain(|part, bytes| written.parts.get(part) != Some(bytes));
    if patched.is_empty() && removed.is_empty() {
        return Ok(vec![]);
    }
    if patched.keys().any(|part| part.starts_with("xl/media/")) {
        let types = written
            .parts
            .get("[Content_Types].xml")
            .context("content types part missing")?;
        let types = patched
            .get("[Content_Types].xml")
            .map_or(types.as_slice(), Vec::as_slice);
        let types = ensure_content_type(std::str::from_utf8(types)?, "png", "image/png", None)?;
        patched.insert("[Content_Types].xml".into(), types.into_bytes());
    }
    let staged = path.with_extension(format!(
        "pictures.{}",
        path.extension()
            .context("workbook without an extension")?
            .to_string_lossy()
    ));
    write_archive_without(&written.raw, &staged, &patched, &removed)?;
    Workbook::open(&staged)?;
    fs::rename(&staged, path)?;
    Ok(patched.into_keys().chain(removed).collect())
}

/// The object of `doc` whose `cNvPr` id is `number`, with the anchor
/// holding it and whether a group holds it.
fn object<'a>(doc: &'a Document<'a>, number: &str) -> Option<(Node<'a, 'a>, Node<'a, 'a>, bool)> {
    let properties = doc
        .descendants()
        .find(|n| n.has_tag_name((XDR, "cNvPr")) && n.attribute("id") == Some(number))?;
    let object = properties.parent_element()?.parent_element()?;
    let anchor = object.ancestors().find(|n| {
        n.has_tag_name((XDR, "twoCellAnchor"))
            || n.has_tag_name((XDR, "oneCellAnchor"))
            || n.has_tag_name((XDR, "absoluteAnchor"))
    })?;
    let grouped = object
        .ancestors()
        .skip(1)
        .take_while(|n| *n != anchor)
        .any(|n| n.has_tag_name((XDR, "grpSp")));
    Some((object, anchor, grouped))
}

/// The drawing `text` without the object `number`: its anchor, or the
/// object alone when a group holds it. None when the drawing has no such
/// object.
fn without_object(text: &str, number: &str) -> Result<Option<String>> {
    let doc = xml(text.as_bytes())?;
    let Some((object, anchor, grouped)) = object(&doc, number) else {
        return Ok(None);
    };
    let range = if grouped {
        object.range()
    } else {
        anchor.range()
    };
    splice(text, vec![(range, String::new())], "drawing").map(Some)
}

/// Whether the drawing `text` holds the object `number`, a picture.
fn shows_picture(text: &str, number: &str, id: &str) -> Result<bool> {
    let doc = xml(text.as_bytes())?;
    let Some((object, _, _)) = object(&doc, number) else {
        return Ok(false);
    };
    ensure!(
        object.has_tag_name((XDR, "pic")),
        "drawing {id} is not a picture"
    );
    Ok(true)
}

/// The drawing `text` with the picture `number` showing the image of the
/// relationship `relationship`. A vector image shown in place of the
/// picture's own goes, as it would show still.
fn with_image(text: &str, number: &str, relationship: &str) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    let (picture, _, _) = object(&doc, number).context("picture missing")?;
    let blip = picture
        .descendants()
        .find(|n| n.has_tag_name((DRAWING, "blip")))
        .context("picture without an image")?;
    let of = |name: &str| {
        blip.attributes()
            .find(|a| a.namespace() == Some(REL) && a.name() == name)
    };
    ensure!(
        of("link").is_none(),
        "the picture shows a linked file; replace it in Excel"
    );
    let embed = of("embed").context("picture without an embedded image")?;
    let name = text[embed.range()]
        .split('=')
        .next()
        .unwrap_or("r:embed")
        .trim()
        .to_owned();
    let mut edits = vec![(
        embed.range(),
        format!("{name}=\"{}\"", xml_attr(relationship)),
    )];
    for vector in blip
        .descendants()
        .filter(|n| n.has_tag_name((SVG, "svgBlip")))
    {
        let extension = vector.parent_element().context("vector image extension")?;
        edits.push((extension.range(), String::new()));
    }
    splice(text, edits, "picture")
}

/// The relationship IDs the drawing `text` names.
fn named_relationships(text: &str) -> Result<BTreeSet<String>> {
    let doc = xml(text.as_bytes())?;
    Ok(doc
        .descendants()
        .flat_map(|node| node.attributes())
        .filter(|a| a.namespace() == Some(REL))
        .map(|a| a.value().to_owned())
        .collect())
}

/// Takes from the relationships of the drawing `part` the images it named
/// in `parts` and names no more in `patched`, and from the package the
/// images no relationship of it names any more.
fn drop_unused_images(
    parts: &BTreeMap<String, Vec<u8>>,
    patched: &mut BTreeMap<String, Vec<u8>>,
    removed: &mut BTreeSet<String>,
    part: &str,
) -> Result<()> {
    let (Some(before), Some(after)) = (parts.get(part), patched.get(part)) else {
        return Ok(());
    };
    let now = named_relationships(std::str::from_utf8(after)?)?;
    let unused: Vec<String> = named_relationships(std::str::from_utf8(before)?)?
        .into_iter()
        .filter(|id| !now.contains(id))
        .collect();
    if unused.is_empty() {
        return Ok(());
    }
    let relationships_part = relationships_part(part)?;
    let Some(relationships) = patched
        .get(&relationships_part)
        .or_else(|| parts.get(&relationships_part))
    else {
        return Ok(());
    };
    let relationships = std::str::from_utf8(relationships)?.to_owned();
    let doc = xml(relationships.as_bytes())?;
    let mut edits = vec![];
    let mut images = vec![];
    for node in doc
        .root_element()
        .children()
        .filter(|node| node.has_tag_name((PKG_REL, "Relationship")))
    {
        if node.attribute("Type") == Some(IMAGE)
            && node.attribute("TargetMode") != Some("External")
            && node
                .attribute("Id")
                .is_some_and(|id| unused.iter().any(|unused| unused == id))
            && let Some(target) = node.attribute("Target")
        {
            edits.push((node.range(), String::new()));
            images.push(relationship_target(part, target)?);
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    patched.insert(
        relationships_part,
        splice(&relationships, edits, "relationships")?.into_bytes(),
    );
    // An image stays while any relationships part names its file.
    for image in images {
        let file = image.rsplit('/').next().unwrap_or(&image);
        let named = parts
            .keys()
            .chain(patched.keys())
            .filter(|name| name.ends_with(".rels"))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter_map(|name| patched.get(name).or_else(|| parts.get(name)))
            .any(|bytes| String::from_utf8_lossy(bytes).contains(file));
        if !named && parts.contains_key(&image) {
            patched.remove(&image);
            removed.insert(image);
        }
    }
    Ok(())
}
