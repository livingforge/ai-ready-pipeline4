//! Small, source-bound semantic replies; deterministic expansion into the full model.
pub(crate) use assembly::expand_item;
pub(crate) use packet::{packet_in, sources, span};
mod packet;
use packet::relevant_warnings;
use packet::source_rows;
pub use packet::{changes, compact_review, packet, packet_fingerprint};
mod assembly;
pub(crate) use assembly::assemble_in;
pub use assembly::{Reply, assemble};
mod review_packet;
pub use review_packet::{
    ReviewBasis, ReviewScope, review_packet, review_packet_scoped, review_packet_selected,
};
mod review;
pub use review::{AuditGroup, Review, ReviewAction, ReviewFinding, apply_reviews};

use crate::{
    data::{encoded, hash},
    registry::{Catalog, Classification},
    specifications::{self as spec, Input, Model, Source},
};
use anyhow::{Context, Result, ensure};
use foldhash::{HashMap, HashSet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const PROMPT: &str = include_str!("../../../../surface/prompts/semantic.md");
pub const REVIEW_PROMPT: &str = include_str!("../../../../surface/prompts/semantic-review.md");

/// What the material of a task holds, so that the protocol leaves out the
/// paragraphs about material it does not hold. A paragraph of the protocol
/// marked `<!-- if:<what> -->` applies only to material holding that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Material {
    /// Cells a table can be selected from: a sheet, a CSV, an Office
    /// document's tables or a PDF, not lines of plain text or Markdown.
    pub cells: bool,
    /// A reviewed structure interpretation of its sheets.
    pub structure: bool,
    /// Native text rows carrying their position in the original.
    pub positions: bool,
    /// A Word, PowerPoint or PDF document, whose rows are logical positions.
    pub office: bool,
    /// Items assembled after review, to consolidate or split.
    pub revision: bool,
}

impl Material {
    /// Material of every kind: for a task whose material is not known.
    pub const EVERY: Self = Self {
        cells: true,
        structure: true,
        positions: true,
        office: true,
        revision: true,
    };

    /// The material of the extraction packet `packet`.
    pub fn of(packet: &Value, revision: bool) -> Self {
        let Some(sources) = packet.get("sources").filter(|s| s.is_object()) else {
            return Self {
                revision,
                ..Self::EVERY
            };
        };
        let tables = sources["tables"].as_array().map_or(&[][..], Vec::as_slice);
        let extension = packet["document"]
            .as_str()
            .and_then(|name| name.rsplit_once('.'))
            .map(|(_, extension)| extension.to_ascii_lowercase())
            .unwrap_or_default();
        Self {
            cells: !matches!(extension.as_str(), "txt" | "md"),
            structure: tables
                .iter()
                .any(|table| table.get("structure").is_some_and(|s| !s.is_null())),
            positions: sources["columns"]
                .as_array()
                .is_some_and(|columns| columns.iter().any(|c| c == "position")),
            office: extension == "pdf"
                || crate::document_source::WORD_FORMATS.contains(&extension.as_str())
                || crate::document_source::POWERPOINT_FORMATS.contains(&extension.as_str()),
            revision,
        }
    }

    fn holds(self, what: &str) -> bool {
        match what {
            "cells" => self.cells,
            "structure" => self.structure,
            "positions" => self.positions,
            "office" => self.office,
            "revision" => self.revision,
            // Reading guidance for a session reading the protocol alone; a
            // workflow task delivers its own.
            "standalone" => false,
            _ => true,
        }
    }
}

/// The extraction protocol without its generated contract tables, for a task
/// that delivers the reply schema those tables summarize.
pub fn guidance() -> String {
    guidance_for(Material::EVERY)
}

