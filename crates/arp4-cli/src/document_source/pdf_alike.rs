//! The characters a PDF names for a glyph that are not the letters the page
//! is read as.
//!
//! A producer that makes the ToUnicode map of a font from its glyphs, as
//! Chromium does, names the character that stands for the glyph, not the
//! letters the writer typed: the ligature ﬁ (U+FB01) for the f and the i
//! of "specification", which no search for the word finds; a radical
//! (U+2F8F ⾏) for the ideograph written like it (U+884C 行), which one
//! glyph draws and the radical stands first among its characters; the
//! bracket turned for a line written downwards (U+FE35 ︵) for the bracket
//! of full width;
//! the shape an Arabic letter takes in its place in a word for the letter.
//!
//! The blocks of these characters hold forms of glyphs, not letters a text
//! is written with: Alphabetic Presentation Forms (the Latin ligatures and
//! the Hebrew forms), Arabic Presentation Forms A and B, Vertical Forms,
//! CJK Compatibility Forms, and the radicals. A character of them is read
//! as what Unicode says it stands for (its compatibility decomposition, or
//! the ideograph of a radical), and what is written back is written with
//! the character the map knows where it does not know the letters.
//!
//! Characters whose other form a writer may mean are left as they are:
//! fullwidth and halfwidth letters, circled and squared ones, superscripts,
//! compatibility ideographs (which names tell apart) and the minus sign.

use std::collections::BTreeMap;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

/// The blocks of forms of glyphs read as what they stand for.
const FORMS: [std::ops::RangeInclusive<u32>; 5] = [
    // Alphabetic Presentation Forms.
    0xFB00..=0xFB4F,
    // Arabic Presentation Forms-A.
    0xFB50..=0xFDFF,
    // Vertical Forms.
    0xFE10..=0xFE19,
    // CJK Compatibility Forms.
    0xFE30..=0xFE4F,
    // Arabic Presentation Forms-B, without the byte order mark after it.
    0xFE70..=0xFEFC,
];

/// The ideographs of the CJK Radicals Supplement (U+2E81..U+2EF3), from
/// EquivalentUnifiedIdeograph.txt of the Unicode Character Database
/// (version 18.0.0). The Kangxi radicals (U+2F00..U+2FD5) are told by their
/// compatibility decompositions. U+2E80 and U+2E9A have none.
#[rustfmt::skip]
const SUPPLEMENT: [(u32, u32); 114] = [
    (0x2E81, 0x5382), (0x2E82, 0x4E5B), (0x2E83, 0x4E5A), (0x2E84, 0x4E59), (0x2E85, 0x4EBB), (0x2E86, 0x5182),
    (0x2E87, 0x20628), (0x2E88, 0x5200), (0x2E89, 0x5202), (0x2E8A, 0x535C), (0x2E8B, 0x353E), (0x2E8C, 0x5C0F),
    (0x2E8D, 0x5C0F), (0x2E8E, 0x5140), (0x2E8F, 0x5C23), (0x2E90, 0x5C22), (0x2E91, 0x21BC2), (0x2E92, 0x5DF3),
    (0x2E93, 0x5E7A), (0x2E94, 0x5F51), (0x2E95, 0x2B739), (0x2E96, 0x5FC4), (0x2E97, 0x5FC3), (0x2E98, 0x624C),
    (0x2E99, 0x6535), (0x2E9B, 0x65E1), (0x2E9C, 0x65E5), (0x2E9D, 0x6708), (0x2E9E, 0x6B7A), (0x2E9F, 0x6BCD),
    (0x2EA0, 0x6C11), (0x2EA1, 0x6C35), (0x2EA2, 0x6C3A), (0x2EA3, 0x706C), (0x2EA4, 0x722B), (0x2EA5, 0x722B),
    (0x2EA6, 0x4E2C), (0x2EA7, 0x725B), (0x2EA8, 0x72AD), (0x2EA9, 0x738B), (0x2EAA, 0x24D14), (0x2EAB, 0x76EE),
    (0x2EAC, 0x793A), (0x2EAD, 0x793B), (0x2EAE, 0x25AD7), (0x2EAF, 0x7CF9), (0x2EB0, 0x7E9F), (0x2EB1, 0x7F53),
    (0x2EB2, 0x7F52), (0x2EB3, 0x34C1), (0x2EB4, 0x5197), (0x2EB5, 0x2626B), (0x2EB6, 0x7F8A), (0x2EB7, 0x2634C),
    (0x2EB8, 0x2634B), (0x2EB9, 0x8002), (0x2EBA, 0x8080), (0x2EBB, 0x807F), (0x2EBC, 0x8089), (0x2EBD, 0x26951),
    (0x2EBE, 0x8279), (0x2EBF, 0x8279), (0x2EC0, 0x8279), (0x2EC1, 0x864E), (0x2EC2, 0x8864), (0x2EC3, 0x8980),
    (0x2EC4, 0x897F), (0x2EC5, 0x89C1), (0x2EC6, 0x89D2), (0x2EC7, 0x278B2), (0x2EC8, 0x8BA0), (0x2EC9, 0x8D1D),
    (0x2ECA, 0x27FB7), (0x2ECB, 0x8F66), (0x2ECC, 0x8FB6), (0x2ECD, 0x8FB6), (0x2ECE, 0x8FB6), (0x2ECF, 0x9091),
    (0x2ED0, 0x9485), (0x2ED1, 0x9577), (0x2ED2, 0x9578), (0x2ED3, 0x957F), (0x2ED4, 0x95E8), (0x2ED5, 0x28E0F),
    (0x2ED6, 0x961D), (0x2ED7, 0x96E8), (0x2ED8, 0x9752), (0x2ED9, 0x97E6), (0x2EDA, 0x9875), (0x2EDB, 0x98CE),
    (0x2EDC, 0x98DE), (0x2EDD, 0x98DF), (0x2EDE, 0x2967F), (0x2EDF, 0x98E0), (0x2EE0, 0x9963), (0x2EE1, 0x29810),
    (0x2EE2, 0x9A6C), (0x2EE3, 0x9AA8), (0x2EE4, 0x9B3C), (0x2EE5, 0x9C7C), (0x2EE6, 0x9E1F), (0x2EE7, 0x5364),
    (0x2EE8, 0x9EA6), (0x2EE9, 0x9EC4), (0x2EEA, 0x9EFE), (0x2EEB, 0x6589), (0x2EEC, 0x9F50), (0x2EED, 0x6B6F),
    (0x2EEE, 0x9F7F), (0x2EEF, 0x7ADC), (0x2EF0, 0x9F99), (0x2EF1, 0x9F9C), (0x2EF2, 0x4E80), (0x2EF3, 0x9F9F),
];

