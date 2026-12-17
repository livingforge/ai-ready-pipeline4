//! The numbers of drawing objects (`cNvPr id`) in a slide or a drawing part of
//! a workbook, told apart where a file gives one to several.
//!
//! A number names one object of its part: ARP's drawing IDs end in it, and a
//! shape is found by it when it is written back. Office opens files that use
//! one again and gives the later objects others, and PowerPoint itself writes
//! 0 for the picture of every embedded object. So the parts are read with
//! each object after the first of a number given one no object has. The
//! original is not changed; a part an edit writes keeps the numbers it was
//! read with, as one saved by Office keeps those Office gave.

#[cfg(test)]
use super::MARKUP_COMPATIBILITY;
use super::{PRESENTATION, alternate_branch};
use crate::data::splice;
use anyhow::Result;
use roxmltree::{Document, Node};
use std::collections::{BTreeMap, BTreeSet};

const SPREADSHEET_DRAWING: &str =
    "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";

/// The largest number Office takes.
const LARGEST: u32 = i32::MAX as u32;

/// Gives the objects of every slide and workbook drawing of `parts` that
/// share a number numbers of their own.
pub(crate) fn tell_apart(parts: &mut BTreeMap<String, Vec<u8>>) -> Result<()> {
    for (name, bytes) in parts.iter_mut() {
        if !name.ends_with(".xml") || name.starts_with("word/") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes))
        else {
            continue;
        };
        if let Some(renumbered) = renumbered(text)? {
            *bytes = renumbered.into_bytes();
        }
    }
    Ok(())
}

/// Whether two `cNvPr` of `text` may have one number: told from the text, so
/// that only such a part is parsed.
fn repeated(text: &str) -> bool {
    let mut seen = BTreeSet::new();
    text.match_indices("cNvPr").any(|(at, _)| {
        let rest = &text[at..];
        let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
        tag.split_whitespace()
            .find_map(|attribute| attribute.strip_prefix("id="))
            .is_some_and(|value| !seen.insert(value.trim_end_matches('/')))
    })
}

/// The branches of `mc:AlternateContent` holding `node`.
fn branches<'a, 'input>(node: Node<'a, 'input>) -> Vec<Node<'a, 'input>> {
    node.ancestors().filter(|n| alternate_branch(*n)).collect()
}

/// Whether objects in the branches `a` and `b` are in two branches of one
/// element: one object, written again for other readers.
fn copies(a: &[Node<'_, '_>], b: &[Node<'_, '_>]) -> bool {
    a.iter()
        .any(|a| b.iter().any(|b| a != b && a.parent() == b.parent()))
}

