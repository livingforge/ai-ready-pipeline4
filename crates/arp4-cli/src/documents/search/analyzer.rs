use crate::data::{array, read, string};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use unicode_normalization::UnicodeNormalization;

pub(super) fn normalize(text: &str) -> String {
    let folded: String = text.nfkc().flat_map(char::to_lowercase).collect();
    let mut out = String::with_capacity(folded.len());
    for word in folded.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn katakana(c: char) -> bool {
    matches!(c, 'ァ'..='ヺ' | 'ー')
}

fn hiragana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ')
}

fn kanji(c: char) -> bool {
    matches!(c, '々' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

/// A katakana as its hiragana, so a reading matches in either.
fn kana(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

/// Spellings of normalized text that vary without a change of meaning, as
/// one of them, before the text is cut into tokens: the counter after a
/// number (3ヶ月, 3カ月, 3箇月 as 3か月) and the long vowel that ends a
/// katakana word of four characters or more (プリンター as プリンタ).
fn fold(text: &str) -> String {
    const COUNTERS: &str = "ヶケヵカ箇個";
    const COUNTED: &str = "月所国年条";
    const NUMERALS: &str = "数何一二三四五六七八九十百千";
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied();
        if COUNTERS.contains(c)
            && next.is_some_and(|next| COUNTED.contains(next))
            && chars[..i]
                .iter()
                .rev()
                .find(|c| !c.is_whitespace())
                .is_some_and(|c| c.is_ascii_digit() || NUMERALS.contains(*c))
        {
            out.push('か');
        } else if c != 'ー'
            || next.is_some_and(katakana)
            || chars[..i]
                .iter()
                .rev()
                .take_while(|c| katakana(**c))
                .count()
                < 3
        {
            out.push(c);
        }
    }
    out
}

/// The particles that stand between two words, in the order documents list
/// them.
const PARTICLES: &str = "のをがにはとでもやへ";
/// What joins the parts of an identifier.
const JOINERS: &str = "-_./:";
/// The most characters of a query, and the most terms.
const MOST_QUERY: usize = 256;
const MOST_TERMS: usize = 16;

/// A hiragana that two kanji of one word can stand around (取り消し), and
/// not a particle between two words.
fn bridge(c: char) -> bool {
    hiragana(c) && !PARTICLES.contains(c)
}

/// The kanji of `chars` as runs of pairs: each kanji with the next one, when
/// it follows at once or after one hiragana of the word. 取り消し and 取消
/// give the same pair, so one finds the other. Each run comes with whether
/// a hiragana stands inside it.
fn chains(chars: &[char]) -> Vec<(Vec<[char; 2]>, bool)> {
    let mut chains = vec![];
    let mut chain = vec![];
    let mut bridged = false;
    let mut last: Option<usize> = None;
    for (i, &c) in chars.iter().enumerate() {
        if !kanji(c) {
            continue;
        }
        if let Some(before) = last {
            if i == before + 1 || (i == before + 2 && bridge(chars[before + 1])) {
                chain.push([chars[before], c]);
                bridged |= i == before + 2;
            } else if !chain.is_empty() {
                chains.push((std::mem::take(&mut chain), std::mem::take(&mut bridged)));
            }
        }
        last = Some(i);
    }
    if !chain.is_empty() {
        chains.push((chain, bridged));
    }
    chains
}

/// The kanji pairs of a query term that is one word of kanji and its
/// okurigana (取り消し, 取消し, 取消; not 出荷する, whose ending is no part of
/// the spelling of 出荷), or nothing.
fn skeleton(chars: &[char]) -> Option<Vec<[char; 2]>> {
    let mut found = chains(chars);
    let (pairs, bridged) = found.pop().filter(|_| found.is_empty())?;
    let kanjis = chars.iter().filter(|c| kanji(**c)).count();
    let end = chars.iter().rposition(|c| kanji(*c))?;
    let ending = &chars[end + 1..];
    (kanji(chars[0])
        && kanjis == pairs.len() + 1
        && chars[..end].iter().all(|c| kanji(*c) || hiragana(*c))
        && ending.iter().all(|c| hiragana(*c))
        && ending.len() <= if bridged { 3 } else { 1 })
    .then_some(pairs)
}

/// Whether a character joins two parts of one identifier (SO-01417).
fn joiner(c: char) -> bool {
    JOINERS.contains(c)
}

/// Normalized text with the differences a search looks past taken out: the
/// folded spellings, katakana for hiragana, the okurigana between kanji, the
/// hyphen or underscore inside an identifier and the spaces (13 か月).
fn key(text: &str) -> String {
    let chars: Vec<char> = fold(text).chars().collect();
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        let around = |test: fn(char) -> bool| {
            i > 0 && test(chars[i - 1]) && chars.get(i + 1).is_some_and(|c| test(*c))
        };
        if c.is_whitespace()
            || (bridge(c) && around(kanji))
            || (matches!(c, '-' | '_') && around(|c| c.is_ascii_alphanumeric()))
        {
            continue;
        }
        out.push(kana(c));
    }
    out
}

/// The key of a query term: of a word of kanji and okurigana, the kanji.
fn term_key(term: &str) -> String {
    let chars: Vec<char> = fold(term).chars().collect();
    if skeleton(&chars).is_some() {
        chars.into_iter().filter(|c| kanji(*c)).collect()
    } else {
        key(term)
    }
}

/// Whether the text holds one of the keys, which a line break separates,
/// with the differences a search looks past taken out of the text.
pub(super) fn holds(text: &str, keys: &str) -> bool {
    if keys.is_empty() {
        return false;
    }
    let text = key(text);
    keys.lines().any(|key| text.contains(key))
}

/// Whether text holds a part of a query, in any spelling of it.
pub(super) fn holds_part(text: &str, part: &str) -> bool {
    holds(&normalize(text), &term_key(part))
}

/// A text, to be asked for many terms.
pub(super) struct Asked {
    normalized: String,
    key: String,
}

impl Asked {
    pub fn new(text: &str) -> Self {
        let normalized = normalize(text);
        let key = key(&normalized);
        Self { normalized, key }
    }

    pub fn holds(&self, word: &Spelled) -> bool {
        self.normalized.contains(&word.normalized)
            || (!word.key.is_empty() && self.key.contains(&word.key))
    }
}

/// A word of a query, to be found in texts in any spelling of it.
pub(super) struct Spelled {
    normalized: String,
    key: String,
}

impl Spelled {
    /// `word`, normalized.
    pub fn new(word: &str) -> Self {
        Self {
            normalized: word.to_owned(),
            key: term_key(word),
        }
    }

    pub fn chars(&self) -> usize {
        self.normalized.chars().count()
    }
}

/// The words of a normalized term, the parts of an identifier as one. Words
/// of one character or of hiragana alone tell nothing and are left out.
pub(super) fn telling_words(term: &str) -> Vec<String> {
    let mut words: Vec<String> = vec![];
    for (word, joined) in split_words(term) {
        match words.last_mut().filter(|_| joined) {
            Some(last) => last.push_str(&word),
            None => words.push(word),
        }
    }
    words.retain(|word| word.chars().count() > 1 && !word.chars().all(hiragana));
    words
}

fn encoded(prefix: char, text: &str) -> String {
    let mut out = String::with_capacity(1 + 4 * text.len());
    push_encoded(&mut out, prefix, text.chars());
    out
}

/// Writes the token of `chars` after `prefix`: each character as its code
/// point in lowercase hex and a `z`. Written by hand: a table row has
/// hundreds of characters, each written several times, and formatting each
/// took a third of indexing a sheet.
fn push_encoded(out: &mut String, prefix: char, chars: impl IntoIterator<Item = char>) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    out.push(prefix);
    for c in chars {
        let mut code = kana(c) as u32;
        let mut digits = [0u8; 8];
        let mut start = digits.len();
        loop {
            start -= 1;
            digits[start] = DIGITS[(code & 0xf) as usize];
            code >>= 4;
            if code == 0 {
                break;
            }
        }
        for &digit in &digits[start..] {
            out.push(char::from(digit));
        }
        out.push('z');
    }
}