/// The radicals Japanese fonts draw with another ideograph than the one the
/// Unicode Character Database names: ⼾ with 戸 (not 戶) and ⿊ with 黒 (not
/// 黑), and three parts of characters with the forms Japanese uses (Meiryo,
/// Yu Gothic, MS Gothic, MS Mincho and BIZ UDGothic agree).
const JAPANESE: [(u32, u32); 5] = [
    (0x2F3E, 0x6238),
    (0x2FCA, 0x9ED2),
    (0x2E97, 0x38FA),
    (0x2EAB, 0x7F52),
    (0x2ECF, 0x961D),
];

/// The first and the last radical.
const RADICALS: std::ops::RangeInclusive<u32> = 0x2E80..=0x2FD5;

/// The ideograph a radical stands for, as fonts with kana (`japanese`) or
/// others draw it; any other character, and a radical without one, as it is.
fn ideograph(c: char, japanese: bool) -> char {
    let code = c as u32;
    if !RADICALS.contains(&code) {
        return c;
    }
    let found = |table: &[(u32, u32)]| {
        table
            .iter()
            .find(|(radical, _)| *radical == code)
            .and_then(|(_, ideograph)| char::from_u32(*ideograph))
    };
    if japanese && let Some(ideograph) = found(&JAPANESE) {
        return ideograph;
    }
    if code >= 0x2F00 {
        // One character for every Kangxi radical.
        return std::iter::once(c).nfkc().next().unwrap_or(c);
    }
    found(&SUPPLEMENT).unwrap_or(c)
}

/// What the character `c` a map names is read as: the letters a form of a
/// glyph stands for, the ideograph of a radical (as fonts with kana,
/// `japanese`, or others draw it), and any other character itself.
pub(super) fn read(c: char, japanese: bool) -> String {
    let code = c as u32;
    if RADICALS.contains(&code) {
        return ideograph(c, japanese).to_string();
    }
    if FORMS.iter().any(|block| block.contains(&code)) {
        // The marks turned for a line written downwards are those of text
        // written in full width, where Unicode names the narrow ones.
        let turned = (0xFE10..=0xFE4F).contains(&code);
        let letters: String = std::iter::once(c)
            .nfkc()
            .map(|letter| match letter {
                '!'..='~' if turned => char::from_u32(letter as u32 + 0xFEE0).unwrap_or(letter),
                _ => letter,
            })
            .collect();
        // A form that stands for a mark alone is written after a space.
        if !letters.trim().is_empty() {
            return letters;
        }
    }
    c.to_string()
}