/// `text`, a part, with its objects told apart; none when they are, or when
/// it is neither a slide nor a drawing of a workbook.
fn renumbered(text: &str) -> Result<Option<String>> {
    if !repeated(text) {
        return Ok(None);
    }
    // A part that does not parse is reported where it is read.
    let Ok(doc) = Document::parse(text) else {
        return Ok(None);
    };
    let root = doc.root_element();
    let namespace = if root.has_tag_name((PRESENTATION, "sld")) {
        PRESENTATION
    } else if root.has_tag_name((SPREADSHEET_DRAWING, "wsDr")) {
        SPREADSHEET_DRAWING
    } else {
        return Ok(None);
    };
    let numbered = |n: &Node<'_, '_>| n.has_tag_name((namespace, "cNvPr"));
    let mut taken: BTreeSet<u32> = doc
        .descendants()
        .filter(numbered)
        .filter_map(|n| n.attribute("id")?.parse().ok())
        .collect();
    let mut next = taken.last().copied().unwrap_or(0);
    let mut fresh = || {
        loop {
            next = if next >= LARGEST { 1 } else { next + 1 };
            if taken.insert(next) {
                return next.to_string();
            }
        }
    };
    // The objects a reader shows keep their numbers before their copies for
    // older readers do. The shape tree of a slide has a number too, but is
    // no object.
    let (shown, hidden): (Vec<_>, Vec<_>) = doc
        .descendants()
        .filter(numbered)
        .filter(|n| {
            !n.ancestors()
                .nth(2)
                .is_some_and(|holder| holder.has_tag_name((PRESENTATION, "spTree")))
        })
        .map(|n| (n, branches(n)))
        .partition(|(_, branches)| {
            !branches.iter().any(|branch| {
                branch.prev_siblings().skip(1).any(|earlier| {
                    alternate_branch(earlier) && earlier.descendants().any(|n| numbered(&n))
                })
            })
        });
    // The numbers seen, with the objects of each that are in branches and the
    // number those were given.
    let mut seen: BTreeMap<&str, Vec<(Vec<Node<'_, '_>>, String)>> = BTreeMap::new();
    let mut edits = vec![];
    for (node, branches) in shown.into_iter().chain(hidden) {
        let Some(id) = node.attribute_node("id") else {
            continue;
        };
        let number = match seen.get(id.value()) {
            None => id.value().to_owned(),
            Some(earlier) => earlier
                .iter()
                .find(|(of, number)| {
                    copies(of, &branches)
                        // Not where its own branch has that number already.
                        && earlier
                            .iter()
                            .all(|(of, given)| given != number || copies(of, &branches))
                })
                .map_or_else(&mut fresh, |(_, number)| number.clone()),
        };
        if number != id.value() {
            edits.push((id.range_value(), number.clone()));
        }
        let earlier = seen.entry(id.value()).or_default();
        if !branches.is_empty() {
            earlier.push((branches, number));
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    splice(text, edits, "drawing object number").map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(id: u32) -> String {
        format!(r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="n"/></p:nvSpPr></p:sp>"#)
    }

    fn slide(objects: &str) -> String {
        format!(
            r#"<p:sld xmlns:p="{PRESENTATION}" xmlns:mc="{MARKUP_COMPATIBILITY}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/></p:nvGrpSpPr>{objects}</p:spTree></p:cSld></p:sld>"#
        )
    }

    fn alternate(choice: &str, fallback: &str) -> String {
        format!(
            r#"<mc:AlternateContent><mc:Choice Requires="x">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#
        )
    }

    /// The numbers of the objects of a slide once told apart, none when the
    /// slide is left as it is.
    fn numbers(objects: &str) -> Option<Vec<String>> {
        let text = renumbered(&slide(objects)).unwrap()?;
        let doc = Document::parse(&text).unwrap();
        Some(
            doc.descendants()
                .filter(|n| n.has_tag_name((PRESENTATION, "cNvPr")))
                .skip(1)
                .map(|n| n.attribute("id").unwrap().to_owned())
                .collect(),
        )
    }

    #[test]
    fn the_first_object_of_a_number_keeps_it_and_later_ones_get_unused_ones() {
        let objects = [5, 9, 5, 5].map(object).concat();
        assert_eq!(numbers(&objects).unwrap(), ["5", "9", "10", "11"]);
        // No number is larger than Office takes.
        let objects = [LARGEST, LARGEST].map(object).concat();
        assert_eq!(numbers(&objects).unwrap(), [&*LARGEST.to_string(), "2"]);
    }

    #[test]
    fn distinct_objects_the_shape_tree_and_copies_for_older_readers_are_left_alone() {
        assert_eq!(numbers(&[2, 3].map(object).concat()), None);
        assert_eq!(numbers(&object(1)), None);
        assert_eq!(numbers(&alternate(&object(5), &object(5))), None);
    }

    #[test]
    fn a_copy_for_older_readers_follows_the_object_it_copies() {
        let objects = object(5) + &alternate(&object(5), &object(5));
        assert_eq!(numbers(&objects).unwrap(), ["5", "6", "6"]);
        // Two of one branch are two objects.
        let objects = alternate(&object(5), &(object(5) + &object(5)));
        assert_eq!(numbers(&objects).unwrap(), ["5", "5", "6"]);
        // What is shown keeps its number before what is not.
        let objects = alternate(&object(5), &object(7)) + &object(7);
        assert_eq!(numbers(&objects).unwrap(), ["5", "8", "7"]);
    }
}
