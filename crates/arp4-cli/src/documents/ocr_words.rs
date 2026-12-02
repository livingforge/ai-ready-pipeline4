//! The words of a project its pictures are read by (`.arp/ocr-words.yml`):
//! those its imported documents write that the lexicon of
//! [`crate::ocr`] does not.
use super::Store;
use crate::data::{under, write};
use crate::project::{OCR_WORDS, ocr_words};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

impl Store {
    /// The words the adopted documents write in their cells and shapes that
    /// are in no word built into arp4 and are not listed yet: each with how
    /// often it is written (`count`) and in how many documents
    /// (`documents`), the most written first. Words written fewer than
    /// `min_count` times are left out: a word written once is as often a
    /// slip of the hand. What pictures were read as is not counted, so no
    /// misreading is listed as a word. `add` lists them in
    /// `.arp/ocr-words.yml`, which is written anew in the order of its words.
    pub fn ocr_word_candidates(&self, min_count: usize, add: bool) -> Result<Value> {
        let mut listed: BTreeSet<String> = ocr_words(&self.root)?.into_iter().collect();
        // How often each word is written, and in how many documents.
        let mut written: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        let ids = self.ids("documents", None)?;
        for id in &ids {
            let extraction = crate::extraction::read(&self.document(id)?.join("extraction.json"))?;
            let mut here: BTreeMap<String, usize> = BTreeMap::new();
            for sheet in &extraction.sheets {
                let text = crate::ocr::known_text(&[sheet.to_value()]);
                for word in crate::ocr::unwritten_words(&text) {
                    *here.entry(word).or_default() += 1;
                }
            }
            for (word, count) in here {
                let total = written.entry(word).or_default();
                *total = (total.0 + count, total.1 + 1);
            }
        }
        let mut candidates: Vec<(String, (usize, usize))> = written
            .into_iter()
            .filter(|(word, (count, _))| *count >= min_count && !listed.contains(word))
            .collect();
        candidates.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let before = listed.len();
        if add && !candidates.is_empty() {
            listed.extend(candidates.iter().map(|(word, _)| word.clone()));
            let list = json!({"schema_version":"1","words":listed});
            crate::data::validate("ocr-words", &list)?;
            write(&under(&self.root, OCR_WORDS)?, &list)?;
        }
        Ok(json!({
            "file": OCR_WORDS,
            "documents": ids.len(),
            "listed": before,
            "added": listed.len() - before,
            "candidates": candidates
                .into_iter()
                .map(|(word, (count, documents))| json!({"word":word,"count":count,"documents":documents}))
                .collect::<Vec<_>>(),
        }))
    }
}
