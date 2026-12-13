//! References authored during structure interpretation; also checked in saved packets.
use super::*;

/// An element as its references read it, held typed or as JSON: its members
/// by name and the IDs of its cells.
pub(super) trait Node {
    /// Its member `key`, if it has it.
    fn member(&self, key: &str) -> Option<&Value>;
    fn member_mut(&mut self, key: &str) -> Option<&mut Value>;
    fn remove_member(&mut self, key: &str);
    /// The IDs of its cells; none when its cells are not a list.
    fn cell_ids(&self) -> Option<Vec<&str>>;

    /// Its member `key`, null when it has none.
    fn at(&self, key: &str) -> &Value {
        self.member(key).unwrap_or(&Value::Null)
    }
}

impl Node for Value {
    fn member(&self, key: &str) -> Option<&Value> {
        self.get(key)
    }
    fn member_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.get_mut(key)
    }
    fn remove_member(&mut self, key: &str) {
        if let Some(members) = self.as_object_mut() {
            members.remove(key);
        }
    }
    fn cell_ids(&self) -> Option<Vec<&str>> {
        Some(
            self["cells"]
                .as_array()?
                .iter()
                .filter_map(|c| c["id"].as_str())
                .collect(),
        )
    }
}

impl Node for Element {
    fn member(&self, key: &str) -> Option<&Value> {
        self.fields.get(key)
    }
    fn member_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.fields.get_mut(key)
    }
    fn remove_member(&mut self, key: &str) {
        self.fields.remove(key);
    }
    fn cell_ids(&self) -> Option<Vec<&str>> {
        Some(self.cells.iter().map(|c| c.id()).collect())
    }
}

/// Keeps each table's descriptions only to text elements still on its sheet,
/// and drops the list when none is left. Returns the IDs of the tables that
/// lost one.
pub(super) fn prune_descriptions<T: Node>(elements: &mut [T]) -> Vec<String> {
    use std::hash::BuildHasher;
    // The text elements by the hash of their sheet and ID, with their places:
    // a document has a text element for each of its paragraphs, and a set of
    // their sheets and IDs as texts took several times the room.
    let state = foldhash::fast::FixedState::default();
    fn key<T: Node>(element: &T) -> Option<(&str, &str)> {
        Some((element.at("sheet").as_str()?, element.at("id").as_str()?))
    }
    let mut texts: Vec<(u64, usize)> = elements
        .iter()
        .enumerate()
        .filter(|(_, element)| element.at("kind") == "text")
        .filter_map(|(at, element)| Some((state.hash_one(key(element)?), at)))
        .collect();
    texts.sort_unstable();
    let is_text = |sheet: &str, id: &str| {
        let hash = state.hash_one((sheet, id));
        let first = texts.partition_point(|&(h, _)| h < hash);
        texts[first..]
            .iter()
            .take_while(|&&(h, _)| h == hash)
            .any(|&(_, at)| key(&elements[at]) == Some((sheet, id)))
    };
    // Which descriptions each element keeps, when it loses one or none is
    // left; the elements are changed once all are read.
    let mut changes: Vec<(usize, Vec<bool>)> = vec![];
    for (at, element) in elements.iter().enumerate() {
        let Some(descriptions) = element.member("descriptions").and_then(Value::as_array) else {
            continue;
        };
        let sheet = element.at("sheet").as_str().unwrap_or_default();
        let kept = |id: &Value| id.as_str().is_some_and(|id| is_text(sheet, id));
        if !descriptions.is_empty() && descriptions.iter().all(kept) {
            continue;
        }
        changes.push((at, descriptions.iter().map(kept).collect()));
    }
    drop(texts);
    let mut pruned = vec![];
    for (at, kept) in changes {
        let element = &mut elements[at];
        let descriptions = element
            .member_mut("descriptions")
            .and_then(Value::as_array_mut)
            .expect("the descriptions read above");
        let before = descriptions.len();
        let mut kept = kept.into_iter();
        descriptions.retain(|_| kept.next().unwrap_or(false));
        let (after, empty) = (descriptions.len(), descriptions.is_empty());
        if empty {
            element.remove_member("descriptions");
        }
        if after != before {
            pruned.push(element.at("id").as_str().unwrap_or_default().to_owned());
        }
    }
    pruned
}