/// Adds the token of `chars` after `prefix` to the tokens of `out`, which
/// spaces separate.
fn push_token(out: &mut String, prefix: char, chars: impl IntoIterator<Item = char>) {
    if !out.is_empty() {
        out.push(' ');
    }
    push_encoded(out, prefix, chars);
}

/// Split text where it changes between ASCII letters and digits and the rest.
fn runs(text: &str) -> Vec<(bool, &str)> {
    let mut runs = vec![];
    let mut start = 0;
    let mut current = None;
    for (i, c) in text.char_indices() {
        let ascii = c.is_ascii_alphanumeric();
        if let Some(kind) = current.filter(|kind| *kind != ascii) {
            runs.push((kind, &text[start..i]));
            start = i;
        }
        current = Some(ascii);
    }
    if let Some(kind) = current {
        runs.push((kind, &text[start..]));
    }
    runs
}

/// The words of text, each with whether it continues the identifier the
/// word before it is part of.
///
/// The segmenter cuts digits apart one by one, so a run of ASCII letters and
/// digits is not segmented. It is cut where letters and digits meet instead,
/// so E005, E-005 and e_005 are the same two words one after the other; a
/// query asks for them as a phrase, so that an e and those digits anywhere do
/// not match.
fn split_words(text: &str) -> Vec<(String, bool)> {
    let mut out = vec![];
    let mut joined = false;
    for (ascii, run) in runs(&fold(&normalize(text))) {
        if ascii {
            let mut start = 0;
            let bytes = run.as_bytes();
            for end in 1..=bytes.len() {
                if end == bytes.len()
                    || bytes[end].is_ascii_digit() != bytes[end - 1].is_ascii_digit()
                {
                    out.push((run[start..end].to_owned(), joined));
                    joined = true;
                    start = end;
                }
            }
            continue;
        }
        joined = joined && run.chars().all(joiner);
        for segment in tiniestsegmenter::tokenize(run) {
            for word in segment
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty())
            {
                out.push((word.to_owned(), false));
            }
        }
    }
    out
}