/// [`guidance`] with only the paragraphs that apply to `material`.
pub fn guidance_for(material: Material) -> String {
    let (before, rest) = PROMPT
        .split_once("## Generated contract")
        .expect("semantic prompt has a generated contract");
    let (_, after) = rest
        .split_once("<!-- generated:contract:end -->")
        .expect("generated contract is closed");
    let text = format!("{}\n\n{}", before.trim_end(), after.trim_start());
    text.replace("\r\n", "\n")
        .split("\n\n")
        .filter_map(|paragraph| match paragraph.strip_prefix("<!-- if:") {
            Some(marked) => {
                let (what, rest) = marked.split_once(" -->")?;
                material.holds(what).then_some(rest.to_owned())
            }
            // The units the grammar reads, as the code has them.
            None if paragraph.starts_with("value: ") => Some(format!(
                "{paragraph} Built-in units, which take interpretation canonical and need no unit_basis: {}; and rates of them per {} (件/秒).",
                crate::specifications::UNITS.join(" "),
                crate::specifications::RATE_UNITS.join(" ")
            )),
            None => Some(paragraph.to_owned()),
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn remap_catalog(catalog: &mut Catalog, aliases: &BTreeMap<String, String>) -> Result<()> {
    ensure!(
        catalog.entries.keys().collect::<BTreeSet<_>>() == aliases.keys().collect(),
        "catalog and identity keys differ"
    );
    let resolve = |key: &str| {
        aliases
            .get(key)
            .cloned()
            .context("unknown catalog relationship")
    };
    let mut entries = BTreeMap::new();
    for (key, mut entry) in std::mem::take(&mut catalog.entries) {
        entry.requirements = entry
            .requirements
            .iter()
            .map(|s| resolve(s))
            .collect::<Result<_>>()?;
        entry.related = entry
            .related
            .iter()
            .map(|s| resolve(s))
            .collect::<Result<_>>()?;
        entries.insert(resolve(&key)?, entry);
    }
    catalog.entries = entries;
    Ok(())
}

#[cfg(test)]
mod material_tests {
    use super::*;

    /// A task reads the paragraphs about the material it holds, and none
    /// marked for a session reading the protocol alone.
    #[test]
    fn the_protocol_leaves_out_paragraphs_about_material_a_task_lacks() {
        let every = guidance_for(Material::EVERY);
        assert_eq!(every, guidance());
        assert!(!every.contains("<!-- if:"), "markers stay out");
        assert!(
            !every.contains("--max-bytes 12000"),
            "reading guidance is the task's"
        );
        let text = json!({"document":"spec.txt","sources":{
            "columns":["ref","table","cell_or_location","field","text","number_format","position"],
            "tables":[{"document":"spec.txt","sheet":"text","merges":[]}]}});
        let plain = guidance_for(Material::of(&text, false));
        for left_out in [
            "Structure visual.graph",
            "For DOCX/PPTX",
            "For an observation, estimate or reference table",
            "A condition assembled from multiple cells",
            "After global review",
        ] {
            assert!(every.contains(left_out), "{left_out}");
            assert!(!plain.contains(left_out), "{left_out}");
        }
        assert!(plain.contains("Native text rows also carry position"));
        assert!(plain.contains("Evidence selector"));
        assert!(
            plain.contains("Built-in units") && plain.contains(" 秒 "),
            "{plain}"
        );
        assert!(
            plain.len() * 3 < every.len() * 2,
            "{} of {}",
            plain.len(),
            every.len()
        );
        let sheet = json!({"document":"order.xlsx","sources":{
            "columns":["ref","table","cell_or_location","field","text","number_format"],
            "tables":[{"document":"order.xlsx","sheet":"受注","merges":[],"structure":{"elements":[]}}]}});
        let cells = guidance_for(Material::of(&sheet, false));
        assert!(cells.contains("A condition assembled from multiple cells"));
        assert!(cells.contains("Structure visual.graph"));
        assert!(!cells.contains("Native text rows"));
        assert!(!cells.contains("For DOCX/PPTX"));
        // A template is read like the document made from it.
        for name in ["spec.dotx", "spec.potm", "spec.PPTX", "spec.pdf"] {
            let packet = json!({"document":name,"sources":{"columns":[],"tables":[]}});
            let laid_out = guidance_for(Material::of(&packet, false));
            assert!(laid_out.contains("For DOCX/PPTX"), "{name}");
        }
    }
}