/// The characters a map may name for the letters `text` begins with: each
/// with how many characters of `text` it stands for, those that stand for
/// most first.
pub(super) fn named(text: &str, japanese: bool) -> Vec<(usize, char)> {
    static NAMES: OnceLock<[BTreeMap<String, Vec<char>>; 2]> = OnceLock::new();
    let names = &NAMES.get_or_init(|| {
        [false, true].map(|japanese| {
            let mut names: BTreeMap<String, Vec<char>> = BTreeMap::new();
            let blocks = std::iter::once(RADICALS).chain(FORMS);
            for c in blocks.flatten().filter_map(char::from_u32) {
                let letters = read(c, japanese);
                if letters != c.to_string() {
                    names.entry(letters).or_default().push(c);
                }
            }
            names
        })
    })[usize::from(japanese)];
    // The longest any of them stands for is the eighteen letters of U+FDFA.
    let ends: Vec<usize> = text
        .char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .take(18)
        .collect();
    ends.iter()
        .enumerate()
        .rev()
        .filter_map(|(taken, end)| Some((taken + 1, names.get(&text[..*end])?)))
        .flat_map(|(taken, named)| named.iter().map(move |c| (taken, *c)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{ideograph, named, read};

    /// The characters a map may name for the whole of `text`.
    fn radicals(c: char, japanese: bool) -> impl Iterator<Item = char> {
        named(&c.to_string(), japanese)
            .into_iter()
            .map(|(_, named)| named)
    }

    #[test]
    fn a_form_of_a_glyph_is_read_as_the_letters_it_stands_for() {
        for (form, letters) in [
            ('ﬁ', "fi"),
            ('ﬂ', "fl"),
            ('ﬀ', "ff"),
            ('ﬃ', "ffi"),
            ('ﬄ', "ffl"),
            ('ﬆ', "st"),
            // Brackets and marks turned for a line written downwards.
            ('︵', "（"),
            ('︓', "："),
            ('﹁', "「"),
            ('︑', "、"),
            // The shapes of Arabic letters in a word, and two written as one.
            ('ﺏ', "ب"),
            ('ﻻ', "لا"),
            // A Hebrew letter written wide.
            ('ﬡ', "א"),
            ('⾏', "行"),
        ] {
            assert_eq!(read(form, false), letters, "{form}");
        }
        // Forms a writer may mean, and letters, are read as they are.
        for c in ['Ａ', 'ｱ', '①', '㈱', '²', '−', '神', 'f', 'あ', '\u{FEFF}'] {
            assert_eq!(read(c, true), c.to_string());
        }
    }

    #[test]
    fn letters_are_written_with_the_form_that_stands_for_most_of_them() {
        assert_eq!(named("ffill", false), [(3, 'ﬃ'), (2, 'ﬀ')]);
        assert_eq!(named("fix", false), [(2, 'ﬁ')]);
        assert!(named("x", false).is_empty());
        // The bracket of a line written downwards, among the forms of one.
        assert!(named("（a", false).contains(&(1, '︵')));
        assert!(named("(a", false).is_empty());
        assert_eq!(named("لا", false).first().map(|(taken, _)| *taken), Some(2));
    }

    #[test]
    fn a_radical_is_the_ideograph_written_like_it() {
        // Kangxi radicals and those of the supplement, in any language.
        for (radical, wanted) in [
            ('⾏', '行'),
            ('⽰', '示'),
            ('⽂', '文'),
            ('⽇', '日'),
            ('⻘', '青'),
        ] {
            assert_eq!(ideograph(radical, false), wanted);
            assert_eq!(ideograph(radical, true), wanted);
        }
        // Japanese fonts draw two of them with the forms Japanese writes.
        assert_eq!(
            (ideograph('⼾', true), ideograph('⼾', false)),
            ('戸', '戶')
        );
        assert_eq!(
            (ideograph('⿊', true), ideograph('⿊', false)),
            ('黒', '黑')
        );
        // Other characters, and a radical no ideograph is written like, stay.
        for c in ['行', 'A', '⺀', '〇'] {
            assert_eq!(ideograph(c, true), c);
        }
        // Every radical of the tables gives a character that is no radical.
        for code in 0x2E81..=0x2FD5u32 {
            let radical = char::from_u32(code).unwrap();
            let read = ideograph(radical, false);
            assert!(read == radical || !(0x2E80..=0x2FD5).contains(&(read as u32)));
        }
    }

    #[test]
    fn an_ideograph_is_written_back_as_a_radical_that_stands_for_it() {
        assert_eq!(radicals('行', true).collect::<Vec<_>>(), ['⾏']);
        // 小 has a Kangxi radical and two of the supplement.
        assert_eq!(
            radicals('小', false).collect::<Vec<_>>(),
            ['⺌', '⺍', '⼩']
        );
        assert_eq!(radicals('戸', true).collect::<Vec<_>>(), ['⼾']);
        assert_eq!(radicals('戸', false).count(), 0);
        assert_eq!(radicals('A', true).count(), 0);
    }
}