/// The word tokens of text, as [`split_words`] gives the words.
fn word_tokens(text: &str) -> Vec<(String, bool)> {
    split_words(text)
        .into_iter()
        .map(|(word, joined)| (encoded('w', &word), joined))
        .collect()
}

pub(super) fn words(text: &str) -> String {
    let tokens: Vec<String> = word_tokens(text)
        .into_iter()
        .map(|(word, _)| word)
        .collect();
    tokens.join(" ")
}

/// The pairs of characters of text, which [`grams`] and [`pairs`] write.
struct Paired {
    /// The pairs of each run of text between whitespace. Query terms hold no
    /// whitespace, so a pair across whitespace is never searched; in a table
    /// row half the pairs are.
    runs: Vec<Vec<[char; 2]>>,
    /// The kanji pairs of each run that holds okurigana (取り消し as 取消),
    /// so the spelling without it finds the run. A run without okurigana is
    /// found by its characters as they are: its pairs would lengthen every
    /// passage and move the ranking of all of them.
    kanji: Vec<Vec<[char; 2]>>,
    /// The characters no pair begins with, in the order of their tokens. A
    /// query of one character finds them by themselves and the others by the
    /// pairs, as a prefix of their tokens: each character of a row a token
    /// of its own made a quarter of the index.
    singles: Vec<String>,
}

impl Paired {
    fn of(text: &str) -> Self {
        let text = &fold(text);
        let mut runs = vec![];
        let mut paired = BTreeSet::new();
        for chunk in text.split_whitespace() {
            let chars: Vec<char> = chunk.chars().collect();
            if chars.len() > 1 {
                runs.push(chars.windows(2).map(|pair| [pair[0], pair[1]]).collect());
                paired.extend(chars[..chars.len() - 1].iter().copied().map(kana));
            }
        }
        let kanji = text
            .split_whitespace()
            .flat_map(|chunk| chains(&chunk.chars().collect::<Vec<_>>()))
            .filter(|(_, bridged)| *bridged)
            .map(|(chain, _)| chain)
            .collect();
        let singles: BTreeSet<char> = text
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(kana)
            .filter(|c| !paired.contains(c))
            .collect();
        let mut singles: Vec<String> = singles
            .into_iter()
            .map(|c| encoded('u', &c.to_string()))
            .collect();
        singles.sort_unstable();
        Self {
            runs,
            kanji,
            singles,
        }
    }
}

