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
/// relationship `relationship`.
fn with_image(text: &str, number: &str, relationship: &str) -> Result<String> {
    let doc = xml(text.as_bytes())?;
    let (picture, _, _) = object(&doc, number).context("picture missing")?;
    let blip = picture
        .descendants()
        .find(|n| n.has_tag_name((DRAWING, "blip")))
        .context("picture without an image")?;
    splice(
        text,
        shown_image(text, blip, relationship, "Excel")?,
        "picture",
    )
}

/// The edits by which the image `blip` of `text`, a part of an Office file,
/// shows the image of the relationship `relationship`: without the vector
/// image shown in place of its own, as it would show still. An image linked
/// to a file is left to the program `app`.
pub(crate) fn shown_image(
    text: &str,
    blip: Node<'_, '_>,
    relationship: &str,
    app: &str,
) -> Result<Vec<(std::ops::Range<usize>, String)>> {
    let of = |name: &str| {
        blip.attributes()
            .find(|a| a.namespace() == Some(REL) && a.name() == name)
    };
    ensure!(
        of("link").is_none(),
        "the picture shows a linked file; replace it in {app}"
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
    Ok(edits)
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
/// in `parts`, or was given since, and names no more in `patched`, and from
/// the package the images no relationship of it names any more.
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
    let before = named_relationships(std::str::from_utf8(before)?)?;
    let relationships_part = relationships_part(part)?;
    let Some(relationships) = patched
        .get(&relationships_part)
        .or_else(|| parts.get(&relationships_part))
    else {
        return Ok(());
    };
    let relationships = std::str::from_utf8(relationships)?.to_owned();
    // One that was there and that no object named is not touched.
    let held: BTreeSet<String> = match parts.get(&relationships_part) {
        Some(bytes) => xml(bytes)?
            .root_element()
            .children()
            .filter_map(|node| node.attribute("Id").map(str::to_owned))
            .collect(),
        None => BTreeSet::new(),
    };
    let unused = |id: &str| !now.contains(id) && (before.contains(id) || !held.contains(id));
    let doc = xml(relationships.as_bytes())?;
    let mut edits = vec![];
    let mut images = BTreeSet::new();
    for node in doc
        .root_element()
        .children()
        .filter(|node| node.has_tag_name((PKG_REL, "Relationship")))
    {
        if node.attribute("Type") == Some(IMAGE)
            && node.attribute("TargetMode") != Some("External")
            && node.attribute("Id").is_some_and(unused)
            && let Some(target) = node.attribute("Target")
        {
            edits.push((node.range(), String::new()));
            images.insert(relationship_target(part, target)?);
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
        if !named {
            patched.remove(&image);
            if parts.contains_key(&image) {
                removed.insert(image);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_workbook::Package;

    /// A picture of one pixel.
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x04\0\0\0\xb5\x1c\x0c\x02\0\0\0\x0bIDATx\xdacd\xf8\x0f\0\x01\x05\x01\x01'\x18\xe3f\0\0\0\0IEND\xaeB`\x82";
    const PART: &str = "xl/drawings/drawing1.xml";
    const RELS: &str = "xl/drawings/_rels/drawing1.xml.rels";
    const FROM_TO: &str = "<xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>1</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>4</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>";

    fn refusal<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => panic!("accepted"),
            Err(error) => format!("{error:#}"),
        }
    }

    fn drawing(body: &str) -> String {
        format!(
            r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING}" xmlns:r="{REL}">{body}</xdr:wsDr>"#
        )
    }

    /// A picture `id` showing the image the blip `blip` (its attributes and
    /// members) names.
    fn picture_of(id: u32, blip: &str) -> String {
        format!(
            r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="{id}" name="Picture {id}"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip {blip}><a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr/></xdr:pic>"#
        )
    }

    /// A picture `id` showing the image of relationship `embed`.
    fn picture(id: u32, embed: &str) -> String {
        picture_of(id, &format!(r#"r:embed="{embed}"/"#))
    }

    fn shape(id: u32) -> String {
        format!(
            r#"<xdr:sp macro="" textlink=""><xdr:nvSpPr><xdr:cNvPr id="{id}" name="Shape {id}"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr/></xdr:sp>"#
        )
    }

    fn group(id: u32, objects: &str) -> String {
        format!(
            r#"<xdr:grpSp><xdr:nvGrpSpPr><xdr:cNvPr id="{id}" name="Group {id}"/><xdr:cNvGrpSpPr/></xdr:nvGrpSpPr><xdr:grpSpPr/>{objects}</xdr:grpSp>"#
        )
    }

    fn anchored(object: &str) -> String {
        format!("<xdr:twoCellAnchor>{FROM_TO}{object}<xdr:clientData/></xdr:twoCellAnchor>")
    }

    /// A picture 2 alone, and a group 3 of a picture 4 and a shape 5.
    fn pictures() -> String {
        drawing(
            &[
                anchored(&picture(2, "rId1")),
                anchored(&group(3, &[picture(4, "rId2"), shape(5)].concat())),
            ]
            .concat(),
        )
    }

    /// The IDs of the objects of `drawing`, in order, and how many anchors
    /// hold them.
    fn objects(drawing: &str) -> (Vec<String>, usize) {
        let doc = xml(drawing.as_bytes()).unwrap();
        let ids = doc
            .descendants()
            .filter(|n| n.has_tag_name((XDR, "cNvPr")))
            .map(|n| n.attribute("id").unwrap().to_owned())
            .collect();
        let anchors = doc
            .descendants()
            .filter(|n| n.has_tag_name((XDR, "twoCellAnchor")))
            .count();
        (ids, anchors)
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    fn relationships(images: &[(&str, &str)]) -> String {
        let list: String = images
            .iter()
            .map(|(id, target)| {
                format!(r#"<Relationship Id="{id}" Type="{IMAGE}" Target="{target}"/>"#)
            })
            .collect();
        format!(r#"<Relationships xmlns="{PKG_REL}">{list}</Relationships>"#)
    }

    /// The IDs of the relationships of a relationships part.
    fn relationship_list(text: &[u8]) -> Vec<String> {
        let doc = xml(text).unwrap();
        doc.root_element()
            .children()
            .filter(|n| n.has_tag_name((PKG_REL, "Relationship")))
            .map(|n| n.attribute("Id").unwrap().to_owned())
            .collect()
    }

    #[test]
    fn an_object_goes_with_its_anchor_unless_a_group_holds_it() {
        let text = pictures();
        let without = without_object(&text, "2").unwrap().unwrap();
        assert_eq!(objects(&without), (ids(&["3", "4", "5"]), 1));
        let ungrouped = without_object(&text, "4").unwrap().unwrap();
        assert_eq!(objects(&ungrouped), (ids(&["2", "3", "5"]), 2));
        // A group taken away takes its objects with its anchor.
        let no_group = without_object(&text, "3").unwrap().unwrap();
        assert_eq!(objects(&no_group), (ids(&["2"]), 1));
        assert_eq!(without_object(&text, "9").unwrap(), None);
    }

    #[test]
    fn only_a_picture_shows_an_image() {
        let text = pictures();
        assert!(shows_picture(&text, "2", "d#2").unwrap());
        assert!(shows_picture(&text, "4", "d#4").unwrap());
        assert!(!shows_picture(&text, "9", "d#9").unwrap());
        assert_eq!(
            refusal(shows_picture(&text, "5", "d#5")),
            "drawing d#5 is not a picture"
        );
        assert_eq!(
            refusal(shows_picture(&text, "3", "d#3")),
            "drawing d#3 is not a picture"
        );
    }

    /// A vector image shown in place of the picture's own would show
    /// still: it goes with the image replaced.
    #[test]
    fn a_picture_shows_the_image_of_another_relationship_without_its_vector_image() {
        let blip = format!(
            r#"r:embed="rId1"><a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip xmlns:asvg="{SVG}" r:embed="rId2"/></a:ext></a:extLst></a:blip"#
        );
        let text = drawing(&anchored(&picture_of(2, &blip)));
        assert_eq!(
            named_relationships(&text).unwrap(),
            BTreeSet::from(["rId1".to_owned(), "rId2".to_owned()])
        );
        let changed = with_image(&text, "2", "rId7").unwrap();
        assert_eq!(
            named_relationships(&changed).unwrap(),
            BTreeSet::from(["rId7".to_owned()])
        );
        let doc = xml(changed.as_bytes()).unwrap();
        assert!(!doc.descendants().any(|n| n.has_tag_name((SVG, "svgBlip"))));
        assert!(
            doc.descendants()
                .any(|n| n.has_tag_name((DRAWING, "extLst")))
        );
    }

    #[test]
    fn the_relationship_keeps_the_prefix_the_drawing_gives_it() {
        let text = format!(
            r#"<xdr:wsDr xmlns:xdr="{XDR}" xmlns:a="{DRAWING}" xmlns:rel="{REL}"><xdr:twoCellAnchor>{FROM_TO}<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="p"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip rel:embed="rId1"/></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:twoCellAnchor></xdr:wsDr>"#
        );
        let changed = with_image(&text, "2", "rId3").unwrap();
        assert!(
            changed.contains(r#"<a:blip rel:embed="rId3"/>"#),
            "{changed}"
        );
    }

    #[test]
    fn a_linked_picture_or_one_without_an_embedded_image_keeps_its_image() {
        for (object, problem) in [
            (
                picture_of(2, r#"r:link="rId1"/"#),
                "the picture shows a linked file; replace it in Excel",
            ),
            (
                picture_of(2, r#"r:embed="rId1" r:link="rId2"/"#),
                "the picture shows a linked file; replace it in Excel",
            ),
            (picture_of(2, "/"), "picture without an embedded image"),
            (
                r#"<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="p"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:spPr/></xdr:pic>"#.to_owned(),
                "picture without an image",
            ),
        ] {
            let text = drawing(&anchored(&object));
            assert_eq!(refusal(with_image(&text, "2", "rId3")), problem);
        }
    }

    /// The images the drawing named and names no more leave its
    /// relationships, and the package unless another part names them; an
    /// external image is no part of it.
    #[test]
    fn images_no_picture_shows_leave_the_drawing_and_the_package() {
        let before = drawing(
            &[
                anchored(&picture(2, "rId1")),
                anchored(&picture(3, "rId2")),
                anchored(&picture_of(4, r#"r:link="rId3"/"#)),
            ]
            .concat(),
        );
        let after = drawing(&anchored(&picture(3, "rId2")));
        let rels = format!(
            r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="rId1" Type="{IMAGE}" Target="../media/image1.png"/><Relationship Id="rId2" Type="{IMAGE}" Target="../media/image2.png"/><Relationship Id="rId3" Type="{IMAGE}" Target="https://example.invalid/a.png" TargetMode="External"/></Relationships>"#
        );
        let parts = BTreeMap::from([
            (PART.to_owned(), before.into_bytes()),
            (RELS.to_owned(), rels.into_bytes()),
            ("xl/media/image1.png".to_owned(), PNG.to_vec()),
            ("xl/media/image2.png".to_owned(), PNG.to_vec()),
        ]);
        let mut patched = BTreeMap::from([(PART.to_owned(), after.into_bytes())]);
        let mut removed = BTreeSet::new();
        drop_unused_images(&parts, &mut patched, &mut removed, PART).unwrap();
        assert_eq!(relationship_list(&patched[RELS]), ids(&["rId2", "rId3"]));
        assert_eq!(removed, BTreeSet::from(["xl/media/image1.png".to_owned()]));

        // Another drawing showing the image keeps it in the package.
        let mut shared = parts.clone();
        shared.insert(
            "xl/drawings/_rels/drawing2.xml.rels".to_owned(),
            relationships(&[("rId1", "../media/image1.png")]).into_bytes(),
        );
        let mut patched = BTreeMap::from([(
            PART.to_owned(),
            drawing(&anchored(&picture(3, "rId2"))).into_bytes(),
        )]);
        let mut removed = BTreeSet::new();
        drop_unused_images(&shared, &mut patched, &mut removed, PART).unwrap();
        assert_eq!(relationship_list(&patched[RELS]), ids(&["rId2", "rId3"]));
        assert!(removed.is_empty());

        // A drawing the operations left alone drops nothing.
        let mut patched = BTreeMap::new();
        drop_unused_images(&parts, &mut patched, &mut removed, PART).unwrap();
        assert!(patched.is_empty() && removed.is_empty());
    }

    /// A workbook of one sheet showing the drawing `body`, whose
    /// relationships are the images `images` (ID and file under
    /// `xl/media`).
    fn package(body: &str, images: &[(&str, &str)]) -> Vec<u8> {
        let targets: Vec<(&str, String)> = images
            .iter()
            .map(|(id, file)| (*id, format!("../media/{file}")))
            .collect();
        let targets: Vec<(&str, &str)> = targets
            .iter()
            .map(|(id, target)| (*id, target.as_str()))
            .collect();
        let package = Package::content(r#"<sheetData/><drawing r:id="d1"/>"#)
            .part(
                "xl/worksheets/_rels/sheet1.xml.rels",
                format!(r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="d1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#),
            )
            .part(PART, drawing(body))
            .part(RELS, relationships(&targets));
        images
            .iter()
            .fold(package, |package, (_, file)| {
                package.part(&format!("xl/media/{file}"), format!("image {file}"))
            })
            .bytes()
    }

    fn written(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("book.xlsx");
        fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    fn operation(number: u32, asset: Option<&str>) -> PictureOperation {
        PictureOperation {
            id: format!("p{number}"),
            sheet: "S".into(),
            drawing: format!("{PART}#{number}"),
            asset: asset.map(str::to_owned),
        }
    }

    fn assets(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([("assets/logo.png".to_owned(), bytes.to_vec())])
    }

    #[test]
    fn a_replaced_picture_shows_the_new_image_and_the_unused_one_leaves() {
        let (_dir, path) = written(&package(
            &anchored(&picture(2, "rId1")),
            &[("rId1", "image1.png")],
        ));
        let changed = apply_picture_operations(
            &path,
            &[operation(2, Some("assets/logo.png"))],
            &assets(PNG),
        )
        .unwrap();
        assert_eq!(
            changed.into_iter().collect::<BTreeSet<_>>(),
            BTreeSet::from(
                [
                    "[Content_Types].xml",
                    PART,
                    RELS,
                    "xl/media/logo.png",
                    "xl/media/image1.png"
                ]
                .map(str::to_owned)
            )
        );
        assert!(!path.with_extension("pictures.xlsx").exists());
        let book = Workbook::open(&path).unwrap();
        assert_eq!(book.parts["xl/media/logo.png"], PNG);
        assert!(!book.parts.contains_key("xl/media/image1.png"));
        let shown = named_relationships(std::str::from_utf8(&book.parts[PART]).unwrap()).unwrap();
        let rels = std::str::from_utf8(&book.parts[RELS]).unwrap();
        assert_eq!(relationship_list(rels.as_bytes()), ids(&["rId2"]));
        assert_eq!(shown, BTreeSet::from(["rId2".to_owned()]));
        assert_eq!(
            relationship(rels, "rId2").unwrap(),
            Some((IMAGE.to_owned(), "../media/logo.png".to_owned()))
        );
        let types = std::str::from_utf8(&book.parts["[Content_Types].xml"]).unwrap();
        assert!(
            types.contains(r#"<Default Extension="png" ContentType="image/png"/>"#),
            "{types}"
        );
    }

    /// The images a picture showed between two operations go as the one of
    /// the original does; a relationship no object named is not touched.
    #[test]
    fn an_image_replaced_again_or_deleted_after_leaves_nothing() {
        let (_dir, path) = written(&package(
            &[
                anchored(&picture(2, "rId1")),
                anchored(&group(3, &[picture(4, "rId1"), shape(5)].concat())),
            ]
            .concat(),
            &[("rId1", "image1.png"), ("rId9", "unnamed.png")],
        ));
        let mut other = PNG[..33].to_vec();
        other.extend(b"\0\0\0\x01tEXtx\0\0\0\0");
        other.extend(&PNG[33..]);
        let assets = BTreeMap::from([
            ("assets/a.png".to_owned(), PNG.to_vec()),
            ("assets/b.png".to_owned(), other),
        ]);
        let operations = [
            operation(2, Some("assets/a.png")),
            operation(2, Some("assets/b.png")),
            operation(2, Some("assets/b.png")),
            operation(4, Some("assets/a.png")),
            operation(3, None),
        ];
        apply_picture_operations(&path, &operations, &assets).unwrap();
        let book = Workbook::open(&path).unwrap();
        let media: Vec<&str> = book
            .parts
            .keys()
            .filter_map(|part| part.strip_prefix("xl/media/"))
            .collect();
        assert_eq!(media, ["b.png", "unnamed.png"]);
        let shown = named_relationships(std::str::from_utf8(&book.parts[PART]).unwrap()).unwrap();
        let held: BTreeSet<String> = relationship_list(&book.parts[RELS]).into_iter().collect();
        assert_eq!(shown.len(), 1);
        assert_eq!(held, &shown | &BTreeSet::from(["rId9".to_owned()]));
    }

    #[test]
    fn a_deleted_picture_takes_its_anchor_and_image_and_a_grouped_one_only_itself() {
        let (_dir, path) = written(&package(
            &[
                anchored(&picture(2, "rId1")),
                anchored(&group(3, &[picture(4, "rId2"), shape(5)].concat())),
            ]
            .concat(),
            &[("rId1", "image1.png"), ("rId2", "image2.png")],
        ));
        apply_picture_operations(
            &path,
            &[operation(2, None), operation(4, None)],
            &assets(PNG),
        )
        .unwrap();
        let book = Workbook::open(&path).unwrap();
        let text = std::str::from_utf8(&book.parts[PART]).unwrap();
        assert_eq!(objects(text), (ids(&["3", "5"]), 1));
        assert!(relationship_list(&book.parts[RELS]).is_empty());
        assert!(!book.parts.keys().any(|part| part.starts_with("xl/media/")));
    }

    /// A picture's sheet deleted, or the picture deleted with its cells,
    /// leave nothing to do.
    #[test]
    fn picture_operations_with_nothing_to_change_leave_the_workbook() {
        assert!(
            apply_picture_operations(Path::new("missing.xlsx"), &[], &BTreeMap::new())
                .unwrap()
                .is_empty()
        );
        let bytes = package(&anchored(&picture(2, "rId1")), &[("rId1", "image1.png")]);
        let (_dir, path) = written(&bytes);
        let gone = [
            PictureOperation {
                drawing: "xl/drawings/drawing9.xml#2".into(),
                ..operation(2, None)
            },
            operation(7, Some("assets/logo.png")),
            operation(8, None),
        ];
        assert!(
            apply_picture_operations(&path, &gone, &assets(PNG))
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn a_replacement_needs_a_picture_and_a_png_image() {
        let bytes = package(
            &[anchored(&picture(2, "rId1")), anchored(&shape(5))].concat(),
            &[("rId1", "image1.png")],
        );
        let (_dir, path) = written(&bytes);
        for (operation, assets, problem) in [
            (
                operation(5, Some("assets/logo.png")),
                assets(PNG),
                format!("drawing {PART}#5 is not a picture"),
            ),
            (
                operation(2, Some("assets/logo.png")),
                BTreeMap::new(),
                "image asset missing: assets/logo.png".to_owned(),
            ),
            (
                operation(2, Some("assets/logo.png")),
                assets(b"GIF89a"),
                "image asset is not a PNG".to_owned(),
            ),
        ] {
            let error = refusal(apply_picture_operations(&path, &[operation], &assets));
            assert!(error.contains(&problem), "{error}");
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