/// Keeps each table's parent only while it is still a table on the same sheet,
/// and its context only to cells that table still holds. Returns the IDs of the
/// elements whose parent was dropped.
pub(super) fn prune_parents<T: Node>(elements: &mut [T]) -> Vec<String> {
    // Only the tables named as parents are read, as each holds a set of its
    // cell IDs.
    let named: BTreeSet<String> = elements
        .iter()
        .filter_map(|e| e.member("parent")?["element"].as_str())
        .map(str::to_owned)
        .collect();
    let tables: BTreeMap<String, (Value, BTreeSet<String>)> = elements
        .iter()
        .filter(|e| {
            e.at("kind") == "table" && e.at("id").as_str().is_some_and(|id| named.contains(id))
        })
        .filter_map(|e| {
            let cells = e.cell_ids()?.into_iter().map(str::to_owned).collect();
            Some((
                e.at("id").as_str()?.to_owned(),
                (e.at("sheet").clone(), cells),
            ))
        })
        .collect();
    let mut dropped = vec![];
    for element in elements.iter_mut() {
        let Some(parent) = element.member("parent") else {
            continue;
        };
        let found = parent["element"]
            .as_str()
            .and_then(|id| tables.get(id))
            .filter(|(sheet, _)| {
                sheet == element.at("sheet") && parent["element"] != *element.at("id")
            })
            .map(|(_, cells)| cells);
        match found {
            Some(cells) => {
                if let Some(context) = element
                    .member_mut("parent")
                    .and_then(|parent| parent.get_mut("context"))
                    .and_then(Value::as_array_mut)
                {
                    context.retain(|id| id.as_str().is_some_and(|id| cells.contains(id)));
                }
            }
            None => {
                element.remove_member("parent");
                dropped.push(element.at("id").as_str().unwrap_or_default().to_owned());
            }
        }
    }
    dropped
}