/// The pairs of characters of text as tokens one after the other, for an
/// index that matches them as phrases: a break token stands between runs,
/// so that pairs on either side never read as adjacent.
pub(super) fn grams(text: &str) -> String {
    let paired = Paired::of(text);
    let mut out = String::with_capacity(12 * text.len());
    for (kind, runs) in [('g', &paired.runs), ('k', &paired.kanji)] {
        for run in runs {
            if !out.is_empty() {
                out.push_str(" b");
            }
            for pair in run {
                push_token(&mut out, kind, *pair);
            }
        }
    }
    for single in paired.singles {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&single);
    }
    out
}

/// The pairs of characters of text as tokens, each once, for an index that
/// keeps no positions ([`Atom::Pairs`] finds the pairs that follow one
/// another), and the number of pairs.
pub(super) fn pairs(text: &str) -> (String, usize) {
    let paired = Paired::of(text);
    let mut tokens = BTreeSet::new();
    for (kind, runs) in [('g', &paired.runs), ('k', &paired.kanji)] {
        for pair in runs.iter().flatten() {
            tokens.insert(encoded(kind, &pair.iter().collect::<String>()));
        }
    }
    tokens.extend(paired.singles);
    let count = paired.runs.iter().map(Vec::len).sum();
    (tokens.into_iter().collect::<Vec<_>>().join(" "), count)
}

pub(super) fn identifiers(text: &str) -> String {
    let ids: BTreeSet<_> = text
        .split(|c: char| !(c.is_ascii_alphanumeric() || "_./:-".contains(c)))
        .filter(|s| s.chars().any(|c| c.is_ascii_alphanumeric()))
        .collect();
    format!("\n{}\n", ids.into_iter().collect::<Vec<_>>().join("\n"))
}

/// How a text is asked whether it holds an expression of a query.
pub(super) enum Atom {
    /// Its row of `terms` matches the expression.
    Words(String),
    /// Its row of `pairs` holds every token of `tokens` (an FTS expression),
    /// and where they must follow one another (`apart`: they may be apart in
    /// a text that holds them all), the text holds `run`: the index keeps no
    /// positions. The times the text holds `run` weigh its cost.
    Pairs {
        tokens: String,
        run: Run,
        apart: bool,
    },
}

/// Characters that follow one another in a text, as its pairs of characters
/// in an index with positions would.
pub(super) enum Run {
    /// Folded characters, all within one run of text between whitespace.
    Chars(Vec<char>),
    /// Kanji pairs, one after the other in a run of kanji that holds
    /// okurigana (`k` pairs).
    Kanji(Vec<[char; 2]>),
}

impl Run {
    /// The times the text holds the run, as the positions of a phrase of
    /// its pairs in an index would count them, each start once.
    pub fn count(&self, text: &str) -> usize {
        let text = fold(text);
        match self {
            Run::Chars(chars) => {
                let wanted: Vec<char> = chars.iter().copied().map(kana).collect();
                text.split_whitespace()
                    .map(|run| {
                        let run: Vec<char> = run.chars().map(kana).collect();
                        run.windows(wanted.len())
                            .filter(|w| *w == wanted.as_slice())
                            .count()
                    })
                    .sum()
            }
            Run::Kanji(pairs) => text
                .split_whitespace()
                .flat_map(|run| chains(&run.chars().collect::<Vec<_>>()))
                .filter(|(_, bridged)| *bridged)
                .map(|(chain, _)| {
                    chain
                        .windows(pairs.len())
                        .filter(|w| *w == pairs.as_slice())
                        .count()
                })
                .sum(),
        }
    }
}

