//! The texts that hold the expressions of a query, and their cost.
//!
//! The words of a text are in `terms`, with their positions; its pairs of
//! characters are in `pairs`, without them. An index with positions matched
//! a term's pairs as a phrase; here the texts that hold all of them are read
//! where they must follow one another. The index cannot then join the two
//! in one expression: the texts each expression finds are sets of their IDs,
//! joined here.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use anyhow::Result;
use rusqlite::Connection;

use super::analyzer::{Atom, Query};
use super::bodies::Bodies;

/// IDs of texts, in order and each once.
pub(super) type Texts = Vec<i64>;

/// The texts in both.
pub(super) fn and(a: &[i64], b: &[i64]) -> Texts {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::with_capacity(a.len().min(b.len()));
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

/// The texts in either.
pub(super) fn or(a: &[i64], b: &[i64]) -> Texts {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::with_capacity(a.len() + b.len());
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

/// The texts in `a` and not in `b`.
pub(super) fn not(a: &[i64], b: &[i64]) -> Texts {
    let mut j = 0;
    let mut out = Vec::with_capacity(a.len());
    for &id in a {
        while j < b.len() && b[j] < id {
            j += 1;
        }
        if j == b.len() || b[j] != id {
            out.push(id);
        }
    }
    out
}

/// The texts in every one of `sets`, or none where there are no sets.
pub(super) fn all(sets: impl IntoIterator<Item = Texts>) -> Option<Texts> {
    sets.into_iter().reduce(|found, set| and(&found, &set))
}

/// The texts in any of `sets`.
pub(super) fn any(sets: impl IntoIterator<Item = Texts>) -> Texts {
    sets.into_iter()
        .reduce(|found, set| or(&found, &set))
        .unwrap_or_default()
}

/// The weight of a pair of characters, for one of a word of the body: the
/// judged queries ranked best with it so when the pairs and the words were
/// columns of one index.
const PAIR_WEIGHT: f64 = 0.15;

/// BM25's constants, those of SQLite's `bm25()`.
const K1: f64 = 1.2;
const B: f64 = 0.75;

/// What an expression of words weighs in each text that holds it, by the
/// index: as BM25 weighs it against the number of words of the text. The
/// title and the context of a text are empty.
///
/// [`Finder::write`] weighs it again against the number of words and pairs:
/// against the words alone, as the index does since the pairs left it, short
/// rows and rows of long ASCII names rose, and the judged queries that show
/// passages near the query ranked worse (nDCG@10 -0.004, p=0.05; with words
/// and pairs, as one index of both had counted, +0.005 against words alone,
/// p=0.001). The times a text holds the words follow from the score.
const WORDS_SCORE: &str = "SELECT rowid,bm25(terms,1.0,0.0,0.0) FROM terms WHERE terms MATCH ?1";

/// Finds the texts that hold the expressions of queries, keeping what it
/// found for the queries asked after.
#[derive(Default)]
pub(super) struct Finder {
    found: HashMap<String, Rc<Texts>>,
    /// The times each text holds the run of an expression of pairs, for
    /// the texts read.
    counts: HashMap<String, HashMap<i64, usize>>,
    /// The number of texts and their average number of pairs and of words.
    pairs: Option<(f64, f64, f64)>,
    /// The bodies read, which the ranking asks too.
    bodies: Bodies,
}

impl Finder {
    /// A finder that reads the bodies of texts through `bodies`.
    pub fn new(bodies: Bodies) -> Self {
        Self {
            bodies,
            ..Self::default()
        }
    }

    /// The texts that hold `unit`, an expression of `query`.
    pub fn unit(&mut self, db: &Connection, query: &Query, unit: &str) -> Result<Rc<Texts>> {
        if let Some(found) = self.found.get(unit) {
            return Ok(found.clone());
        }
        let found = match query.atoms.get(unit) {
            Some(Atom::Words(expression)) => matched(db, "terms", expression)?,
            Some(Atom::Pairs { tokens, run, apart }) => {
                let found = matched(db, "pairs", tokens)?;
                if *apart {
                    let mut held = Vec::with_capacity(found.len());
                    let mut counts = HashMap::new();
                    for id in found {
                        let count = self
                            .bodies
                            .of_text(db, id, |body| run.count(&body.0))?
                            .unwrap_or(0);
                        if count > 0 {
                            held.push(id);
                            counts.insert(id, count);
                        }
                    }
                    self.counts.insert(unit.to_owned(), counts);
                    held
                } else {
                    found
                }
            }
            None => anyhow::bail!("search query expression without a way to find it: {unit}"),
        };
        let found = Rc::new(found);
        self.found.insert(unit.to_owned(), found.clone());
        Ok(found)
    }

    /// The texts whose rows of `text_names` name one of `names` (`h`, `c`
    /// and `f` and an ID).
    pub fn named(&mut self, db: &Connection, names: &[String]) -> Result<Rc<Texts>> {
        let expression = format!("names : ({})", names.join(" OR "));
        if let Some(found) = self.found.get(&expression) {
            return Ok(found.clone());
        }
        let found = Rc::new(matched(
            db,
            "text_names",
            &format!("({})", names.join(" OR ")),
        )?);
        self.found.insert(expression, found.clone());
        Ok(found)
    }

    /// The texts that hold the term `at` of `query`: all the expressions of
    /// one of its ways.
    pub fn term(&mut self, db: &Connection, query: &Query, at: usize) -> Result<Texts> {
        let mut ways = vec![];
        for way in &query.ways[at] {
            let mut sets = vec![];
            for unit in way {
                sets.push(self.unit(db, query, unit)?.as_ref().clone());
            }
            ways.extend(all(sets));
        }
        Ok(any(ways))
    }

    /// The texts that hold every term of `query`.
    pub fn whole(&mut self, db: &Connection, query: &Query) -> Result<Texts> {
        let mut terms = vec![];
        for at in 0..query.terms.len() {
            terms.push(self.term(db, query, at)?);
        }
        Ok(all(terms).unwrap_or_default())
    }

    /// Writes `texts` to `found_rows`, each with its mask (none where
    /// `masks` is empty) and its cost: what the expressions `weighed` it
    /// holds weigh, as BM25 adds them up: its words against its number of
    /// words and pairs ([`WORDS_SCORE`]), its pairs, which the index keeps
    /// once with no positions, against its number of pairs.
    pub fn write(
        &mut self,
        db: &Connection,
        weighed: &Weighed,
        texts: &[i64],
        masks: &[i64],
    ) -> Result<()> {
        let mut costs = vec![0.0f64; texts.len()];
        let at = |id: i64| texts.binary_search(&id).ok();
        let words = &weighed.words;
        let pairs = &weighed.pairs;
        if !texts.is_empty() && !words.is_empty() {
            let (count, average_pairs, average_words) = self.pair_stats(db)?;
            // What each expression of words weighs in each text found, as
            // the index weighs it, against the words of the text alone.
            let mut scores: HashMap<&str, (f64, HashMap<i64, f64>)> = HashMap::new();
            for atom in words.iter().flatten() {
                if scores.contains_key(atom.as_str()) {
                    continue;
                }
                let mut statement = db.prepare_cached(WORDS_SCORE)?;
                let mut rows = statement.query([atom])?;
                let mut n = 0.0;
                let mut held = HashMap::new();
                while let Some(row) = rows.next()? {
                    n += 1.0;
                    let id: i64 = row.get(0)?;
                    if at(id).is_some() {
                        held.insert(id, -row.get::<_, f64>(1)?);
                    }
                }
                let idf = ((count - n + 0.5) / (n + 0.5)).ln().max(1e-6);
                scores.insert(atom, (idf, held));
            }
            let mut length = db.prepare_cached("SELECT pairs,words FROM text_pairs WHERE id=?1")?;
            for (i, &id) in texts.iter().enumerate() {
                let (pairs_of, words_of) = length
                    .query_row([id], |r| {
                        Ok((r.get::<_, i64>(0)? as f64, r.get::<_, i64>(1)? as f64))
                    })
                    .unwrap_or((0.0, 0.0));
                let indexed = K1 * (1.0 - B + B * words_of / average_words);
                let wanted =
                    K1 * (1.0 - B + B * (pairs_of + words_of) / (average_pairs + average_words));
                for group in words {
                    if !group
                        .iter()
                        .all(|atom| scores[atom.as_str()].1.contains_key(&id))
                    {
                        continue;
                    }
                    for atom in group {
                        let (idf, held) = &scores[atom.as_str()];
                        let score = held[&id];
                        // The times the text holds the words, from the score
                        // the index gave them against its own length, weighed
                        // again against the length of words and pairs.
                        let tf = score * indexed / (idf * (K1 + 1.0) - score);
                        costs[i] -= idf * tf * (K1 + 1.0) / (tf + wanted);
                    }
                }
            }
        }
        if !texts.is_empty() && !pairs.is_empty() {
            let (count, average, _) = self.pair_stats(db)?;
            // Each expression once: what it weighs and the texts found that
            // hold it.
            let mut atoms: Vec<(&str, f64, Texts)> = vec![];
            let mut seen = BTreeSet::new();
            for &(unit, query) in pairs {
                if !seen.insert(unit) {
                    continue;
                }
                let held = self.unit(db, query, unit)?;
                let n = held.len() as f64;
                let idf = ((count - n + 0.5) / (n + 0.5)).ln().max(1e-6);
                atoms.push((unit, idf, and(&held, texts)));
            }
            let mut lengths: HashMap<i64, f64> = HashMap::new();
            let mut length = db.prepare_cached("SELECT pairs FROM text_pairs WHERE id=?1")?;
            for (unit, idf, held) in &atoms {
                let known = self.counts.get(*unit);
                for &id in held {
                    let dl = match lengths.get(&id) {
                        Some(dl) => *dl,
                        None => {
                            let dl =
                                length.query_row([id], |r| r.get::<_, i64>(0)).unwrap_or(0) as f64;
                            lengths.insert(id, dl);
                            dl
                        }
                    };
                    // The times the text holds the run where it was read to
                    // tell whether the pairs follow one another, and once
                    // where it was not. Reading the others too took up to
                    // twice as long and ranked the judged queries that a match
                    // of words answers a little worse (MRR 0.830, not 0.835).
                    let count = known
                        .and_then(|known| known.get(&id))
                        .copied()
                        .unwrap_or(1)
                        .max(1);
                    let tf = PAIR_WEIGHT * count as f64;
                    let score = idf * (tf * (K1 + 1.0)) / (tf + K1 * (1.0 - B + B * dl / average));
                    // SQLite's bm25() gives the score as a negative cost.
                    costs[at(id).unwrap()] -= score;
                }
            }
        }
        let mut insert =
            db.prepare_cached("INSERT INTO temp.found_rows(id,cost,mask) VALUES (?1,?2,?3)")?;
        for (i, (id, cost)) in texts.iter().zip(costs).enumerate() {
            insert.execute(rusqlite::params![
                id,
                cost,
                masks.get(i).copied().unwrap_or(0)
            ])?;
        }
        Ok(())
    }

    fn pair_stats(&mut self, db: &Connection) -> Result<(f64, f64, f64)> {
        if let Some(stats) = self.pairs {
            return Ok(stats);
        }
        let (count, pairs, words): (i64, Option<f64>, Option<f64>) = db.query_row(
            "SELECT count(*),avg(pairs),avg(words) FROM text_pairs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let positive = |a: Option<f64>| a.filter(|a| *a > 0.0).unwrap_or(1.0);
        let stats = (count as f64, positive(pairs), positive(words));
        self.pairs = Some(stats);
        Ok(stats)
    }
}

/// The expressions whose cost [`Finder::write`] adds up, as an expression of
/// `terms` and `pairs` would have weighed them: the words of a way of a term
/// weigh where the text holds them all, as the phrases of an `AND` do where
/// it matches; pairs of characters are ways of their own.
#[derive(Default)]
pub(super) struct Weighed<'q> {
    /// Expressions of `terms`, the words of a way each weighed where the text
    /// holds them all.
    words: BTreeSet<Vec<String>>,
    /// Pairs of characters, each an expression of its query.
    pairs: Vec<(&'q str, &'q Query)>,
}

impl<'q> Weighed<'q> {
    /// Every way of the term `at` of `query`.
    pub fn term(&mut self, query: &'q Query, at: usize) {
        for way in &query.ways[at] {
            let mut words = vec![];
            for unit in way {
                match query.atoms.get(unit) {
                    Some(Atom::Words(expression)) => words.push(expression.as_str()),
                    Some(Atom::Pairs { .. }) => self.pairs.push((unit, query)),
                    None => {}
                }
            }
            if !words.is_empty() {
                self.words
                    .insert(words.into_iter().map(str::to_owned).collect());
            }
        }
    }

    /// Every term of `query`.
    pub fn whole(&mut self, query: &'q Query) {
        for at in 0..query.ways.len() {
            self.term(query, at);
        }
    }

    /// The expression `unit` of `query`, weighed where the text holds it
    /// whatever else its way holds.
    pub fn unit(&mut self, query: &'q Query, unit: &'q str) {
        match query.atoms.get(unit) {
            Some(Atom::Words(expression)) => {
                self.words.insert(vec![expression.clone()]);
            }
            Some(Atom::Pairs { .. }) => self.pairs.push((unit, query)),
            None => {}
        }
    }
}

/// The rows of the index `table` that match `expression`, in order.
fn matched(db: &Connection, table: &str, expression: &str) -> Result<Texts> {
    let mut found: Texts = db
        .prepare_cached(&format!("SELECT rowid FROM {table} WHERE {table} MATCH ?1"))?
        .query_map([expression], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if !found.is_sorted() {
        found.sort_unstable();
    }
    found.dedup();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_of_texts_join_in_order() {
        assert_eq!(and(&[1, 3, 5, 7], &[3, 4, 7]), [3, 7]);
        assert_eq!(or(&[1, 5], &[2, 5, 9]), [1, 2, 5, 9]);
        assert_eq!(not(&[1, 2, 3, 4], &[2, 4, 6]), [1, 3]);
        assert_eq!(all(vec![vec![1, 2, 3], vec![2, 3], vec![3]]), Some(vec![3]));
        assert_eq!(all(Vec::<Texts>::new()), None);
        assert_eq!(any(vec![vec![4], vec![1], vec![2, 4]]), [1, 2, 4]);
    }
}