/// Checks the references of `elements` and of the visuals and regions of
/// `structure`, the other members of their interpretation.
pub(super) fn validate_elements<T: Node>(elements: &[T], structure: &Value) -> Result<()> {
    let value = structure;
    // The elements in the order of their IDs, found by halves: a document
    // has an element for each of its paragraphs, and a map of them took
    // twice the room.
    let mut by_id: Vec<(&str, &T)> = elements
        .iter()
        .map(|e| Ok((string(e.at("id"))?, e)))
        .collect::<Result<_>>()?;
    by_id.sort_unstable_by_key(|(id, _)| *id);
    ensure!(
        by_id.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "duplicate element ID"
    );
    let find = |id: &str| {
        by_id
            .binary_search_by_key(&id, |(id, _)| *id)
            .ok()
            .map(|at| by_id[at].1)
    };
    for element in elements {
        if let Some(descriptions) = element.member("descriptions") {
            for id in array(descriptions)? {
                let description = find(string(id)?).context("unknown table description")?;
                ensure!(
                    description.at("kind") == "text",
                    "table description must reference a text element"
                );
                ensure!(
                    description.at("sheet") == element.at("sheet"),
                    "table description on different sheet"
                );
            }
        }
        if let Some(parent) = element.member("parent") {
            let container = find(string(&parent["element"])?).context("unknown parent table")?;
            let ids = container.cell_ids().context("expected array")?;
            ensure!(
                container.at("kind") == "table" && container.at("id") != element.at("id"),
                "table parent must reference another table"
            );
            ensure!(
                container.at("sheet") == element.at("sheet"),
                "table parent on different sheet"
            );
            let cells: BTreeSet<_> = ids.into_iter().collect();
            for id in array(&parent["context"])? {
                ensure!(
                    cells.contains(string(id)?),
                    "table context must reference a cell of its parent"
                );
            }
        }
    }
    // A table cannot be nested in itself through its ancestors.
    for element in elements {
        let mut seen = BTreeSet::new();
        let mut current = element;
        while let Some(parent) = current.member("parent") {
            let id = string(&parent["element"])?;
            ensure!(seen.insert(id), "cyclic table parent relationship");
            current = find(id).expect("the parents of the elements are checked above");
        }
    }
    for visual in array(&value["visuals"])? {
        for evidence in array(&visual["evidence"])? {
            if array(&visual["sources"])?.contains(evidence) {
                ensure!(
                    visual["kind"] == "image",
                    "direct image evidence requires an image visual"
                );
                continue;
            }
            let region = array(&value["regions"])?
                .iter()
                .find(|r| r["id"] == *evidence)
                .context("unknown visual image evidence")?;
            ensure!(
                visual["sheet"].is_null() || visual["sheet"] == region["sheet"],
                "visual evidence on different sheet"
            );
        }
        let Some(graph) = visual.get("graph") else {
            continue;
        };
        let mut nodes = BTreeSet::new();
        for node in array(&graph["nodes"])? {
            ensure!(
                nodes.insert(string(&node["id"])?),
                "duplicate graph node ID"
            );
        }
        for edge in array(&graph["edges"])? {
            ensure!(
                nodes.contains(string(&edge["from"])?) && nodes.contains(string(&edge["to"])?),
                "unknown graph edge endpoint"
            );
        }
        let sources = array(&visual["sources"])?;
        let evidence = array(&visual["evidence"])?;
        if graph["reading"]["method"] == "vision" {
            ensure!(!evidence.is_empty(), "vision graph requires image evidence");
        }
        for item in array(&graph["nodes"])?
            .iter()
            .chain(array(&graph["edges"])?)
        {
            for source in array(&item["sources"])? {
                ensure!(
                    sources.contains(source) || evidence.contains(source),
                    "graph source outside its visual"
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(id: &str, cells: &[&str], parent: Option<Value>) -> Value {
        let cells: Vec<_> = cells
            .iter()
            .map(|id| json!({"id":id,"address":"A1","role":"column_header","headers":[],"text_state":"read"}))
            .collect();
        let mut element = json!({"id":id,"kind":"table","sheet":"S","cells":cells,"evidence":[],
            "reading":{"method":"parser","actor":"arp4","reason":"test"}});
        if let Some(parent) = parent {
            element["parent"] = parent;
        }
        element
    }

    fn structure(elements: Vec<Value>) -> Value {
        json!({"elements":elements,"visuals":[],"regions":[]})
    }

    fn validate(value: &Value) -> Result<()> {
        validate_elements(array(&value["elements"])?, value)
    }

    #[test]
    fn parents_must_be_other_tables_of_the_sheet_holding_the_context() {
        let outer = table("outer", &["o1", "o2"], None);
        let inner = |context: Value| {
            table(
                "inner",
                &["i1"],
                Some(json!({"element":"outer","context":context})),
            )
        };
        validate(&structure(vec![outer.clone(), inner(json!(["o1"]))])).unwrap();
        let error = validate(&structure(vec![outer.clone(), inner(json!(["i1"]))])).unwrap_err();
        assert!(error.to_string().contains("cell of its parent"), "{error}");
        let mut elsewhere = outer.clone();
        elsewhere["sheet"] = json!("T");
        let error = validate(&structure(vec![elsewhere, inner(json!([]))])).unwrap_err();
        assert!(error.to_string().contains("different sheet"), "{error}");
        let error = validate(&structure(vec![inner(json!([]))])).unwrap_err();
        assert!(error.to_string().contains("unknown parent"), "{error}");
        let mut circular = outer.clone();
        circular["parent"] = json!({"element":"inner","context":[]});
        let error = validate(&structure(vec![circular, inner(json!([]))])).unwrap_err();
        assert!(error.to_string().contains("cyclic"), "{error}");
    }

    #[test]
    fn pruning_drops_parents_that_are_gone_and_context_they_lost() {
        let mut elements = vec![
            table("outer", &["o1"], None),
            table(
                "inner",
                &["i1"],
                Some(json!({"element":"outer","context":["o1","o2"]})),
            ),
            table(
                "orphan",
                &["x1"],
                Some(json!({"element":"gone","context":["g1"]})),
            ),
        ];
        assert_eq!(prune_parents(&mut elements), ["orphan"]);
        assert_eq!(elements[1]["parent"]["context"], json!(["o1"]));
        assert!(elements[2].get("parent").is_none());
    }

    fn text(id: &str, sheet: &str) -> Value {
        json!({"id":id,"kind":"text","sheet":sheet,"cells":[]})
    }

    #[test]
    fn descriptions_keep_only_texts_of_their_sheet_and_go_when_none_is_left() {
        let described = |id: &str, descriptions: Value| {
            let mut element = table(id, &[], None);
            element["descriptions"] = descriptions;
            element
        };
        let mut elements = vec![
            described("lost", json!(["x1", "x2", "t9", "nope", 5])),
            described("kept", json!(["x1", "x3"])),
            described("emptied", json!(["x2"])),
            described("none", json!([])),
            text("x1", "S"),
            text("x2", "T"),
            text("x3", "S"),
            table("t9", &[], None),
        ];
        assert_eq!(prune_descriptions(&mut elements), ["lost", "emptied"]);
        assert_eq!(elements[0]["descriptions"], json!(["x1"]));
        assert_eq!(elements[1]["descriptions"], json!(["x1", "x3"]));
        assert!(elements[2].get("descriptions").is_none());
        assert!(elements[3].get("descriptions").is_none());
    }

    #[test]
    fn descriptions_name_texts_of_the_sheet_and_element_ids_are_unique() {
        let mut described = table("t1", &[], None);
        described["descriptions"] = json!(["x1"]);
        validate(&structure(vec![described.clone(), text("x1", "S")])).unwrap();
        let error = validate(&structure(vec![described.clone()])).unwrap_err();
        assert!(
            error.to_string().contains("unknown table description"),
            "{error}"
        );
        let error = validate(&structure(vec![described.clone(), text("x1", "T")])).unwrap_err();
        assert!(error.to_string().contains("different sheet"), "{error}");
        let error = validate(&structure(vec![
            described,
            text("x1", "S"),
            text("x1", "S"),
        ]))
        .unwrap_err();
        assert!(
            error.to_string().contains("duplicate element ID"),
            "{error}"
        );
    }
}