/// The tokens of `pairs`, which must all be held.
fn all_of(prefix: char, pairs: &[[char; 2]]) -> String {
    pairs
        .iter()
        .map(|pair| encoded(prefix, &pair.iter().collect::<String>()))
        .collect::<Vec<_>>()
        .join(" AND ")
}

pub(super) struct Query {
    pub expression: String,
    /// The expression of each term; all of them hold where `expression` does.
    pub terms: Vec<String>,
    /// The ways each term is held, each the expressions that must all hold:
    /// its words, which may be apart, or its pairs of characters one after
    /// the other. A term holds where one of its ways does.
    pub ways: Vec<Vec<Vec<String>>>,
    pub normalized: String,
    pub identifier: String,
    pub groups: Vec<Vec<String>>,
    /// The key of a query of one term, or nothing: text that holds it holds
    /// the query in another spelling.
    pub phrase_key: String,
    /// How the texts are asked for each expression of `ways`.
    pub atoms: BTreeMap<String, Atom>,
}

pub(super) fn dictionary(path: Option<&Path>) -> Result<Vec<Vec<String>>> {
    let dictionary = if let Some(path) = path {
        read(path, Some("search-synonyms"))?
    } else {
        serde_json::json!({"groups":[]})
    };
    array(&dictionary["groups"])?
        .iter()
        .map(|group| {
            array(group)?
                .iter()
                .map(|v| Ok(normalize(string(v)?)))
                .collect()
        })
        .collect()
}

impl Query {
    /// What the query is made of, to look for apart when nothing holds all
    /// of it: its terms, or the words of its one term ([`telling_words`]).
    /// Fewer than two parts are none: there is nothing to look for apart.
    pub fn parts(&self) -> Vec<String> {
        let mut parts: Vec<String> = if self.groups.len() > 1 {
            self.normalized
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        } else {
            telling_words(&self.normalized)
        };
        // A term of signs alone is no query.
        let mut seen = BTreeSet::new();
        parts.retain(|part| part.chars().any(char::is_alphanumeric) && seen.insert(part.clone()));
        if parts.len() < 2 {
            parts.clear();
        }
        parts
    }

