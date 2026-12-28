//! What an edit changes of a text written in several formats. The text
//! between two changes keeps its own format when it is found again in the new
//! text, so that an edit of two places is written as two.
use std::ops::Range;

/// The stretches of other formats an edit of one line looks for in the new
/// text, the longest first: each is looked up once in the line, whose length
/// alone then decides the time.
const KEPT: usize = 64;

/// One place an edit changes: the bytes `old` of the text before become the
/// bytes `new` of the text after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub old: Range<usize>,
    pub new: Range<usize>,
    /// The same change as far left as text repeated around it lets it sit,
    /// where that is another place.
    pub left: Option<(Range<usize>, Range<usize>)>,
}

/// The byte range of `before` that `after` replaces, found by matching the
/// longest common prefix first (`prefix_first`) or the longest common suffix first.
pub fn changed_range(before: &str, after: &str, prefix_first: bool) -> (usize, usize) {
    let common_prefix = |a: &str, b: &str| -> usize {
        a.chars()
            .zip(b.chars())
            .take_while(|(x, y)| x == y)
            .map(|(x, _)| x.len_utf8())
            .sum()
    };
    let common_suffix = |a: &str, b: &str| -> usize {
        a.chars()
            .rev()
            .zip(b.chars().rev())
            .take_while(|(x, y)| x == y)
            .map(|(x, _)| x.len_utf8())
            .sum()
    };
    if prefix_first {
        let prefix = common_prefix(before, after);
        let suffix = common_suffix(&before[prefix..], &after[prefix..]);
        (prefix, before.len() - suffix)
    } else {
        let suffix = common_suffix(before, after);
        let prefix = common_prefix(
            &before[..before.len() - suffix],
            &after[..after.len() - suffix],
        );
        (prefix, before.len() - suffix)
    }
}

/// The changes that make `before` the text `after`, in order and apart.
/// `units` are the stretches of `before` written in one format each, in order
/// and side by side over all of it: one that stands whole between two changes
/// and is found once in what replaces them stays as it is, and so do the
/// line breaks when the new text has as many.
pub fn changes(before: &str, after: &str, units: &[Range<usize>]) -> Vec<Change> {
    let Some(whole) = change(before, after, 0..before.len(), 0..after.len()) else {
        return vec![];
    };
    let first = units.partition_point(|unit| unit.end <= whole.old.start);
    let touched = units[first..].partition_point(|unit| unit.start < whole.old.end);
    let units = &units[first..first + touched];
    if units.len() < 2 {
        return vec![whole];
    }
    // The lines of the two, where they have as many.
    let lines = |text: &str, range: &Range<usize>| -> Vec<Range<usize>> {
        let mut start = range.start;
        let mut lines: Vec<Range<usize>> = text[range.clone()]
            .match_indices('\n')
            .map(|(at, _)| {
                let end = range.start + at;
                std::mem::replace(&mut start, end + 1)..end
            })
            .collect();
        lines.push(start..range.end);
        lines
    };
    let (old, new) = (lines(before, &whole.old), lines(after, &whole.new));
    let lines: Vec<(Range<usize>, Range<usize>)> = if old.len() == new.len() {
        old.into_iter().zip(new).collect()
    } else {
        vec![(whole.old, whole.new)]
    };
    let mut changes = vec![];
    let mut next = 0;
    for (old, new) in lines {
        while next < units.len() && units[next].start < old.start {
            next += 1;
        }
        let mut inside: Vec<&Range<usize>> = units[next..]
            .iter()
            .take_while(|unit| unit.end <= old.end)
            .filter(|unit| !unit.is_empty())
            .collect();
        if inside.len() > KEPT {
            inside.sort_by_key(|unit| std::cmp::Reverse(unit.len()));
            inside.truncate(KEPT);
            inside.sort_by_key(|unit| unit.start);
        }
        // The change up to `old_end` and `new_end`, and on from there.
        let (mut old_from, mut new_from) = (old.start, new.start);
        for unit in inside {
            let text = &before[unit.clone()];
            if once(&before[old.clone()], text).is_none() {
                continue;
            }
            let Some(at) = once(&after[new.clone()], text).map(|at| new.start + at) else {
                continue;
            };
            if at < new_from {
                continue;
            }
            changes.extend(change(before, after, old_from..unit.start, new_from..at));
            (old_from, new_from) = (unit.end, at + unit.len());
        }
        changes.extend(change(before, after, old_from..old.end, new_from..new.end));
    }
    changes
}

/// Where `text` holds `part`, if it does once.
fn once(text: &str, part: &str) -> Option<usize> {
    let at = text.find(part)?;
    let next = at + part.chars().next().map_or(1, char::len_utf8);
    text[next..].find(part).is_none().then_some(at)
}

/// What changes when `old` of `before` becomes `new` of `after`, less what
/// the two begin and end with alike; none when they are the same.
fn change(before: &str, after: &str, old: Range<usize>, new: Range<usize>) -> Option<Change> {
    let (from, to) = (&before[old.clone()], &after[new.clone()]);
    let placed = |prefix_first: bool| {
        let (start, end) = changed_range(from, to, prefix_first);
        (
            old.start + start..old.start + end,
            new.start + start..new.end - (from.len() - end),
        )
    };
    let (at, by) = placed(true);
    if at.is_empty() && by.is_empty() {
        return None;
    }
    let left = placed(false);
    Some(Change {
        left: (left.0 != at).then_some(left),
        old: at,
        new: by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The changes of a text written in `formats`, as the old and new texts.
    fn between(formats: &[&str], after: &str) -> Vec<(String, String)> {
        let before = formats.concat();
        let mut end = 0;
        let units: Vec<Range<usize>> = formats
            .iter()
            .map(|text| {
                let start = end;
                end += text.len();
                start..end
            })
            .collect();
        let changes = changes(&before, after, &units);
        // Made in the text before, they give the text after.
        let mut made = before.clone();
        for change in changes.iter().rev() {
            made.replace_range(change.old.clone(), &after[change.new.clone()]);
        }
        assert_eq!(made, after);
        changes
            .iter()
            .map(|c| {
                (
                    before[c.old.clone()].to_owned(),
                    after[c.new.clone()].to_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn a_format_between_two_changes_is_kept_where_its_text_is_found_once() {
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        assert_eq!(
            between(
                &["これは", "重要な", "説明です。"],
                "これが重要な記述です。"
            ),
            pairs(&[("は", "が"), ("説明", "記述")])
        );
        // Text of one format is one change, as is a format that changes too.
        assert_eq!(
            between(&["これは重要な説明です。"], "これが重要な記述です。"),
            pairs(&[("は重要な説明", "が重要な記述")])
        );
        assert_eq!(
            between(&["これは", "重要な", "説明"], "これが大切な記述"),
            pairs(&[("は重要な説明", "が大切な記述")])
        );
        // Found twice, which of the two it is remains open.
        assert_eq!(
            between(&["甲", "項", "乙"], "丙項丁項戊"),
            pairs(&[("甲項乙", "丙項丁項戊")])
        );
        // Lines stay apart where the new text has as many.
        assert_eq!(
            between(&["一", "\n", "二", "\n", "三"], "壱\n二\n参"),
            pairs(&[("一", "壱"), ("三", "参")])
        );
        assert_eq!(
            between(&["一", "\n", "二", "\n", "三"], "壱\n参"),
            pairs(&[("一\n二\n三", "壱\n参")])
        );
        assert!(between(&["一", "二"], "一二").is_empty());
        assert_eq!(
            between(&["ab", "CD"], "xCDy"),
            pairs(&[("ab", "x"), ("", "y")])
        );
    }
}