    pub fn new(text: &str, dictionary: &[Vec<String>]) -> Result<Self> {
        let normalized = normalize(text);
        ensure!(
            !normalized.is_empty() && normalized.chars().count() <= MOST_QUERY,
            "search query must contain 1..{MOST_QUERY} characters"
        );
        ensure!(
            normalized.chars().any(char::is_alphanumeric),
            "search query must contain letters or numbers"
        );
        let mut groups = vec![];
        for term in normalized.split_whitespace() {
            let mut group = BTreeSet::from([term.to_owned()]);
            for synonyms in dictionary {
                if synonyms.iter().any(|s| s == term) {
                    group.extend(synonyms.iter().cloned());
                }
            }
            ensure!(
                group.len() <= 32,
                "too many synonyms for query term: {term}"
            );
            groups.push(group.into_iter().collect::<Vec<_>>());
        }
        ensure!(
            groups.len() <= MOST_TERMS,
            "search query exceeds {MOST_TERMS} terms"
        );
        let mut ways: Vec<Vec<Vec<String>>> = vec![];
        let mut atoms = BTreeMap::new();
        let terms: Vec<String> = groups
            .iter()
            .map(|group| {
                let mut held: Vec<Vec<String>> = vec![];
                let alternatives = group
                    .iter()
                    .map(|term| {
                        let folded = fold(term);
                        let chars: Vec<_> = folded.chars().collect();
                        // One character stands by itself or begins a pair:
                        // the pair's token begins with that of the character
                        // after `g`, and the `z` ends the character.
                        let (partial, atom) = if chars.len() == 1 {
                            let either = format!(
                                "({} OR {}*)",
                                encoded('u', &folded),
                                encoded('g', &folded)
                            );
                            (
                                format!("grams : {either}"),
                                Atom::Pairs {
                                    tokens: either,
                                    run: Run::Chars(chars.clone()),
                                    apart: false,
                                },
                            )
                        } else {
                            let pairs: Vec<[char; 2]> =
                                chars.windows(2).map(|p| [p[0], p[1]]).collect();
                            let phrase = pairs
                                .iter()
                                .map(|p| encoded('g', &p.iter().collect::<String>()))
                                .collect::<Vec<_>>()
                                .join(" ");
                            (
                                format!("grams : \"{phrase}\""),
                                Atom::Pairs {
                                    tokens: all_of('g', &pairs),
                                    run: Run::Chars(chars.clone()),
                                    apart: pairs.len() > 1,
                                },
                            )
                        };
                        atoms.insert(partial.clone(), atom);
                        let mut alternatives = vec![partial];
                        held.push(alternatives.clone());
                        // The parts of an identifier one after the other; the
                        // other words anywhere.
                        let mut phrases: Vec<String> = vec![];
                        for (word, joined) in word_tokens(term) {
                            match phrases.last_mut().filter(|_| joined) {
                                Some(phrase) => {
                                    phrase.push(' ');
                                    phrase.push_str(&word);
                                }
                                None => phrases.push(word),
                            }
                        }
                        if !phrases.is_empty() {
                            let segmented: Vec<String> = phrases
                                .iter()
                                .map(|phrase| format!("{{title body context}} : \"{phrase}\""))
                                .collect();
                            for phrase in &segmented {
                                atoms.insert(phrase.clone(), Atom::Words(phrase.clone()));
                            }
                            alternatives.insert(0, format!("({})", segmented.join(" AND ")));
                            held.push(segmented);
                        }
                        if let Some(pairs) = skeleton(&chars) {
                            // The word where it is written with okurigana,
                            // and without any when the term has some.
                            let phrase = |prefix| {
                                let pairs = pairs
                                    .iter()
                                    .map(|pair| encoded(prefix, &pair.iter().collect::<String>()))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                format!("grams : \"{pairs}\"")
                            };
                            let following = pairs.len() > 1;
                            atoms.insert(
                                phrase('k'),
                                Atom::Pairs {
                                    tokens: all_of('k', &pairs),
                                    run: Run::Kanji(pairs.clone()),
                                    apart: following,
                                },
                            );
                            alternatives.push(phrase('k'));
                            held.push(vec![phrase('k')]);
                            if chars.len() > pairs.len() + 1 {
                                // The kanji one after the other: the first of
                                // each pair and the last.
                                let kanji: Vec<char> = pairs
                                    .iter()
                                    .map(|pair| pair[0])
                                    .chain(pairs.last().map(|pair| pair[1]))
                                    .collect();
                                atoms.insert(
                                    phrase('g'),
                                    Atom::Pairs {
                                        tokens: all_of('g', &pairs),
                                        run: Run::Chars(kanji),
                                        apart: following,
                                    },
                                );
                                alternatives.push(phrase('g'));
                                held.push(vec![phrase('g')]);
                            }
                        }
                        if alternatives.len() == 1 {
                            alternatives.remove(0)
                        } else {
                            format!("({})", alternatives.join(" OR "))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" OR ");
                ways.push(held);
                format!("({alternatives})")
            })
            .collect();
        Ok(Self {
            expression: terms.join(" AND "),
            terms,
            ways,
            identifier: format!("\n{}\n", text.trim()),
            phrase_key: if groups.len() == 1 {
                term_key(&normalized)
            } else {
                String::new()
            },
            normalized,
            groups,
            atoms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tokens are each character's code point in hex and a z, after their
    /// kind, separated by spaces: pairs within each run of non-space text, a
    /// break between runs, then each character once in their order.
    #[test]
    fn tokens_spell_each_character_in_hex() {
        assert_eq!(encoded('g', "aあ"), "g61z3042z");
        assert_eq!(encoded('u', "😀"), "u1f600z");
        assert_eq!(encoded('u', " "), "u0z");
        assert_eq!(grams("ab cd e"), "g61z62z b g63z64z u62z u64z u65z");
        assert_eq!(grams("😀"), "u1f600z");
        assert_eq!(grams(" "), "");
        assert_eq!(
            words("TBL-00001  Ab"),
            "w74z62z6cz w30z30z30z30z31z w61z62z"
        );
        assert_eq!(normalize("  Ａ	 b  "), "a b");
    }

    #[test]
    fn a_query_parts_into_its_terms_or_the_words_of_its_one_term() {
        let parts = |text: &str| Query::new(text, &[]).unwrap().parts();
        assert_eq!(parts("受注 保持期間"), ["受注", "保持期間"]);
        assert_eq!(parts("\" OR *"), Vec::<String>::new());
        assert_eq!(parts("受注 * 受注 期限"), ["受注", "期限"]);
        // One term: its words, without those of one character or of
        // hiragana alone; an identifier is one word.
        assert_eq!(parts("EQ-9999"), Vec::<String>::new());
        assert_eq!(parts("受注"), Vec::<String>::new());
        let words = parts("受注はいつまで取り消せるか");
        assert!(words.contains(&"受注".to_owned()), "{words:?}");
        assert!(
            words
                .iter()
                .all(|word| word.chars().count() > 1 && !word.chars().all(hiragana))
        );
    }

    #[test]
    fn spellings_fold_to_one() {
        assert_eq!(
            fold("13ヶ月 3 カ所 数箇所 二個月"),
            "13か月 3 か所 数か所 二か月"
        );
        // Not a counter: no number before it, or nothing counted after it.
        assert_eq!(fold("アフリカ月間 3個 個所"), "アフリカ月間 3個 個所");
        assert_eq!(
            fold("プリンター サーバー室 ユーザー"),
            "プリンタ サーバ室 ユーザ"
        );
        assert_eq!(
            fold("キー コピー エラー サーバーレス"),
            "キー コピー エラー サーバーレス"
        );
        // Katakana and hiragana are one token.
        assert_eq!(words("アカ"), words("あか"));
        assert_eq!(grams("アカ"), grams("あか"));
    }

    #[test]
    fn identifiers_are_cut_where_letters_and_digits_meet() {
        assert_eq!(words("E005"), words("e-005"));
        assert_eq!(words("tls1.2"), words("TLS 1 2"));
        let joined: Vec<bool> = word_tokens("受注 SO-01417/a 完了 b")
            .into_iter()
            .map(|(_, joined)| joined)
            .collect();
        assert_eq!(joined, [false, false, true, true, false, false]);
    }

    #[test]
    fn kanji_pair_across_the_okurigana_of_a_word() {
        let pairs = |text: &str| {
            chains(&text.chars().collect::<Vec<_>>())
                .into_iter()
                .map(|(pairs, _)| pairs)
                .collect::<Vec<_>>()
        };
        assert_eq!(pairs("取り消し"), [[['取', '消']]]);
        let bridged = |text: &str| chains(&text.chars().collect::<Vec<_>>())[0].1;
        assert!(bridged("受注取り消し") && !bridged("受注取消"));
        assert_eq!(
            pairs("受注取消"),
            [vec![['受', '注'], ['注', '取'], ['取', '消']]]
        );
        // A particle, two hiragana or anything else ends the run.
        assert_eq!(
            pairs("受注の取消を行って出荷"),
            [[['受', '注']], [['取', '消']], [['出', '荷']]]
        );
        let word = |text: &str| skeleton(&text.chars().collect::<Vec<_>>()).is_some();
        for text in ["取り消し", "取消し", "取消", "引き当てる", "先入れ先出し"]
        {
            assert!(word(text), "{text}");
        }
        for text in [
            "出荷する",
            "受注の取消",
            "受注a取消",
            "お取消",
            "消し",
            "取消api",
        ] {
            assert!(!word(text), "{text}");
        }
        assert_eq!(term_key("取り消し"), "取消");
        assert_eq!(term_key("EQ-0401"), "EQ0401");
        assert!(holds("受注を取り消す", "取消"));
        assert!(holds("あかでん", &term_key("アカデン")));
        assert!(holds("eq_0401 13 か月", "x\neq0401"));
        assert!(holds("eq_0401 13 か月", &term_key("13ヶ月")));
        assert!(!holds("受注の取消", "受注取消"));
        assert!(!holds("受注", ""));
    }
}
