//! The rows, columns and tables of a page, read from where it shows its
//! strings and rulings: a PDF page, and a picture whose words and lines
//! were read from its pixels.
//!
//! A page draws strings in the order its writer chose, a line often in
//! pieces and a table cell by cell or column by column. The strings are put
//! back together here: those along one line whose ends meet are one text,
//! the rulings that cross one another are a table whose cells hold the text
//! drawn inside them, text set in columns that share their lines is a table
//! without rulings, and columns that do not are read one after another. A
//! cell names the strings it is made of, so that an edit of its text is
//! written to the strings it changes.
//!
//! Where a page says which of its strings are one paragraph (as a tagged
//! PDF does), they are one text however many lines and columns they take,
//! their lines joined as running text is. Paragraphs side by side on a
//! line are then cells, however close they stand. A table the page names by
//! its rows and cells is that table where the page does not rule it; where
//! it does, the rulings show it as it is drawn.
use super::PdfPath;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

/// A string as the page shows it: where it starts (`x`, and `y` of its
/// baseline, in points from the page's top left), how far it runs, its
/// size, whether it is written left to right along a level line, and
/// whether the page draws it invisibly, as the text read from a scanned
/// page is laid over its image. `unit` names the paragraph the page says
/// the string is of, if it says.
pub(crate) struct Shown<'a> {
    pub text: &'a str,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub size: f64,
    pub upright: bool,
    pub invisible: bool,
    pub unit: Option<usize>,
}

/// A table a page names by its rows and their cells, with the header rows
/// it names (none when it names none).
pub(crate) struct Marked {
    pub rows: Vec<Vec<MarkedCell>>,
    pub header_rows: usize,
}

/// A cell of a [`Marked`] table: the units of its text, and the columns and
/// rows it spans.
pub(crate) struct MarkedCell {
    pub units: Vec<usize>,
    pub columns: usize,
    pub rows: usize,
}

/// A string of a cell's text, by its index among the page's strings, and
/// what the cell's text has before it: nothing, a space where the page
/// leaves a gap, or a line break where it starts a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub string: usize,
    pub before: &'static str,
}

/// A cell of the page's sheet, at its 1-based column and row.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub column: u32,
    pub row: u32,
    pub pieces: Vec<Piece>,
    /// The colour the page fills the cell with, as a number from 1 that
    /// cells of one colour on the page share; 0 when it fills it with none.
    pub fill: u32,
    /// Whether the cell is one of a table the page rules.
    pub ruled: bool,
}

/// The sheet of a page: its cells by row and column, the ranges its merged
/// cells span and its tables as an extraction records them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub cells: Vec<Cell>,
    pub merges: Vec<String>,
    pub tables: Vec<Value>,
    /// Where each of `tables` lies on the page, `[x0, y0, x1, y1]`.
    pub table_bounds: Vec<[f64; 4]>,
}

/// The widest gap, in sizes of the text, between strings of one text.
const TEXT_GAP: f64 = 1.8;
/// That gap between the lines a page draws between rows without ruling
/// their columns.
const FRAMED_TEXT_GAP: f64 = 1.0;
/// The gap, in sizes of the text, from which strings are a space apart.
const SPACE_GAP: f64 = 0.18;
/// That gap where one of the strings is written without spaces: programs
/// set Japanese a quarter of its size apart from the letters and digits
/// beside it, which is no space.
const MIXED_SPACE_GAP: f64 = 0.6;
/// How far apart rulings and their ends may be and still meet.
const MEET: f64 = 3.0;
/// The thickest line that is a ruling rather than an area.
const THICK: f64 = 3.0;
/// The share of a grid its closed cells cover from which it is a table
/// beyond doubt.
const SURE: f64 = 0.6;
/// The most lines of a page gaps running down between columns are looked
/// for among.
const MAX_RIVER_LINES: usize = 5_000;
/// The most rulings a page's tables are looked for among.
const MAX_RULES: usize = 20_000;
/// The most columns a table may have, as a sheet has.
const MAX_COLUMNS: usize = 16_000;

/// The text `pieces` make of the strings `text` gives.
pub fn composed<'a>(pieces: &[Piece], text: impl Fn(usize) -> &'a str) -> String {
    let mut out = String::new();
    for piece in pieces {
        out.push_str(piece.before);
        out.push_str(text(piece.string));
    }
    out
}

/// The new text of each string that an edit of a cell to `after` changes.
/// What the edit replaces is found as the characters between the longest
/// unchanged start and end, less the strings between two places that change
/// (see [`crate::text_changes`]); the first string each place touches takes
/// the new characters, as typing over a selection does. The spaces and line breaks
/// between strings come from where the page places them, so an edit that
/// would change them is refused.
pub fn distribute<'a>(
    pieces: &[Piece],
    text: impl Fn(usize) -> &'a str,
    after: &str,
) -> Result<BTreeMap<usize, String>> {
    let before = composed(pieces, &text);
    let mut changes = BTreeMap::new();
    if before == after {
        return Ok(changes);
    }
    let mut units = vec![];
    let mut offset = 0;
    for piece in pieces {
        for part in [piece.before, text(piece.string)] {
            units.push(offset..offset + part.len());
            offset += part.len();
        }
    }
    let edits = crate::text_changes::changes(&before, after, &units);
    // The first edit not past the strings read, and whether a string took
    // its new characters.
    let (mut next, mut taken) = (0, false);
    let mut texts: Vec<String> = vec![];
    for (piece, own) in pieces.iter().zip(units.iter().skip(1).step_by(2)) {
        let shown = text(piece.string);
        let mut new = String::new();
        let mut at = own.start;
        while let Some(edit) = edits.get(next) {
            let (start, end) = (edit.old.start, edit.old.end);
            let touched = if start == end {
                !taken && own.start <= start && start <= own.end
            } else {
                own.start < end && start < own.end
            };
            if touched {
                new.push_str(&shown[at - own.start..start.max(at) - own.start]);
                if !taken {
                    new.push_str(&after[edit.new.clone()]);
                    taken = true;
                }
                at = end.clamp(at, own.end);
            }
            // An edit that ends in this string is done with it.
            if end > own.end || (!taken && start >= own.end) {
                break;
            }
            (next, taken) = (next + 1, false);
        }
        new.push_str(&shown[at - own.start..]);
        if new != shown {
            changes.insert(piece.string, new.clone());
        }
        texts.push(new);
    }
    let mut written = String::new();
    for (piece, text) in pieces.iter().zip(&texts) {
        written.push_str(piece.before);
        written.push_str(text);
    }
    ensure!(
        written == after,
        "the edit changes a space or line break that is not a character of the PDF but where the page places its strings ({before:?} is drawn as {} strings); keep the spaces and line breaks between them, or edit it in a PDF editor",
        pieces.len()
    );
    Ok(changes)
}

/// A string that shows characters, by its index, with its extent along its
/// line.
#[derive(Clone, Copy, Debug)]
struct Word {
    string: usize,
    x0: f64,
    x1: f64,
    y: f64,
    size: f64,
    upright: bool,
}

/// Strings that are one text: those of one line, or of the lines of a
/// paragraph. `y` is its first baseline and `last` its last.
#[derive(Clone, Debug)]
struct Fragment {
    pieces: Vec<Piece>,
    x0: f64,
    x1: f64,
    y: f64,
    last: f64,
    size: f64,
}

impl Fragment {
    fn top(&self) -> f64 {
        self.y - 0.8 * self.size
    }
    fn bottom(&self) -> f64 {
        self.last + 0.2 * self.size
    }
}

/// Whether `c` is written without spaces between words, as Japanese and
/// Chinese are.
pub(crate) fn unspaced(c: char) -> bool {
    matches!(u32::from(c),
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

/// What stands between two strings of a line `gap` apart.
fn separator(previous: &str, next: &str, gap: f64, size: f64) -> &'static str {
    let (Some(last), Some(first)) = (previous.chars().next_back(), next.chars().next()) else {
        return "";
    };
    let least = match (unspaced(last), unspaced(first)) {
        (true, true) => return "",
        (false, false) => SPACE_GAP,
        _ => MIXED_SPACE_GAP,
    };
    if gap <= least * size || last.is_whitespace() || first.is_whitespace() {
        ""
    } else {
        " "
    }
}

/// `words` as lines, top to bottom, each left to right: strings whose
/// baselines are within a third of their size are of one line. A string
/// that is turned is a line of its own.
fn lines(mut words: Vec<Word>) -> Vec<Vec<Word>> {
    words.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x0.total_cmp(&b.x0)));
    let mut out: Vec<Vec<Word>> = vec![];
    for word in words {
        match out.last_mut() {
            Some(line)
                if word.upright
                    && line[0].upright
                    && word.y - line[0].y <= 0.3 * word.size.min(line[0].size).max(1.0) =>
            {
                line.push(word);
            }
            _ => out.push(vec![word]),
        }
    }
    for line in &mut out {
        line.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    }
    out
}

/// The texts of a `line`: one for each run of strings that are all shown or
/// all invisible, and when `split` no further apart than [`TEXT_GAP`], so
/// that the text laid invisibly over what a page shows is read apart from
/// it. The strings of only spaces
/// that a text starts or ends with are not of it, as a program writes one
/// after a paragraph; a text of nothing else is none.
fn fragments(line: &[Word], shown: &[Shown<'_>], split: bool) -> Vec<Fragment> {
    fragments_apart(line, shown, split.then_some(TEXT_GAP))
}

/// [`fragments`] of strings no further apart than `gap` sizes of the text,
/// or however far apart when none is given.
fn fragments_apart(line: &[Word], shown: &[Shown<'_>], gap: Option<f64>) -> Vec<Fragment> {
    let blank = |piece: &Piece| shown[piece.string].text.trim().is_empty();
    let mut out = spaced_fragments(line, shown, gap);
    for fragment in &mut out {
        let keep = fragment.pieces.iter().position(|p| !blank(p));
        fragment
            .pieces
            .drain(..keep.unwrap_or(fragment.pieces.len()));
        while fragment.pieces.last().is_some_and(blank) {
            fragment.pieces.pop();
        }
        if let Some(first) = fragment.pieces.first_mut() {
            first.before = "";
        }
        // The text reaches as far as the strings left of it do.
        let reach = |pick: fn(&Word) -> f64| {
            fragment
                .pieces
                .iter()
                .filter_map(|piece| line.iter().find(|word| word.string == piece.string))
                .map(pick)
        };
        fragment.x0 = reach(|word| word.x0).fold(fragment.x1, f64::min);
        fragment.x1 = reach(|word| word.x1).fold(fragment.x0, f64::max);
    }
    out.retain(|fragment| !fragment.pieces.is_empty());
    out
}

/// [`fragments`] with the strings of only spaces at their ends.
fn spaced_fragments(line: &[Word], shown: &[Shown<'_>], gap: Option<f64>) -> Vec<Fragment> {
    let mut out: Vec<Fragment> = vec![];
    let mut previous: Option<&Word> = None;
    for word in line {
        let text = shown[word.string].text;
        match (out.last_mut(), previous) {
            (Some(fragment), Some(last))
                if shown[word.string].invisible == shown[last.string].invisible
                    && gap.is_none_or(|gap| {
                        word.x0 - fragment.x1 <= gap * word.size.max(last.size)
                    }) =>
            {
                fragment.pieces.push(Piece {
                    string: word.string,
                    before: separator(
                        shown[last.string].text,
                        text,
                        word.x0 - fragment.x1,
                        word.size.max(last.size),
                    ),
                });
                fragment.x1 = fragment.x1.max(word.x1);
                fragment.size = fragment.size.max(word.size);
            }
            _ => out.push(Fragment {
                pieces: vec![Piece {
                    string: word.string,
                    before: "",
                }],
                x0: word.x0,
                x1: word.x1,
                y: word.y,
                last: word.y,
                size: word.size,
            }),
        }
        previous = Some(word);
    }
    out
}

/// The pieces of the `texts` of one cell: top to bottom, a line break
/// between them, and a space between texts of one line.
fn cell_pieces(mut texts: Vec<Fragment>) -> Vec<Piece> {
    texts.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x0.total_cmp(&b.x0)));
    let mut pieces: Vec<Piece> = vec![];
    let mut previous: Option<(f64, f64, f64)> = None;
    for text in texts {
        let first = pieces.len();
        pieces.extend(text.pieces);
        if let Some((y, last, size)) = previous {
            let beside = y == last && text.y - y <= 0.3 * size.min(text.size);
            pieces[first].before = if beside { " " } else { "\n" };
        }
        previous = Some((text.y, text.last, text.size));
    }
    pieces
}

/// The pieces of the `texts` of a ruled cell that reaches from `left` to
/// `right`: its lines top to bottom, a line wrapped at the edge of the cell
/// joined to the next as running text is ([`paragraph`]) and a line break
/// after one that was ended. Lines that start one under another leave as
/// much of the cell free on the right as on the left; lines set otherwise
/// are taken to run up to the ruling. Paragraphs the page names are kept
/// as they are, a line break between them.
fn ruled_cell(mut texts: Vec<Fragment>, shown: &[Shown<'_>], left: f64, right: f64) -> Vec<Piece> {
    if texts.iter().any(|text| text.y != text.last) {
        return cell_pieces(texts);
    }
    texts.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x0.total_cmp(&b.x0)));
    let mut lines: Vec<Fragment> = vec![];
    for text in texts {
        match lines.last_mut() {
            Some(line) if text.y - line.y <= 0.3 * text.size.min(line.size) => {
                let first = line.pieces.len();
                line.pieces.extend(text.pieces);
                line.pieces[first].before = " ";
                line.x1 = line.x1.max(text.x1);
            }
            _ => lines.push(text),
        }
    }
    let Some(first) = lines.first() else {
        return vec![];
    };
    let inset = first.x0 - left;
    let flush = lines
        .iter()
        .all(|line| (line.x0 - first.x0).abs() <= 0.25 * line.size);
    let right = if flush && (0.0..=1.5 * first.size).contains(&inset) {
        right - inset
    } else {
        right
    };
    paragraph(lines, shown, Some(right)).pieces
}

/// The texts of the lines `words` make, each line one text.
fn line_texts(words: Vec<Word>, shown: &[Shown<'_>]) -> Vec<Fragment> {
    lines(words)
        .iter()
        .flat_map(|line| fragments(line, shown, false))
        .collect()
}

/// The lines of the `words` of a paragraph, in the order the page draws
/// them, which is the order they are read in: a string at another height
/// than the one before it begins a line, unless it stands a little higher
/// or lower to its right, as an index does. A paragraph that runs on into
/// the next column goes back up the page to the right of what it has
/// drawn, where sorting its lines by height would mix the columns. Lines
/// drawn back up the page elsewhere were not drawn in the order they are
/// read: they are then taken top to bottom.
fn drawn_lines(words: Vec<Word>, shown: &[Shown<'_>]) -> Vec<Fragment> {
    let mut lines: Vec<Vec<Word>> = vec![];
    for word in &words {
        let same = lines.last().is_some_and(|line| {
            let (first, last) = (line[0], line[line.len() - 1]);
            let apart = (word.y - first.y).abs();
            word.upright
                && first.upright
                && (apart <= 0.3 * word.size.min(first.size).max(1.0)
                    || (apart <= 0.6 * word.size.max(first.size) && word.x0 >= last.x0))
        });
        match lines.last_mut() {
            Some(line) if same => line.push(*word),
            _ => lines.push(vec![*word]),
        }
    }
    // How far right the column being drawn reaches.
    let mut reach = f64::MIN;
    for (i, line) in lines.iter().enumerate() {
        let left = line.iter().map(|word| word.x0).fold(f64::MAX, f64::min);
        if i > 0 && line[0].y < lines[i - 1][0].y - 0.5 * line[0].size {
            if left < reach {
                return line_texts(words, shown);
            }
            reach = f64::MIN;
        }
        reach = line.iter().map(|word| word.x1).fold(reach, f64::max);
    }
    lines
        .iter_mut()
        .flat_map(|line| {
            line.sort_by(|a, b| a.x0.total_cmp(&b.x0));
            fragments(line, shown, false)
        })
        .collect()
}

/// How many characters a line that ends in `ends` would have had to take
/// to run on with the first word of `next`: up to the first space, with the
/// space before it where both are letters written with spaces; of what is
/// written without spaces a character, with the marks after it that begin
/// no line (a comma, a closing bracket), and after an opening bracket, which
/// ends none, the character it opens.
fn first_word(ends: Option<char>, next: &str) -> f64 {
    let closes = |c: &char| {
        matches!(
            c,
            '、' | '。'
                | '，'
                | '．'
                | '・'
                | '：'
                | '；'
                | '？'
                | '！'
                | 'ー'
                | '々'
                | '）'
                | '］'
                | '｝'
                | '」'
                | '』'
                | '】'
                | '〕'
                | '〉'
                | '》'
                | ','
                | '.'
                | ')'
                | ']'
        )
    };
    let opens = |c: char| {
        matches!(
            c,
            '（' | '［' | '｛' | '「' | '『' | '【' | '〔' | '〈' | '《'
        )
    };
    let mut chars = next.chars();
    match chars.next() {
        None => 0.0,
        Some(c) if unspaced(c) => {
            let opened = usize::from(opens(c) && chars.clone().next().is_some());
            (1 + opened + chars.skip(opened).take_while(closes).count()) as f64
        }
        Some(c) => {
            let word = 1 + chars.take_while(|c| !c.is_whitespace()).count();
            let apart =
                ends.is_some_and(|e| !e.is_whitespace() && !unspaced(e)) && !c.is_whitespace();
            (word + usize::from(apart)) as f64
        }
    }
}

/// The one text of the `lines` of a paragraph (at least one), which may
/// run as far as `right`, or as far as the longest line of its column when
/// none is given. A line that the first word of the next would not have
/// fitted on was wrapped, as was one the paragraph leaves for the next
/// column: the two are joined as running text is, with a space where one
/// ends and the next begins in letters written with spaces, and nothing
/// otherwise. A line with room for it was ended: a line break follows it.
/// Lines of a character each are text written downwards.
fn paragraph(lines: Vec<Fragment>, shown: &[Shown<'_>], right: Option<f64>) -> Fragment {
    // The column each line is of: a line higher up the page than the one
    // before it begins another. How far the lines of each column run.
    let mut column = 0;
    let mut reaches: Vec<f64> = vec![f64::MIN];
    let columns: Vec<usize> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            if i > 0 && line.y < lines[i - 1].y - 0.5 * line.size {
                column += 1;
                reaches.push(f64::MIN);
            }
            reaches[column] = reaches[column].max(line.x1);
            column
        })
        .collect();
    let text = |line: &Fragment| composed(&line.pieces, |i| shown[i].text);
    let down = lines.len() > 1 && lines.iter().all(|line| text(line).chars().count() == 1);
    let mut lines = lines.into_iter().zip(columns);
    let (mut whole, mut before) = lines.next().expect("a line of the paragraph");
    // How far the last line joined runs, and its last character.
    let mut reach = whole.x1;
    for (line, column) in lines {
        let right = right.unwrap_or(reaches[before]);
        let onward = column != before;
        before = column;
        let ends = whole
            .pieces
            .last()
            .and_then(|piece| shown[piece.string].text.chars().next_back());
        let next = text(&line);
        let begins = next.chars().next();
        let wide =
            (line.x1 - line.x0) * first_word(ends, &next) / next.chars().count().max(1) as f64;
        let wrapped = down || onward || reach + wide > right - 0.5 * line.size;
        let apart = ends.zip(begins).is_some_and(|(a, b)| {
            !a.is_whitespace()
                && !b.is_whitespace()
                && !matches!(a, '-' | '_' | '/')
                && !unspaced(a)
                && !unspaced(b)
        });
        let first = whole.pieces.len();
        whole.pieces.extend(line.pieces);
        whole.pieces[first].before = match (wrapped, apart && !down) {
            (false, _) => "\n",
            (true, true) => " ",
            (true, false) => "",
        };
        reach = line.x1;
        whole.x0 = whole.x0.min(line.x0);
        whole.x1 = whole.x1.max(line.x1);
        whole.y = whole.y.min(line.y);
        whole.last = whole.last.max(line.y);
        whole.size = whole.size.max(line.size);
    }
    whole
}

/// A straight line a page rules, level or upright: where it lies across its
/// direction and from where to where it runs along it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rule {
    pub level: bool,
    pub at: f64,
    pub from: f64,
    pub to: f64,
}

/// An area a page fills with a colour: where it lies, `[x0, y0, x1, y1]`,
/// and the colour as `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shade {
    pub bounds: [f64; 4],
    pub colour: u32,
}

/// The colour of the smallest of `shades` over a point, and 1 added to it:
/// 0 where none lies over it. Areas of `most` or more are a ground, not the
/// fill of a cell.
fn shade_at(shades: &[Shade], [x, y]: [f64; 2], most: f64) -> u32 {
    let area =
        |shade: &Shade| (shade.bounds[2] - shade.bounds[0]) * (shade.bounds[3] - shade.bounds[1]);
    shades
        .iter()
        .filter(|shade| {
            let [x0, y0, x1, y1] = shade.bounds;
            area(shade) < most && (x0..=x1).contains(&x) && (y0..=y1).contains(&y)
        })
        .min_by(|a, b| area(a).total_cmp(&area(b)))
        .map_or(0, |shade| shade.colour + 1)
}

/// A subpath of an outline: its points, whether it closes and whether it
/// curves.
pub(super) type Subpath = (Vec<(f64, f64)>, bool, bool);

/// The subpaths of an outline [`super::pdf_paths`] writes: their points,
/// whether they close and whether they curve.
pub(super) fn subpaths(outline: &str) -> Vec<Subpath> {
    let mut out: Vec<Subpath> = vec![];
    let mut rest = outline;
    while let Some(command) = rest.chars().next() {
        let end = rest[1..]
            .find(['M', 'L', 'C', 'Z'])
            .map_or(rest.len(), |i| i + 1);
        let points = rest[1..end].split(' ').filter_map(|point| {
            let (x, y) = point.split_once(',')?;
            Some((x.parse().ok()?, y.parse().ok()?))
        });
        match command {
            'M' => out.push((points.collect(), false, false)),
            'Z' => {
                if let Some(last) = out.last_mut() {
                    last.1 = true;
                }
            }
            command => {
                if let Some(last) = out.last_mut() {
                    last.0.extend(points);
                    last.2 |= command == 'C';
                }
            }
        }
        rest = &rest[end..];
    }
    out
}

/// The rulings and the filled areas among `paths`: the level and upright
/// edges of what is stroked and the filled rectangles as thin as a line are
/// rulings, the other filled rectangles areas. What is painted white is
/// neither.
pub(super) fn rulings(paths: &[PdfPath]) -> (Vec<Rule>, Vec<Shade>) {
    rulings_of(paths.iter())
}

/// The box `path` draws, `[x0, y0, x1, y1]`, when it draws one: a single
/// rectangle wider and higher than a line, as a shape of a figure is drawn.
/// The rulings of a table are lines and areas as thin as lines.
pub(super) fn boxed(path: &PdfPath) -> Option<[f64; 4]> {
    let [(points, ..)] = &subpaths(&path.outline)[..] else {
        return None;
    };
    let (x, y) = *points.first()?;
    let bounds = points.iter().fold([x, y, x, y], |b, (x, y)| {
        [b[0].min(*x), b[1].min(*y), b[2].max(*x), b[3].max(*y)]
    });
    (points.len() >= 4
        && (bounds[2] - bounds[0]).min(bounds[3] - bounds[1]) > THICK
        && points.iter().all(|(x, y)| {
            ((x - bounds[0]).abs() < 0.3 || (x - bounds[2]).abs() < 0.3)
                && ((y - bounds[1]).abs() < 0.3 || (y - bounds[3]).abs() < 0.3)
        }))
    .then_some(bounds)
}

/// The tables of a page that are tables beyond doubt, by where each lies:
/// rulings drawn as lines (not the boxes of a figure) whose closed cells
/// cover them, with text in four or more cells of two or more columns and
/// rows. A figure drawn against one is not of it.
pub(super) fn sure_tables(shown: &[Shown<'_>], paths: &[PdfPath]) -> Vec<[f64; 4]> {
    if paths.is_empty() {
        return vec![];
    }
    let (rules, _) = rulings_of(paths.iter().filter(|path| boxed(path).is_none()));
    lattices(rules)
        .into_iter()
        .filter(|lattice| {
            let held: std::collections::BTreeSet<usize> = shown
                .iter()
                .filter(|s| !s.text.trim().is_empty())
                .filter_map(|s| {
                    let size = if s.size > 0.0 { s.size } else { 10.0 };
                    let x = s.x + (0.25 * size).min(s.width.max(0.0) / 2.0);
                    lattice.region_at(x, s.y - 0.3 * size)
                })
                .collect();
            lattice.closed >= SURE
                && lattice.columns() >= 2
                && lattice.ys.len() >= 3
                && held.len() >= 4
        })
        .map(|lattice| {
            [
                lattice.xs[0],
                lattice.ys[0],
                lattice.xs[lattice.xs.len() - 1],
                lattice.ys[lattice.ys.len() - 1],
            ]
        })
        .collect()
}

fn rulings_of<'a>(paths: impl Iterator<Item = &'a PdfPath>) -> (Vec<Rule>, Vec<Shade>) {
    let (rules, shades, _) = painted(paths);
    (rules, shades)
}

/// The colour of a page nothing is painted on.
const GROUND: u32 = 0xFF_FFFF;
/// The most filled areas of a page the edges between colours are looked
/// for among, and the most cells of the grid their sides make.
const MAX_AREAS: usize = 1_500;
const MAX_AREA_CELLS: usize = 4_000_000;
/// The widest strip of ground between two filled areas that is a gap
/// between two cells rather than room for text.
const GUTTER: f64 = 8.0;
/// How far from a filled area, in sizes of the text, a text on one of its
/// lines is of the same rows.
const BESIDE: f64 = 2.5;
/// The widest strip between two areas of one colour that is not seen.
const HAIR: f64 = 0.75;

/// The rulings and the filled areas among `paths` ([`rulings`]), and the
/// edges the page shows without drawing a line: where one colour ends
/// against another, or against the ground of the page. Cells filled each as
/// a box of its own, a gap between them, show their sides this way; the gap
/// is one edge, along its middle.
///
/// What is painted in the colour of what lies under it is not seen: a white
/// line on the page is none, a white line over a filled area is a ruling.
fn painted<'a>(paths: impl Iterator<Item = &'a PdfPath>) -> (Vec<Rule>, Vec<Shade>, Vec<Rule>) {
    let mut rules = vec![];
    let mut shades = vec![];
    // Every filled rectangle in the order it is painted, the white ones
    // too, and the white lines with how many areas were painted before each
    // and half their width.
    let mut areas: Vec<Shade> = vec![];
    let mut pale: Vec<(Rule, usize, f64)> = vec![];
    let colour = |color: &Option<String>| {
        color
            .as_deref()
            .map(|c| u32::from_str_radix(c, 16).unwrap_or(0))
    };
    for path in paths {
        let (stroke, fill) = (colour(&path.stroke), colour(&path.fill));
        if stroke.is_none() && fill.is_none() {
            continue;
        }
        for (points, closed, curved) in subpaths(&path.outline) {
            if curved || points.len() < 2 {
                continue;
            }
            if let Some(stroke) = stroke {
                let closing = closed.then(|| (points[points.len() - 1], points[0]));
                for (a, b) in points
                    .windows(2)
                    .map(|pair| (pair[0], pair[1]))
                    .chain(closing)
                {
                    let (dx, dy) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
                    let rule = if dy <= 0.6 && dx >= 2.0 {
                        Rule {
                            level: true,
                            at: (a.1 + b.1) / 2.0,
                            from: a.0.min(b.0),
                            to: a.0.max(b.0),
                        }
                    } else if dx <= 0.6 && dy >= 2.0 {
                        Rule {
                            level: false,
                            at: (a.0 + b.0) / 2.0,
                            from: a.1.min(b.1),
                            to: a.1.max(b.1),
                        }
                    } else {
                        continue;
                    };
                    if stroke == GROUND {
                        pale.push((rule, areas.len(), path.width.max(0.0) / 2.0));
                    } else {
                        rules.push(rule);
                    }
                }
            }
            if let Some(fill) = fill {
                let fold = |pick: fn(&(f64, f64)) -> f64| {
                    points
                        .iter()
                        .map(pick)
                        .fold((f64::MAX, f64::MIN), |(low, high), v| {
                            (low.min(v), high.max(v))
                        })
                };
                let ((x0, x1), (y0, y1)) = (fold(|p| p.0), fold(|p| p.1));
                let cornered = points.iter().all(|(x, y)| {
                    ((x - x0).abs() < 0.3 || (x - x1).abs() < 0.3)
                        && ((y - y0).abs() < 0.3 || (y - y1).abs() < 0.3)
                });
                let (wide, high) = (x1 - x0, y1 - y0);
                if !cornered {
                    continue;
                }
                let rule = if high <= THICK && wide >= 2.0 && wide >= 2.0 * high {
                    Some((
                        Rule {
                            level: true,
                            at: (y0 + y1) / 2.0,
                            from: x0,
                            to: x1,
                        },
                        high / 2.0,
                    ))
                } else if wide <= THICK && high >= 2.0 && high >= 2.0 * wide {
                    Some((
                        Rule {
                            level: false,
                            at: (x0 + x1) / 2.0,
                            from: y0,
                            to: y1,
                        },
                        wide / 2.0,
                    ))
                } else {
                    None
                };
                match rule {
                    Some((rule, half)) if fill == GROUND => pale.push((rule, areas.len(), half)),
                    Some((rule, _)) => rules.push(rule),
                    None if wide > THICK && high > THICK => {
                        let shade = Shade {
                            bounds: [x0, y0, x1, y1],
                            colour: fill,
                        };
                        areas.push(shade);
                        if fill != GROUND {
                            shades.push(shade);
                        }
                    }
                    None => {}
                }
            }
        }
    }
    // A white line is seen where it lies over a colour, on either side of
    // its middle: one drawn along the side two filled cells share lies
    // over both.
    let under = |[x, y]: [f64; 2], before: usize| {
        areas[..before.min(areas.len())]
            .iter()
            .rev()
            .find(|area| {
                let [x0, y0, x1, y1] = area.bounds;
                (x0..=x1).contains(&x) && (y0..=y1).contains(&y)
            })
            .map_or(GROUND, |area| area.colour)
    };
    if areas.iter().any(|area| area.colour != GROUND) {
        for (rule, before, half) in pale {
            let (middle, aside) = ((rule.from + rule.to) / 2.0, half + 0.7);
            let seen = [-aside, aside].into_iter().any(|by| {
                let at = if rule.level {
                    [middle, rule.at + by]
                } else {
                    [rule.at + by, middle]
                };
                under(at, before) != GROUND
            });
            if seen {
                rules.push(rule);
            }
        }
    }
    let edges = edges_of(&areas);
    (rules, shades, edges)
}

/// The edges between the colours `areas` leave the page in, painted one
/// over another in their order ([`painted`]).
fn edges_of(areas: &[Shade]) -> Vec<Rule> {
    if areas.len() > MAX_AREAS || areas.iter().all(|area| area.colour == GROUND) {
        return vec![];
    }
    // The sides of the areas part the page into a grid; each of its cells
    // has the colour of the last area painted over it.
    let sides = |pick: fn(&Shade) -> [f64; 2]| {
        let mut all: Vec<f64> = areas.iter().flat_map(pick).collect();
        all.sort_by(f64::total_cmp);
        all.dedup_by(|b, a| *b - *a < 0.3);
        all
    };
    let xs = sides(|area| [area.bounds[0], area.bounds[2]]);
    let ys = sides(|area| [area.bounds[1], area.bounds[3]]);
    let (columns, rows) = (xs.len() - 1, ys.len() - 1);
    if columns == 0 || rows == 0 || columns * rows > MAX_AREA_CELLS {
        return vec![];
    }
    let at = |lines: &[f64], v: f64| lines.partition_point(|l| *l < v - 0.3).min(lines.len() - 1);
    let mut grid = vec![GROUND; columns * rows];
    let mut budget = 8 * MAX_AREA_CELLS;
    for area in areas {
        let [x0, y0, x1, y1] = area.bounds;
        let (c0, c1, r0, r1) = (at(&xs, x0), at(&xs, x1), at(&ys, y0), at(&ys, y1));
        let cells = (c1 - c0) * (r1 - r0);
        if cells > budget {
            return vec![];
        }
        budget -= cells;
        for row in r0..r1 {
            grid[row * columns + c0..row * columns + c1].fill(area.colour);
        }
    }
    // A strip too thin to be seen between two cells of one colour is of
    // that colour: programs fill a column cell by cell, and their sides do
    // not always meet.
    for column in 1..columns.saturating_sub(1) {
        if xs[column + 1] - xs[column] < HAIR {
            for row in 0..rows {
                let here = row * columns + column;
                if grid[here - 1] == grid[here + 1] {
                    grid[here] = grid[here - 1];
                }
            }
        }
    }
    for row in 1..rows.saturating_sub(1) {
        if ys[row + 1] - ys[row] < HAIR {
            for column in 0..columns {
                let here = row * columns + column;
                if grid[here - columns] == grid[here + columns] {
                    grid[here] = grid[here - columns];
                }
            }
        }
    }
    // An edge with the colours before and after it; `level` edges lie
    // between rows.
    struct Edge {
        rule: Rule,
        before: bool,
        after: bool,
        used: bool,
    }
    let mut edges: Vec<Edge> = vec![];
    let colour = |column: isize, row: isize| {
        if column < 0 || row < 0 || column >= columns as isize || row >= rows as isize {
            GROUND
        } else {
            grid[row as usize * columns + column as usize]
        }
    };
    for level in [false, true] {
        let (lines, along) = if level { (&ys, &xs) } else { (&xs, &ys) };
        for (line, at) in lines.iter().enumerate() {
            let mut open: Option<(usize, bool, bool)> = None;
            for step in 0..=along.len() - 1 {
                let pair = (step + 1 < along.len()).then(|| {
                    let (i, j) = (line as isize, step as isize);
                    if level {
                        (colour(j, i - 1), colour(j, i))
                    } else {
                        (colour(i - 1, j), colour(i, j))
                    }
                });
                let here = pair
                    .filter(|(a, b)| a != b)
                    .map(|(a, b)| (a != GROUND, b != GROUND));
                match (open, here) {
                    (Some((_, a, b)), Some(kind)) if (a, b) == kind => {}
                    _ => {
                        if let Some((from, before, after)) = open.take()
                            && along[step] - along[from] >= 2.0
                        {
                            edges.push(Edge {
                                rule: Rule {
                                    level,
                                    at: *at,
                                    from: along[from],
                                    to: along[step],
                                },
                                before,
                                after,
                                used: false,
                            });
                        }
                        open = here.map(|(a, b)| (step, a, b));
                    }
                }
            }
        }
    }
    // The two sides of a gap between two filled cells are one edge along
    // its middle.
    let mut out = vec![];
    for i in 0..edges.len() {
        if edges[i].used || !(edges[i].before && !edges[i].after) {
            continue;
        }
        let first = edges[i].rule;
        let across = (0..edges.len())
            .filter(|j| {
                let (other, rule) = (&edges[*j], edges[*j].rule);
                let both = rule.to.min(first.to) - rule.from.max(first.from);
                !other.used
                    && rule.level == first.level
                    && !other.before
                    && other.after
                    && rule.at > first.at
                    && rule.at - first.at <= GUTTER
                    && both >= 0.5 * (rule.to - rule.from).min(first.to - first.from)
            })
            .min_by(|a, b| edges[*a].rule.at.total_cmp(&edges[*b].rule.at));
        if let Some(j) = across {
            let other = edges[j].rule;
            out.push(Rule {
                level: first.level,
                at: (first.at + other.at) / 2.0,
                from: first.from.min(other.from),
                to: first.to.max(other.to),
            });
            edges[i].used = true;
            edges[j].used = true;
        }
    }
    out.extend(edges.iter().filter(|edge| !edge.used).map(|edge| edge.rule));
    out
}

/// The edges of `edges` ([`painted`]) that rule cells where the rulings
/// `rules` do not: a table whose lines close its cells is ruled by them, and
/// what its cells are filled with rules nothing more; elsewhere the edges
/// are rulings where, with the lines, they part both columns and rows from
/// one another. Rows shaded in stripes part no columns and columns tinted
/// in bands no rows: they show part of a table, which its texts tell
/// ([`frames`], [`unruled`]).
///
/// Two cells filled alike that touch show no edge between them, so a cell
/// such edges leave whole over columns is not thereby merged: where its
/// texts stand on both sides of the edge between those columns, as `shown`
/// has them, it is parted there.
pub(crate) fn ruling_edges(rules: &[Rule], edges: Vec<Rule>, shown: &[Shown<'_>]) -> Vec<Rule> {
    if edges.is_empty() {
        return edges;
    }
    let bounds = |lattice: &Lattice| {
        [
            lattice.xs[0],
            lattice.ys[0],
            lattice.xs[lattice.xs.len() - 1],
            lattice.ys[lattice.ys.len() - 1],
        ]
    };
    let within = |edge: &Rule, areas: &[[f64; 4]]| {
        let b = if edge.level {
            [edge.from, edge.at, edge.to, edge.at]
        } else {
            [edge.at, edge.from, edge.at, edge.to]
        };
        areas.iter().any(|t| {
            b[0] >= t[0] - MEET && b[1] >= t[1] - MEET && b[2] <= t[2] + MEET && b[3] <= t[3] + MEET
        })
    };
    // Whether a text stands beside the area on a line that runs through
    // it, as near as the next column of a table would: the rows of the
    // table go on beyond what is filled.
    let beside = |b: &[f64; 4]| {
        shown.iter().any(|s| {
            let size = if s.size > 0.0 { s.size } else { 10.0 };
            let (x0, x1, y) = (s.x, s.x + s.width.max(0.0), s.y - 0.3 * size);
            !s.text.trim().is_empty()
                && s.upright
                && (b[1]..=b[3]).contains(&y)
                && ((x1 <= b[0] + MEET && b[0] - x1 <= BESIDE * size)
                    || (x0 >= b[2] - MEET && x0 - b[2] <= BESIDE * size))
        })
    };
    let drawn: Vec<[f64; 4]> = lattices(rules.to_vec())
        .iter()
        .filter(|lattice| lattice.closed >= SURE)
        .map(bounds)
        .collect();
    let edges: Vec<Rule> = edges
        .into_iter()
        .filter(|edge| !within(edge, &drawn))
        .collect();
    let told: Vec<[f64; 4]> = lattices(rules.iter().chain(&edges).copied().collect())
        .iter()
        .filter(|lattice| lattice.columns() >= 2 && lattice.ys.len() >= 3)
        .map(bounds)
        .filter(|b| !beside(b))
        .collect();
    let mut edges: Vec<Rule> = edges
        .into_iter()
        .filter(|edge| within(edge, &told))
        .collect();
    if edges.is_empty() {
        return edges;
    }
    let mut parted = vec![];
    for lattice in lattices(rules.iter().chain(&edges).copied().collect()) {
        if !edges.iter().any(|edge| within(edge, &[bounds(&lattice)])) {
            continue;
        }
        let mut held: Vec<Vec<Word>> = vec![vec![]; lattice.spans.len()];
        for (string, s) in shown.iter().enumerate() {
            if s.text.trim().is_empty() || !s.upright {
                continue;
            }
            let size = if s.size > 0.0 { s.size } else { 10.0 };
            let x1 = s.x + s.width.max(0.0);
            let at = [s.x + (0.25 * size).min((x1 - s.x) / 2.0), s.y - 0.3 * size];
            if let Some(region) = lattice.region_at(at[0], at[1]) {
                held[region].push(Word {
                    string,
                    x0: s.x,
                    x1,
                    y: s.y,
                    size,
                    upright: true,
                });
            }
        }
        for (region, words) in held.into_iter().enumerate() {
            let [c0, r0, c1, r1] = lattice.spans[region];
            if c0 == c1 || words.is_empty() {
                continue;
            }
            let rows = lines(words);
            for x in &lattice.xs[c0 + 1..=c1] {
                let crossed = rows
                    .iter()
                    .flatten()
                    .any(|word| word.x0 < *x && *x < word.x1);
                let apart = rows.iter().any(|row| {
                    row.windows(2).any(|pair| {
                        let size = pair[0].size.min(pair[1].size);
                        pair[0].x1 <= *x
                            && *x <= pair[1].x0
                            && pair[1].x0 - pair[0].x1 >= FRAMED_TEXT_GAP * size
                    })
                });
                if apart && !crossed {
                    parted.push(Rule {
                        level: false,
                        at: *x,
                        from: lattice.ys[r0],
                        to: lattice.ys[r1 + 1],
                    });
                }
            }
        }
    }
    edges.extend(parted);
    edges
}

/// How far apart two long rules along one line may end and still be one
/// line, drawn cell by cell.
const TOUCH: f64 = 1.5;
/// The longest stroke of a dashed line, in gaps [`MEET`] wide.
const DASH: f64 = 4.0;

/// `rules` of one direction with those along one line that meet or overlap
/// made one, as a dashed line or a line drawn cell by cell is. The strokes
/// of a dashed line are short and stand a gap apart; two long rules that
/// end a gap apart are the sides of two tables one over the other.
fn joined(mut rules: Vec<Rule>) -> Vec<Rule> {
    rules.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.from.total_cmp(&b.from)));
    let mut out: Vec<Rule> = vec![];
    // The rules of the line being gathered start at `first`.
    let mut first = 0;
    for rule in rules {
        if out.get(first).is_none_or(|start| rule.at - start.at > 1.5) {
            first = out.len();
            out.push(rule);
            continue;
        }
        match out[first..].iter_mut().find(|seen| {
            let short = (rule.to - rule.from).min(seen.to - seen.from) <= DASH * MEET;
            let gap = if short { MEET } else { TOUCH };
            rule.from <= seen.to + gap && seen.from <= rule.to + gap
        }) {
            Some(seen) => {
                seen.from = seen.from.min(rule.from);
                seen.to = seen.to.max(rule.to);
            }
            None => out.push(rule),
        }
    }
    out
}

/// `values` in order, those within [`MEET`] of the one before made one at
/// their mean.
fn clustered(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(f64::total_cmp);
    let mut out: Vec<(f64, usize)> = vec![];
    let mut last = f64::MIN;
    for value in values {
        match out.last_mut() {
            Some((sum, count)) if value - last <= MEET => {
                *sum += value;
                *count += 1;
            }
            _ => out.push((value, 1)),
        }
        last = value;
    }
    out.into_iter()
        .map(|(sum, count)| sum / count as f64)
        .collect()
}

/// A table: where it lies on the page, its columns and rows, and its cells
/// with the columns and rows each spans (from 0, both ends included).
#[derive(Clone, Debug)]
struct Table {
    /// Whether it is the text of a figure, row by row, rather than a table:
    /// it is laid out as one, and written as rows.
    plain: bool,
    bounds: [f64; 4],
    columns: usize,
    rows: usize,
    cells: Vec<([usize; 4], Vec<Piece>)>,
    /// The colour each of `cells` is filled with and 1 added to it, 0 for
    /// none ([`shade_at`]); empty when none is filled.
    fills: Vec<u32>,
    /// Whether rulings that cross draw its cells.
    ruled: bool,
    /// The merged cells it rules that hold no text, by what each spans: the
    /// boxes of a form still to be filled in.
    blanks: Vec<[usize; 4]>,
    /// The header rows the page tells, by tags or by a line under them;
    /// `None` when it tells none. Rows set apart by their fill are told by
    /// the fills of the cells, and read from them as those of a sheet are.
    header_rows: Option<usize>,
}

/// Rulings that cross one another: the lines of its columns and rows, and
/// the region of cells without a ruling between them that each cell of its
/// grid is of, with what each region spans.
struct Lattice {
    /// The share of the lattice its closed cells cover: those ruled along
    /// all of their outline. The cells of a table cover it; boxes joined by
    /// lines leave most of it open.
    closed: f64,
    xs: Vec<f64>,
    ys: Vec<f64>,
    region: Vec<usize>,
    spans: Vec<[usize; 4]>,
    /// Whether each region is ruled along all of its outline.
    shut: Vec<bool>,
    /// The strings in each region that no paragraph is said to hold, and
    /// the paragraphs in it.
    words: Vec<Vec<Word>>,
    texts: Vec<Vec<Fragment>>,
}

impl Lattice {
    fn columns(&self) -> usize {
        self.xs.len() - 1
    }

    /// The region at a point of the page, if the lattice covers it.
    fn region_at(&self, x: f64, y: f64) -> Option<usize> {
        let within = |lines: &[f64], v: f64| {
            (v >= lines[0] - 1.0 && v <= lines[lines.len() - 1] + 1.0)
                .then(|| lines.partition_point(|l| *l <= v).clamp(1, lines.len() - 1) - 1)
        };
        let (column, row) = (within(&self.xs, x)?, within(&self.ys, y)?);
        Some(self.region[row * self.columns() + column])
    }

    fn area(&self, region: usize) -> f64 {
        let [c0, r0, c1, r1] = self.spans[region];
        (self.xs[c1 + 1] - self.xs[c0]) * (self.ys[r1 + 1] - self.ys[r0])
    }
}

/// The lattices of `rules` ([`lattices_and_spare`]).
fn lattices(rules: Vec<Rule>) -> Vec<Lattice> {
    lattices_and_spare(rules).0
}

/// The lattices of `rules`: each set of level and upright rulings that
/// cross, where it rules more than one box. Also the rulings that cross too
/// few others to rule boxes, those along one line made one.
fn lattices_and_spare(rules: Vec<Rule>) -> (Vec<Lattice>, Vec<Rule>) {
    let (level, upright): (Vec<Rule>, Vec<Rule>) = rules.into_iter().partition(|r| r.level);
    let (level, upright) = (joined(level), joined(upright));
    if level.len() + upright.len() > MAX_RULES {
        return (vec![], vec![]);
    }
    let mut spare = vec![];
    // Rulings that cross are of one set.
    let mut parent: Vec<usize> = (0..level.len() + upright.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (h, across) in level.iter().enumerate() {
        for (v, down) in upright.iter().enumerate() {
            if across.from - MEET <= down.at
                && down.at <= across.to + MEET
                && down.from - MEET <= across.at
                && across.at <= down.to + MEET
            {
                let (a, b) = (root(&mut parent, h), root(&mut parent, level.len() + v));
                parent[a] = b;
            }
        }
    }
    let mut sets: BTreeMap<usize, (Vec<Rule>, Vec<Rule>)> = BTreeMap::new();
    for (i, rule) in level.iter().chain(&upright).enumerate() {
        let set = sets.entry(root(&mut parent, i)).or_default();
        if rule.level {
            set.0.push(*rule);
        } else {
            set.1.push(*rule);
        }
    }
    let mut out = vec![];
    for (level, upright) in sets.into_values() {
        let enough = (level.len() >= 2 && upright.len() >= 2)
            || (level.len() >= 3 && !upright.is_empty())
            || (upright.len() >= 3 && !level.is_empty());
        if !enough {
            spare.extend(level.into_iter().chain(upright));
            continue;
        }
        let xs = clustered(
            upright
                .iter()
                .map(|r| r.at)
                .chain(level.iter().flat_map(|r| [r.from, r.to]))
                .collect(),
        );
        let ys = clustered(
            level
                .iter()
                .map(|r| r.at)
                .chain(upright.iter().flat_map(|r| [r.from, r.to]))
                .collect(),
        );
        // A line of the grid inside it is one a ruling runs along. Where
        // only rulings end (one drawn in pieces, or read broken from a
        // picture), no cell is parted: such a line would join the cells
        // on either side of it into one.
        let along = |lines: Vec<f64>, rules: &[Rule]| -> Vec<f64> {
            let last = lines.len().saturating_sub(1);
            lines
                .iter()
                .enumerate()
                .filter(|(i, at)| {
                    *i == 0 || *i == last || rules.iter().any(|r| (r.at - **at).abs() <= MEET)
                })
                .map(|(_, at)| *at)
                .collect()
        };
        let (xs, ys) = (along(xs, &upright), along(ys, &level));
        if xs.len() < 2 || ys.len() < 2 || xs.len() > MAX_COLUMNS {
            continue;
        }
        let (columns, rows) = (xs.len() - 1, ys.len() - 1);
        // Whether a ruling of `rules` at `at` runs along most of `from..to`.
        let ruled = |rules: &[Rule], at: f64, from: f64, to: f64| {
            rules.iter().any(|r| {
                (r.at - at).abs() <= MEET && r.to.min(to) - r.from.max(from) >= 0.5 * (to - from)
            })
        };
        let mut cells: Vec<usize> = (0..columns * rows).collect();
        for row in 0..rows {
            for column in 0..columns {
                let here = row * columns + column;
                if column + 1 < columns && !ruled(&upright, xs[column + 1], ys[row], ys[row + 1]) {
                    let (a, b) = (root(&mut cells, here), root(&mut cells, here + 1));
                    cells[a] = b;
                }
                if row + 1 < rows && !ruled(&level, ys[row + 1], xs[column], xs[column + 1]) {
                    let (a, b) = (root(&mut cells, here), root(&mut cells, here + columns));
                    cells[a] = b;
                }
            }
        }
        // The regions in reading order, each by what it spans; one that is
        // not a rectangle is left as the cells of the grid.
        let mut extent: BTreeMap<usize, ([usize; 4], usize)> = BTreeMap::new();
        for here in 0..columns * rows {
            let (column, row) = (here % columns, here / columns);
            let (span, count) = extent
                .entry(root(&mut cells, here))
                .or_insert(([column, row, column, row], 0));
            *span = [
                span[0].min(column),
                span[1].min(row),
                span[2].max(column),
                span[3].max(row),
            ];
            *count += 1;
        }
        let mut region = vec![0; columns * rows];
        let mut spans = vec![];
        for here in 0..columns * rows {
            let (column, row) = (here % columns, here / columns);
            let set = root(&mut cells, here);
            let (span, count) = extent[&set];
            let whole = (span[2] - span[0] + 1) * (span[3] - span[1] + 1) == count;
            if !whole {
                region[here] = spans.len();
                spans.push([column, row, column, row]);
            } else if [column, row] == [span[0], span[1]] {
                for r in span[1]..=span[3] {
                    for c in span[0]..=span[2] {
                        region[r * columns + c] = spans.len();
                    }
                }
                spans.push(span);
            }
        }
        if spans.len() < 2 {
            continue;
        }
        // The sets of cells ruled along all of their outline: those at the
        // edge of the lattice have a ruling along it.
        let mut open = std::collections::BTreeSet::new();
        for here in 0..columns * rows {
            let (column, row) = (here % columns, here / columns);
            let across = |at: f64| ruled(&level, at, xs[column], xs[column + 1]);
            let down = |at: f64| ruled(&upright, at, ys[row], ys[row + 1]);
            if (column == 0 && !down(xs[0]))
                || (column + 1 == columns && !down(xs[columns]))
                || (row == 0 && !across(ys[0]))
                || (row + 1 == rows && !across(ys[rows]))
            {
                open.insert(root(&mut cells, here));
            }
        }
        let mut closed = 0.0;
        for here in 0..columns * rows {
            let (column, row) = (here % columns, here / columns);
            if !open.contains(&root(&mut cells, here)) {
                closed += (xs[column + 1] - xs[column]) * (ys[row + 1] - ys[row]);
            }
        }
        let whole = (xs[columns] - xs[0]) * (ys[rows] - ys[0]);
        let mut shut = vec![true; spans.len()];
        for here in 0..columns * rows {
            if open.contains(&root(&mut cells, here)) {
                shut[region[here]] = false;
            }
        }
        out.push(Lattice {
            closed: if whole > 0.0 { closed / whole } else { 0.0 },
            xs,
            ys,
            shut,
            region,
            words: vec![vec![]; spans.len()],
            texts: vec![vec![]; spans.len()],
            spans,
        });
    }
    (out, spare)
}

/// Rows a page sets apart without ruling their columns: by level rulings of
/// one length one under another, or by shading them in stripes.
struct Frame {
    /// Where it lies on the page, `[x0, y0, x1, y1]`.
    bounds: [f64; 4],
    /// The lines between its rows, top to bottom: the first is its top and
    /// the last its bottom.
    lines: Vec<f64>,
    /// Whether it is shaded in stripes, over or under which a row may
    /// stand unshaded.
    striped: bool,
}

/// The most areas stripes are looked for among.
const MAX_SHADES: usize = 4_000;

/// The frames `rules` and `shades` make outside the areas `taken` by tables
/// and figures: two or more level rulings that start and end together, and
/// two or more shaded rows as wide as one another. A row shaded cell by
/// cell is one shaded row; the edges of its cells that lie across are lines
/// between rows too, as those of a heading over two rows are.
fn frames(rules: &[Rule], shades: &[Shade], taken: &[[f64; 4]]) -> Vec<Frame> {
    let inside = |b: [f64; 4]| {
        taken.iter().any(|t| {
            b[0] >= t[0] - MEET && b[1] >= t[1] - MEET && b[2] <= t[2] + MEET && b[3] <= t[3] + MEET
        })
    };
    let mut out: Vec<Frame> = vec![];
    let mut groups: Vec<(f64, f64, Vec<f64>)> = vec![];
    for rule in rules
        .iter()
        .filter(|r| r.level && !inside([r.from, r.at, r.to, r.at]))
    {
        match groups
            .iter_mut()
            .find(|(from, to, _)| (from - rule.from).abs() <= MEET && (to - rule.to).abs() <= MEET)
        {
            Some((.., ats)) => ats.push(rule.at),
            None => groups.push((rule.from, rule.to, vec![rule.at])),
        }
    }
    for (from, to, ats) in groups {
        let lines = clustered(ats);
        if lines.len() >= 2 {
            out.push(Frame {
                bounds: [from, lines[0], to, lines[lines.len() - 1]],
                lines,
                striped: false,
            });
        }
    }
    let shades: Vec<[f64; 4]> = shades
        .iter()
        .map(|shade| shade.bounds)
        .filter(|bounds| !inside(*bounds))
        .collect();
    if shades.len() < 2 || shades.len() > MAX_SHADES {
        return out;
    }
    // Areas side by side that touch are one shaded row.
    let mut parent: Vec<usize> = (0..shades.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (i, a) in shades.iter().enumerate() {
        for (j, b) in shades.iter().enumerate().skip(i + 1) {
            let beside =
                a[3].min(b[3]) - a[1].max(b[1]) > 0.5 && a[0] <= b[2] + MEET && b[0] <= a[2] + MEET;
            if beside {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    let mut blocks: BTreeMap<usize, ([f64; 4], Vec<f64>)> = BTreeMap::new();
    for (i, shade) in shades.iter().enumerate() {
        let (bounds, edges) = blocks
            .entry(root(&mut parent, i))
            .or_insert((*shade, vec![]));
        *bounds = [
            bounds[0].min(shade[0]),
            bounds[1].min(shade[1]),
            bounds[2].max(shade[2]),
            bounds[3].max(shade[3]),
        ];
        edges.extend([shade[1], shade[3]]);
    }
    let mut stripes: Vec<([f64; 4], Vec<f64>, usize)> = vec![];
    for (bounds, edges) in blocks.into_values() {
        match stripes
            .iter_mut()
            .find(|(b, ..)| (b[0] - bounds[0]).abs() <= MEET && (b[2] - bounds[2]).abs() <= MEET)
        {
            Some((b, all, count)) => {
                (b[1], b[3]) = (b[1].min(bounds[1]), b[3].max(bounds[3]));
                all.extend(edges);
                *count += 1;
            }
            None => stripes.push((bounds, edges, 1)),
        }
    }
    for (bounds, edges, count) in stripes {
        let over = |frame: &Frame| {
            frame.bounds[0] < bounds[2]
                && bounds[0] < frame.bounds[2]
                && frame.bounds[1] < bounds[3]
                && bounds[1] < frame.bounds[3]
        };
        if count >= 2 && !out.iter().any(over) {
            out.push(Frame {
                bounds,
                lines: clustered(edges),
                striped: true,
            });
        }
    }
    out
}

/// The tables among `texts` that `frame` sets the rows of, each with the
/// texts of its cells taken from `texts`.
///
/// The parts between the lines of a frame that hold texts side by side are
/// rows of a table, and so is a part between them with one short text, a row
/// with one cell filled. Other parts hold what stands between tables ruled
/// alike: nothing, or a line of text. Each run of parts is a table when its
/// texts stand in columns ([`unruled`]), from its first line to its last and
/// as wide as the frame. Under the last stripe of rows shaded in stripes, and
/// over the first, a row of texts side by side is of the table as well.
fn framed(
    frame: &Frame,
    texts: &mut Vec<Fragment>,
    shown: &[Shown<'_>],
    shades: &[Shade],
) -> Vec<Table> {
    let mut lines = frame.lines.clone();
    let centre = |text: &Fragment| text.y - 0.3 * text.size;
    let within =
        |text: &Fragment| text.x0 >= frame.bounds[0] - MEET && text.x0 <= frame.bounds[2] + MEET;
    if frame.striped && lines.len() >= 3 {
        let pitch = median(
            lines.windows(2).map(|pair| pair[1] - pair[0]).collect(),
            0.0,
        );
        // Texts side by side on one line in the part beyond an end.
        let beside = |from: f64, to: f64| {
            let held: Vec<&Fragment> = texts
                .iter()
                .filter(|text| within(text) && (from..to).contains(&centre(text)))
                .collect();
            held.iter().any(|a| {
                held.iter()
                    .any(|b| a.x1 < b.x0 && (a.y - b.y).abs() <= 0.3 * a.size.min(b.size))
            })
        };
        let (top, bottom) = (lines[0], lines[lines.len() - 1]);
        if beside(bottom, bottom + 1.2 * pitch) {
            lines.push(bottom + 1.2 * pitch);
        }
        if beside(top - 1.2 * pitch, top) {
            lines.insert(0, top - 1.2 * pitch);
        }
    }
    let (top, bottom) = (lines[0], lines[lines.len() - 1]);
    // The texts of each part, by their index.
    let mut parts: Vec<Vec<usize>> = vec![vec![]; lines.len() - 1];
    for (i, text) in texts.iter().enumerate() {
        if within(text) && (top..bottom).contains(&centre(text)) {
            let part = lines.partition_point(|at| *at <= centre(text)) - 1;
            parts[part.min(lines.len() - 2)].push(i);
        }
    }
    // Whether a part holds texts side by side, and whether one short text.
    let beside = |part: &[usize]| {
        part.iter().any(|a| {
            part.iter().any(|b| {
                let (a, b) = (&texts[*a], &texts[*b]);
                a.x1 < b.x0 && (a.y - b.y).abs() <= 0.3 * a.size.min(b.size)
            })
        })
    };
    let high = median(
        (0..parts.len())
            .filter(|at| beside(&parts[*at]))
            .map(|at| lines[at + 1] - lines[at])
            .collect(),
        0.0,
    );
    let wide = frame.bounds[2] - frame.bounds[0];
    let row = |at: usize| {
        beside(&parts[at])
            || (frame.striped && !parts[at].is_empty())
            || (at > 0
                && at + 1 < parts.len()
                && lines[at + 1] - lines[at] <= 1.6 * high
                && matches!(&parts[at][..], [one] if texts[*one].x1 - texts[*one].x0 <= 0.5 * wide))
    };
    let mut tables = vec![];
    let mut taken = vec![false; texts.len()];
    let mut from = 0;
    while from < parts.len() {
        if !row(from) {
            from += 1;
            continue;
        }
        let mut to = from;
        while to + 1 < parts.len() && row(to + 1) {
            to += 1;
        }
        // The texts in columns: a new one where no text reaches across a
        // gap as wide as parts columns of a page.
        let mut held: Vec<usize> = parts[from..=to].iter().flatten().copied().collect();
        held.sort_by(|a, b| texts[*a].x0.total_cmp(&texts[*b].x0));
        let em = median(held.iter().map(|i| texts[*i].size).collect(), 10.0);
        let mut columns: Vec<Vec<Fragment>> = vec![];
        let mut reach = f64::MIN;
        for i in &held {
            if texts[*i].x0 - reach >= (0.8 * em).max(6.0) {
                columns.push(vec![]);
            }
            reach = reach.max(texts[*i].x1);
            columns
                .last_mut()
                .expect("a column")
                .push(texts[*i].clone());
        }
        let ruled = Some(&lines[from..=to + 1]);
        if let Columns::Table(mut table) = unruled(columns, shown, ruled, shades) {
            table.bounds = [frame.bounds[0], lines[from], frame.bounds[2], lines[to + 1]];
            tables.push(table);
            for i in held {
                taken[i] = true;
            }
        }
        from = to + 1;
    }
    let mut taken = taken.into_iter();
    texts.retain(|_| !taken.next().unwrap_or(false));
    tables
}

/// What a region of the page holds, in the order it is read.
enum Block {
    /// The texts of one line, left to right.
    Row(Vec<Fragment>),
    Table(Table),
}

/// Something laid out among others: a text or a ruled table.
#[derive(Clone)]
enum Item {
    Text(Fragment),
    Table(usize),
}

struct Free<'a> {
    tables: &'a [Table],
    shown: &'a [Shown<'a>],
    out: Vec<Block>,
}

/// The median of `values`, or `default` of none.
fn median(mut values: Vec<f64>, default: f64) -> f64 {
    if values.is_empty() {
        return default;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

impl Free<'_> {
    fn bounds(&self, item: &Item) -> [f64; 4] {
        match item {
            Item::Text(f) => [f.x0, f.top(), f.x1, f.bottom()],
            Item::Table(t) => self.tables[*t].bounds,
        }
    }

    /// `items` in groups along an axis (`low` and `high` give an item's
    /// extent on it), a new group where nothing reaches across a gap of
    /// `least` or more. Also the gaps between what follows one another.
    fn cut(
        &self,
        mut items: Vec<Item>,
        low: usize,
        high: usize,
        least: impl Fn(&[f64]) -> f64,
    ) -> Vec<Vec<Item>> {
        items.sort_by(|a, b| self.bounds(a)[low].total_cmp(&self.bounds(b)[low]));
        let mut reach = f64::MIN;
        let mut gaps = vec![];
        for item in &items {
            let bounds = self.bounds(item);
            if reach > f64::MIN {
                gaps.push(bounds[low] - reach);
            }
            reach = reach.max(bounds[high]);
        }
        let least = least(&gaps);
        let mut groups: Vec<Vec<Item>> = vec![];
        for (i, item) in items.into_iter().enumerate() {
            if i == 0 || gaps[i - 1] >= least {
                groups.push(vec![]);
            }
            groups.last_mut().unwrap().push(item);
        }
        groups
    }

    /// Lays out `items` that hold tables side by side: what stands over
    /// them, then each table with the texts set over and under it alone
    /// (its title and its notes), left to right, then the rest.
    /// A text across the tables, as a paragraph over them, parts no gap
    /// between them and is of none. The items back when no tables stand
    /// side by side.
    fn beside(&mut self, items: Vec<Item>) -> Option<Vec<Item>> {
        let table = |item: &Item| match item {
            Item::Table(t) if !self.tables[*t].plain => Some(self.tables[*t].bounds),
            _ => None,
        };
        let apart = |a: [f64; 4], b: [f64; 4]| {
            let shared = a[3].min(b[3]) - a[1].max(b[1]);
            (a[2] < b[0] || b[2] < a[0]) && shared > 0.5 * (a[3] - a[1]).min(b[3] - b[1])
        };
        let bounds: Vec<[f64; 4]> = items.iter().filter_map(table).collect();
        let Some(first) = bounds
            .iter()
            .find(|a| bounds.iter().any(|b| apart(**a, *b)))
            .copied()
        else {
            return Some(items);
        };
        let em = median(
            items
                .iter()
                .filter_map(|item| match item {
                    Item::Text(f) => Some(f.size),
                    Item::Table(_) => None,
                })
                .collect(),
            10.0,
        );
        // The tables beside the first, each with how far it reaches with
        // the texts taken to it.
        let mut groups: Vec<([f64; 4], Vec<Item>)> = vec![];
        let mut rest = vec![];
        for item in items {
            match table(&item) {
                Some(b) if b == first || apart(first, b) => groups.push((b, vec![item])),
                _ => rest.push(item),
            }
        }
        loop {
            let taken = rest.iter().enumerate().find_map(|(at, item)| {
                let Item::Text(text) = item else {
                    return None;
                };
                let group = groups.iter().position(|(b, _)| {
                    // It starts within the table's width and reaches over
                    // or under no other: a note may run on past its table.
                    let within = text.x0 >= b[0] - em
                        && text.x0 <= b[2]
                        && groups.iter().all(|(other, _)| {
                            other == b || text.x1 < other[0] || text.x0 > other[2]
                        });
                    let over = text.bottom() <= b[1] + 0.3 * em && b[1] - text.bottom() <= 1.5 * em;
                    let under = text.top() >= b[3] - 0.3 * em && text.top() - b[3] <= 1.5 * em;
                    within && (over || under)
                })?;
                Some((at, group))
            });
            let Some((at, group)) = taken else {
                break;
            };
            let item = rest.remove(at);
            let b = self.bounds(&item);
            let (reach, held) = &mut groups[group];
            (reach[1], reach[3]) = (reach[1].min(b[1]), reach[3].max(b[3]));
            held.push(item);
        }
        let top = groups.iter().map(|(b, _)| b[1]).fold(f64::MAX, f64::min);
        let (above, below): (Vec<Item>, Vec<Item>) = rest
            .into_iter()
            .partition(|item| self.bounds(item)[3] <= top + 0.3 * em);
        groups.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]));
        self.lay(above);
        // A row left empty parts each table from the next: what ends one
        // (its note) stands over the next on the sheet, but not on the page.
        for (at, (_, group)) in groups.into_iter().enumerate() {
            if at > 0 {
                self.out.push(Block::Row(vec![]));
            }
            self.lay(group);
        }
        self.lay(below);
        None
    }

    /// Lays `items` out: side by side where a gap runs down between them,
    /// else one under another where they stand apart, else line by line.
    fn lay(&mut self, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        let Some(items) = self.beside(items) else {
            return;
        };
        let em = median(
            items
                .iter()
                .filter_map(|item| match item {
                    Item::Text(f) => Some(f.size),
                    Item::Table(_) => None,
                })
                .collect(),
            10.0,
        );
        let river = (0.8 * em).max(6.0);
        let columns = self.cut(items, 0, 2, |_| river);
        if columns.len() > 1 {
            let texts: Option<Vec<Vec<Fragment>>> = columns
                .iter()
                .map(|column| {
                    column
                        .iter()
                        .map(|item| match item {
                            Item::Text(f) => Some(f.clone()),
                            Item::Table(_) => None,
                        })
                        .collect()
                })
                .collect();
            let Some(texts) = texts else {
                // A column that holds a table is read on its own; the
                // columns of text are read together where the first of
                // them stands, as they may be the columns of a table
                // without rulings though a table stands between them.
                let figure = |item: &Item| matches!(item, Item::Table(t) if self.tables[*t].plain);
                if columns
                    .iter()
                    .flatten()
                    .all(|item| matches!(item, Item::Text(_)) || figure(item))
                {
                    // The text of a figure is beside the page's text, not
                    // of its columns: the page's text is read as it is
                    // without it, each from the top of the page down.
                    let (figures, texts): (Vec<Item>, Vec<Item>) =
                        columns.into_iter().flatten().partition(figure);
                    let mut groups: Vec<Vec<Item>> =
                        figures.into_iter().map(|item| vec![item]).collect();
                    groups.push(texts);
                    let top = |group: &Vec<Item>| {
                        group
                            .iter()
                            .map(|item| self.bounds(item)[1])
                            .fold(f64::MAX, f64::min)
                    };
                    groups.sort_by(|a, b| top(a).total_cmp(&top(b)));
                    for group in groups {
                        self.lay(group);
                    }
                    return;
                }
                let mut groups: Vec<Vec<Item>> = vec![];
                let mut texts = None;
                for column in columns {
                    if column.iter().any(|item| matches!(item, Item::Table(_))) {
                        groups.push(column);
                    } else {
                        let at = *texts.get_or_insert_with(|| {
                            groups.push(vec![]);
                            groups.len() - 1
                        });
                        groups[at].extend(column);
                    }
                }
                for group in groups {
                    self.lay(group);
                }
                return;
            };
            match unruled(texts, self.shown, None, &[]) {
                Columns::Table(table) => {
                    self.out.push(Block::Table(table));
                    return;
                }
                Columns::Apart => {
                    for column in columns {
                        self.lay(column);
                    }
                    return;
                }
                // Read line by line, as what no gap parts is.
                Columns::Lines => {}
            }
        }
        let items: Vec<Item> = columns.into_iter().flatten().collect();
        // Lines stand apart where the gap between them is wider than a
        // line and than most gaps there. The widest gaps part them first:
        // what stands far off (the number at the foot of a page, between
        // its columns) is set aside, and the rest may then be columns.
        let bands = self.cut(items, 1, 3, |gaps| {
            let between: Vec<f64> = gaps.iter().copied().filter(|g| *g > 0.0).collect();
            let widest = between.iter().copied().fold(0.0, f64::max);
            (0.9 * em).max(1.6 * median(between, 0.0)).max(0.5 * widest)
        });
        if bands.len() > 1 {
            for band in bands {
                self.lay(band);
            }
            return;
        }
        self.leaf(bands.into_iter().next().unwrap());
    }

    /// `items` that nothing parts, line by line; lines set in the same
    /// columns are a table.
    fn leaf(&mut self, items: Vec<Item>) {
        // Each line with where it starts: its texts, or a ruled table.
        let mut lines: Vec<(f64, Result<Vec<Fragment>, usize>)> = vec![];
        let mut texts: Vec<Fragment> = vec![];
        for item in items {
            match item {
                Item::Text(f) => texts.push(f),
                Item::Table(t) => lines.push((self.tables[t].bounds[1], Err(t))),
            }
        }
        texts.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x0.total_cmp(&b.x0)));
        let mut gathered: Vec<Vec<Fragment>> = vec![];
        for text in texts {
            match gathered.last_mut() {
                Some(line) if text.y - line[0].y <= 0.3 * text.size.min(line[0].size) => {
                    line.push(text);
                }
                _ => gathered.push(vec![text]),
            }
        }
        lines.extend(gathered.into_iter().map(|line| {
            (
                line.iter().map(Fragment::top).fold(f64::MAX, f64::min),
                Ok(line),
            )
        }));
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut at = 0;
        while at < lines.len() {
            let line = match &mut lines[at].1 {
                Err(table) => {
                    self.out.push(Block::Table(self.tables[*table].clone()));
                    at += 1;
                    continue;
                }
                Ok(line) => {
                    line.sort_by(|a, b| a.x0.total_cmp(&b.x0));
                    line.clone()
                }
            };
            // The lines after this one whose texts stand in its columns.
            let mut run = vec![line.clone()];
            let mut end = at + 1;
            let mut set = 1;
            let mut pitch = f64::MAX;
            while line.len() > 1 && end < lines.len() {
                let (Ok(next), Ok(last)) = (&lines[end].1, &lines[end - 1].1) else {
                    break;
                };
                let step = next[0].y - last[0].y;
                if step > 2.5 * pitch.min(4.0 * next[0].size) {
                    break;
                }
                // The rows follow one another as the lines with several
                // texts do: a line of one text close under another is the
                // second line of a cell wrapped beside cells of one line.
                let rows = last.len() > 1;
                let mut next = next.clone();
                next.sort_by(|a, b| a.x0.total_cmp(&b.x0));
                let several = next.len() > 1;
                run.push(next);
                if grid(&run).is_none() {
                    run.pop();
                    break;
                }
                set += usize::from(several);
                if rows && several {
                    pitch = pitch.min(step);
                }
                end += 1;
            }
            // The texts of the lines of a run, column by column.
            let columns = |run: &[Vec<Fragment>]| {
                grid(run).map(|placed| {
                    let width = placed.iter().flatten().map(|span| span[1] + 1).max();
                    let mut columns: Vec<Vec<Fragment>> = vec![vec![]; width.unwrap_or(0)];
                    for (line, placed) in run.iter().zip(&placed) {
                        for (text, span) in line.iter().zip(placed) {
                            columns[span[0]].push(text.clone());
                        }
                    }
                    columns
                })
            };
            // A last line with one text may be what follows the table, or
            // the end of a cell wrapped onto it: it is of the table when
            // the run is one with it. A line that follows as closely as
            // the lines of the run follow one another runs a column on:
            // texts of different lengths side by side, which three rows
            // or fewer of two columns do not show to be a table.
            let mut taken = None;
            let mut tail = end - at;
            let mut on = false;
            while set >= 2 && tail > 1 {
                let Some(columns) = columns(&run[..tail]) else {
                    break;
                };
                match unruled(columns.clone(), self.shown, None, &[]) {
                    Columns::Table(table) => {
                        if !(on && table.rows <= 3 && table.columns < 3) {
                            taken = Some((tail, Ok(table)));
                        }
                        break;
                    }
                    _ if run[tail - 1].len() < 2 => {
                        // It runs a column on when it starts where the
                        // texts of one start and is about as wide: a
                        // paragraph under a table is wider than its cells.
                        let last = &run[tail - 1][0];
                        let widest = run[..tail - 1]
                            .iter()
                            .flatten()
                            .filter(|text| (text.x0 - last.x0).abs() <= last.size)
                            .map(|text| text.x1 - text.x0)
                            .fold(0.0, f64::max);
                        on |= last.y - run[tail - 2][0].y <= 1.3 * pitch
                            && last.x1 - last.x0 <= 1.5 * widest;
                        tail -= 1;
                    }
                    Columns::Apart => {
                        taken = Some((tail, Err(columns)));
                        break;
                    }
                    Columns::Lines => break,
                }
            }
            match taken {
                Some((lines, Ok(table))) => {
                    self.out.push(Block::Table(table));
                    at += lines;
                }
                // Columns each with lines of their own, one after another.
                Some((lines, Err(columns))) => {
                    for mut column in columns {
                        column.sort_by(|a, b| a.y.total_cmp(&b.y));
                        self.out
                            .extend(column.into_iter().map(|text| Block::Row(vec![text])));
                    }
                    at += lines;
                }
                None => {
                    self.out.push(Block::Row(line));
                    at += 1;
                }
            }
        }
    }
}

/// The size of a line of text, where it starts and ends, and the edge of its
/// column it shows: where it ends, or a letter short of that where it ends in
/// a mark that may hang out into the margin.
#[derive(Clone, Copy, Debug)]
struct Line {
    size: f64,
    x0: f64,
    x1: f64,
    within: f64,
}

/// Lines in the order of where they end, from the left.
#[derive(Default)]
struct Ends {
    x1: Vec<f64>,
    /// The farthest edge that each line and those after it show, and the
    /// farthest left they start.
    after: Vec<(f64, f64)>,
}

/// The lines of a page that may be of one column with a line, held so that
/// those over and under it are found without comparing every two lines: in
/// the order of where they start, with the [`Ends`] of runs of them, by which
/// any number of the first of them is a few runs (a Fenwick tree).
struct Lines {
    x0: Vec<f64>,
    runs: Vec<Ends>,
}

impl Lines {
    fn of(lines: impl Iterator<Item = Line>) -> Self {
        let mut lines: Vec<Line> = lines.collect();
        lines.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let runs = (1..=lines.len())
            .map(|end| {
                let mut run = lines[end - end.isolate_lowest_one()..end].to_vec();
                run.sort_by(|a, b| a.x1.total_cmp(&b.x1));
                let mut after = vec![(f64::MIN, f64::MAX); run.len() + 1];
                for (k, line) in run.iter().enumerate().rev() {
                    let (within, x0) = after[k + 1];
                    after[k] = (line.within.max(within), line.x0.min(x0));
                }
                Ends {
                    x1: run.iter().map(|line| line.x1).collect(),
                    after,
                }
            })
            .collect();
        Self {
            x0: lines.iter().map(|line| line.x0).collect(),
            runs,
        }
    }

    /// How far the column of `line` runs on a page `width` wide, when the
    /// lines over and under it show that.
    fn edge(&self, line: &Line, width: f64) -> Option<f64> {
        // The lines that start left of its end, by runs, each from the first
        // that ends right of its start.
        let mut beside = vec![];
        let mut end = self.x0.partition_point(|x| *x < line.x1);
        while end > 0 {
            let run = &self.runs[end - 1];
            beside.push((run, run.x1.partition_point(|x| *x <= line.x0)));
            end &= end - 1;
        }
        let (right, left) = beside
            .iter()
            .map(|(run, from)| run.after[*from])
            .fold((line.within, line.x0), |(right, left), (within, x0)| {
                (right.max(within), left.min(x0))
            });
        let reach: usize = beside
            .iter()
            .map(|(run, from)| {
                let short = run.x1.partition_point(|x| *x < right - 1.5 * line.size);
                run.x1.len() - short.max(*from)
            })
            .sum();
        // Lines of letters all as wide end at one place, short of where a
        // line with narrower letters among them ends: where three end
        // together near the edge is the edge for them.
        let near = 0.25 * line.size;
        let together: usize = beside
            .iter()
            .map(|(run, from)| {
                let first = run.x1.partition_point(|x| x - line.x1 < -near);
                let last = run.x1.partition_point(|x| x - line.x1 <= near);
                last.max(*from) - first.max(*from)
            })
            .sum();
        let right = if together >= 3 && line.x1 >= right - 2.0 * line.size {
            line.x1
        } else {
            right
        };
        (reach >= 2 || (width - right - left).abs() <= 1.5 * line.size).then_some(right)
    }
}

/// `blocks` with the lines of each paragraph as one text, on a page `width`
/// wide that does not say which of its lines are one paragraph.
///
/// A line alone on its row runs on from the line above when that line was
/// wrapped: it is running text, it reaches the right edge of its column (the
/// first word of this line would not have fitted on it), and this line
/// follows it as closely as the lines of the text there follow one another,
/// in the same size. A line that ends a sentence at the edge is taken to
/// run on only where the page sets its paragraphs apart, by a gap or by
/// first lines standing in. The edge of a column is where two of its lines end, or
/// where one ends as far from the right of the page as the column starts
/// from the left: the longer of two short lines shows no edge. The lines of
/// a paragraph start one under another, but that its first may stand in or
/// out: a line that stands in from the one after it begins a paragraph, an
/// item of a list begins one, and under an item its lines may stand in. The
/// lines are joined as running text is ([`paragraph`]). A paragraph runs
/// on into the next column where the last line of a column was wrapped
/// without ending a sentence and the first of the next begins none. It is
/// not joined across pages, and neither are lines drawn invisibly, whose
/// places were read from a picture.
fn paragraphs(blocks: Vec<Block>, shown: &[Shown<'_>], width: f64) -> Vec<Block> {
    let text = |f: &Fragment| composed(&f.pieces, |i| shown[i].text);
    let alike = |a: f64, b: f64| (a - b).abs() <= 0.05 * a.max(b);
    let like = |a: &Fragment, b: &Fragment| alike(a.size, b.size);
    // The line alone on each row.
    let alone: Vec<Option<Fragment>> = blocks
        .iter()
        .map(|block| match block {
            Block::Row(texts) if texts.len() == 1 => Some(&texts[0]),
            _ => None,
        })
        .map(|line| {
            line.filter(|f| f.y == f.last && f.pieces.iter().all(|p| !shown[p.string].invisible))
                .cloned()
        })
        .collect();
    // A mark that ends a clause may hang past the edge, a letter out into the
    // margin: a line ending in one shows the edge a letter short of where it
    // ends.
    let within = |f: &Fragment| {
        let hangs = text(f).trim_end().ends_with(['。', '、', '．', '，']);
        if hangs { f.x1 - f.size } else { f.x1 }
    };
    let line = |f: &Fragment| Line {
        size: f.size,
        x0: f.x0,
        x1: f.x1,
        within: within(f),
    };
    let every: Vec<Line> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::Row(texts) => Some(texts),
            Block::Table(_) => None,
        })
        .flatten()
        .map(line)
        .collect();
    // How far the lines of the column of a line run, when the page shows it:
    // the lines of about its size, put in order once for each size.
    let sizes = RefCell::new(HashMap::<u64, Lines>::new());
    let edge = |f: &Fragment| {
        let mut sizes = sizes.borrow_mut();
        let lines = sizes
            .entry(f.size.to_bits())
            .or_insert_with(|| Lines::of(every.iter().copied().filter(|o| alike(f.size, o.size))));
        lines.edge(&line(f), width)
    };
    // How far the baseline of each line is under the one before it, where
    // both are of one size, and the least for a size: the pitch of its text.
    let step = |i: usize| match (&alone[i - 1], &alone[i]) {
        (Some(above), Some(line)) if like(above, line) && line.y - above.y > 0.5 * line.size => {
            Some(line.y - above.y)
        }
        _ => None,
    };
    // With it, how many lines follow about as closely. Found once for each
    // size, as most lines of a page are of one.
    let pitches = RefCell::new(HashMap::<u64, (f64, usize)>::new());
    let pitch = |line: &Fragment| {
        let find = || {
            let steps: Vec<f64> = (1..alone.len())
                .filter(|i| alone[*i].as_ref().is_some_and(|f| like(line, f)))
                .filter_map(step)
                .collect();
            let least = steps.iter().copied().fold(f64::MAX, f64::min);
            let close = steps.iter().filter(|step| **step <= 1.2 * least).count();
            (least, close)
        };
        let mut pitches = pitches.borrow_mut();
        *pitches.entry(line.size.to_bits()).or_insert_with(find)
    };
    // Whether the page sets the paragraphs of the size of `line` apart: a
    // line stands further under the one above it than lines follow one
    // another (`pitch`), both starting at one place, or a line stands in
    // from the one after it; neither among the items of a list, which are
    // set as lists are.
    // That, too, is one answer for each size.
    let apart = RefCell::new(HashMap::<u64, bool>::new());
    let parted = |line: &Fragment, pitch: f64| {
        let plain = |f: &Fragment| like(line, f) && !listed(&text(f));
        let find = || {
            (1..alone.len()).any(|i| {
                let (Some(above), Some(under)) = (&alone[i - 1], &alone[i]) else {
                    return false;
                };
                let Some(down) = step(i).filter(|_| plain(above) && plain(under)) else {
                    return false;
                };
                let aside = above.x0 - under.x0;
                let gap =
                    aside.abs() <= 0.5 * line.size && down > 1.2 * pitch && down <= 2.5 * line.size;
                // The line before one that stands in starts elsewhere, and is
                // no item whose lines stand in under it.
                let before = (i >= 2).then(|| alone[i - 2].as_ref()).flatten();
                let stands_in = aside > 0.5 * line.size
                    && aside <= 3.0 * line.size
                    && down <= 1.2 * pitch
                    && before.is_none_or(|f| {
                        !listed(&text(f)) && (f.x0 - above.x0).abs() > 0.5 * line.size
                    });
                gap || stands_in
            })
        };
        let mut apart = apart.borrow_mut();
        *apart.entry(line.size.to_bits()).or_insert_with(find)
    };
    // Whether line `i` stands at the top of the column to the right of the
    // one line `i - 1` ends: back up the page, right of all of that line.
    let onward = |i: usize| match (&alone[i - 1], &alone[i]) {
        (Some(above), Some(line)) => {
            like(above, line) && line.y < above.y - above.size && line.x0 > above.x1
        }
        _ => false,
    };
    // Whether line `i` was wrapped into the next, going by the two alone.
    let wrapped = |i: usize| {
        let (Some(Some(above)), Some(Some(line))) = (alone.get(i), alone.get(i + 1)) else {
            return false;
        };
        let Some(right) = edge(above) else {
            return false;
        };
        // Into the next column no step tells how closely the line follows,
        // nor a gap that a paragraph ended: a sentence ended there ends it.
        let onward = onward(i + 1);
        let down = match step(i + 1) {
            Some(down) => down,
            None if onward => 0.0,
            None => return false,
        };
        let size = above.size.max(line.size);
        let written = text(above);
        let running = written.chars().filter(|c| unspaced(*c)).count() >= 8
            || written.split_whitespace().count() >= 4;
        let next = text(line);
        let wide = (line.x1 - line.x0) * first_word(written.chars().next_back(), &next)
            / next.chars().count().max(1) as f64;
        // As closely as lines of the text follow one another: a step wider
        // than lines are mostly set at is the pitch only where three show it.
        let (pitch, close) = pitch(line);
        // A full line that ends a sentence may end its paragraph. Where
        // the page sets its paragraphs apart, the line that follows as
        // closely and starts no further in is of the same one; where it
        // does not, what follows is left apart, a paragraph parted between
        // two sentences rather than two paragraphs made one.
        let ended = written
            .trim_end()
            .ends_with(['。', '．', '.', '！', '？', '!', '?']);
        running
            && (!ended || (!onward && parted(line, pitch)))
            && above.x1 - above.x0 >= 8.0 * size
            && down <= (1.2 * pitch).min(2.5 * size)
            && (down <= 1.7 * size || close >= 3)
            && !listed(&next)
            && above.x1 + wide > right - 0.5 * size
    };
    // Whether each line runs on from the one above it.
    let mut on = vec![false; alone.len()];
    let mut lines = 1;
    // How far the last line joined stands under the one before it, where
    // both are of one column.
    let mut last: Option<f64> = None;
    for i in 1..alone.len() {
        let (Some(above), Some(line)) = (&alone[i - 1], &alone[i]) else {
            lines = 1;
            continue;
        };
        let size = above.size.max(line.size);
        let aside = line.x0 - above.x0;
        // A line the next stands left of begins a paragraph.
        let begins = || {
            alone
                .get(i + 1)
                .and_then(Option::as_ref)
                .is_some_and(|after| {
                    let back = line.x0 - after.x0;
                    wrapped(i) && back > 0.5 * size && back <= 3.0 * size
                })
        };
        let under = if onward(i) {
            !begins()
        } else if lines > 1 {
            // As the lines before it, and as far under.
            aside.abs() <= 0.5 * size
                && step(i).is_some_and(|b| last.is_none_or(|a| (a - b).abs() <= 0.1 * size))
        } else if aside > 0.5 * size {
            aside <= 3.0 * size && listed(&text(above))
        } else if aside < -0.5 * size {
            aside >= -3.0 * size
        } else {
            !begins()
        };
        on[i] = under && wrapped(i - 1);
        lines = if on[i] { lines + 1 } else { 1 };
        last = step(i).filter(|_| on[i]);
    }
    let mut out: Vec<Block> = vec![];
    let mut open: Vec<Fragment> = vec![];
    let close = |open: &mut Vec<Fragment>, out: &mut Vec<Block>| {
        if !open.is_empty() {
            // As far as the lines wrapped needed to reach.
            let right = open[..open.len() - 1]
                .iter()
                .filter_map(&edge)
                .reduce(f64::min);
            out.push(Block::Row(vec![paragraph(
                std::mem::take(open),
                shown,
                right,
            )]));
        }
    };
    for (i, block) in blocks.into_iter().enumerate() {
        if !on[i] {
            close(&mut open, &mut out);
        }
        match &alone[i] {
            Some(line) => open.push(line.clone()),
            None => out.push(block),
        }
    }
    close(&mut open, &mut out);
    out
}

/// The columns each text of `rows` (lines top to bottom, each left to
/// right) stands in, the first and the last, when the texts stand in
/// columns: a text is of the column whose texts it stands over or under, and
/// a text over or under none is a column of its own. The rows with most
/// texts say first where the columns are.
///
/// A text that stands across columns spans them, as a heading over several
/// columns does, when those columns hold texts side by side on some line.
/// Columns no line holds side by side are one column that the text shows
/// whole: a heading set in the middle of it and values set to its left
/// overlap one another nowhere. So are a column whose texts all stand above
/// those of the column beside it; one above both of its neighbours is a
/// heading over the two.
///
/// None when they stand in no columns: two texts of a line in one column,
/// columns grown into one another, or a text across all of them, which is a
/// line of its own over or under a table.
fn grid(rows: &[Vec<Fragment>]) -> Option<Vec<Vec<[usize; 2]>>> {
    use std::collections::BTreeSet;
    // The columns by the order they were found in: how far their texts
    // reach and the lines they have texts on. One joined to another is
    // left without lines.
    let mut columns: Vec<(f64, f64)> = vec![];
    let mut held: Vec<BTreeSet<usize>> = vec![];
    let over = |columns: &[(f64, f64)], text: &Fragment| -> Vec<usize> {
        columns
            .iter()
            .enumerate()
            .filter(|(_, (left, right))| right.min(text.x1) - left.max(text.x0) > 0.5)
            .map(|(id, _)| id)
            .collect()
    };
    let mut placed: Vec<Vec<Option<usize>>> =
        rows.iter().map(|row| vec![None; row.len()]).collect();
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|row| std::cmp::Reverse(rows[*row].len()));
    for row in order {
        for (i, text) in rows[row].iter().enumerate() {
            match over(&columns, text)[..] {
                [] => {
                    columns.push((text.x0, text.x1));
                    held.push(BTreeSet::from([row]));
                    placed[row][i] = Some(columns.len() - 1);
                }
                [id] => {
                    let (left, right) = &mut columns[id];
                    (*left, *right) = (left.min(text.x0), right.max(text.x1));
                    if !held[id].insert(row) {
                        return None;
                    }
                    placed[row][i] = Some(id);
                }
                _ => {}
            }
        }
    }
    // `from` joined to `into`.
    fn join(
        columns: &mut [(f64, f64)],
        held: &mut [BTreeSet<usize>],
        placed: &mut [Vec<Option<usize>>],
        into: usize,
        from: usize,
    ) {
        columns[into] = (
            columns[into].0.min(columns[from].0),
            columns[into].1.max(columns[from].1),
        );
        columns[from] = (f64::MAX, f64::MIN);
        let lines = std::mem::take(&mut held[from]);
        held[into].extend(lines);
        for at in placed.iter_mut().flatten() {
            if *at == Some(from) {
                *at = Some(into);
            }
        }
    }
    // A text across columns that no line holds side by side shows them to
    // be one.
    loop {
        let mut changed = false;
        for row in 0..rows.len() {
            for (i, text) in rows[row].iter().enumerate() {
                if placed[row][i].is_some() {
                    continue;
                }
                let across = over(&columns, text);
                let apart = across.iter().all(|id| !held[*id].contains(&row))
                    && across.iter().enumerate().all(|(n, a)| {
                        across[n + 1..]
                            .iter()
                            .all(|b| held[*a].is_disjoint(&held[*b]))
                    });
                let [first, rest @ ..] = &across[..] else {
                    return None;
                };
                if !apart {
                    continue;
                }
                for other in rest {
                    join(&mut columns, &mut held, &mut placed, *first, *other);
                }
                let (left, right) = &mut columns[*first];
                (*left, *right) = (left.min(text.x0), right.max(text.x1));
                held[*first].insert(row);
                placed[row][i] = Some(*first);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // The columns left to right. Texts all above those of the column
    // beside them head it; those above both neighbours head the two.
    let mut heads: BTreeMap<usize, [usize; 2]> = BTreeMap::new();
    let sorted = |columns: &[(f64, f64)], held: &[BTreeSet<usize>]| {
        let mut live: Vec<usize> = (0..columns.len())
            .filter(|id| !held[*id].is_empty())
            .collect();
        live.sort_by(|a, b| columns[*a].0.total_cmp(&columns[*b].0));
        live
    };
    loop {
        let live = sorted(&columns, &held);
        let above = |a: usize, b: usize| held[a].last() < held[b].first();
        let found = live.iter().enumerate().find_map(|(at, id)| {
            if heads.contains_key(id) {
                return None;
            }
            let left = at
                .checked_sub(1)
                .map(|at| live[at])
                .filter(|n| !heads.contains_key(n));
            let right = live.get(at + 1).copied().filter(|n| !heads.contains_key(n));
            match (
                left.filter(|n| above(*id, *n)),
                right.filter(|n| above(*id, *n)),
            ) {
                (Some(left), Some(right)) => Some((*id, Err([left, right]))),
                (Some(beside), None) | (None, Some(beside)) => Some((*id, Ok(beside))),
                (None, None) => None,
            }
        });
        match found {
            Some((id, Ok(beside))) => {
                join(&mut columns, &mut held, &mut placed, beside, id);
                // A heading over the column is over the one it is now part of.
                for side in heads.values_mut().flatten() {
                    if *side == id {
                        *side = beside;
                    }
                }
            }
            Some((id, Err(between))) => {
                heads.insert(id, between);
            }
            None => break,
        }
    }
    let live: Vec<usize> = sorted(&columns, &held)
        .into_iter()
        .filter(|id| !heads.contains_key(id))
        .collect();
    if live.is_empty() {
        return None;
    }
    // Columns grown into one another are not columns.
    if live
        .windows(2)
        .any(|pair| columns[pair[0]].1 > columns[pair[1]].0 + 0.5)
    {
        return None;
    }
    let mut index = vec![0; columns.len()];
    for (at, id) in live.iter().enumerate() {
        index[*id] = at;
    }
    let mut out: Vec<Vec<[usize; 2]>> = Vec::with_capacity(rows.len());
    for (row, at) in rows.iter().zip(&placed) {
        let mut spans: Vec<[usize; 2]> = Vec::with_capacity(row.len());
        for (text, at) in row.iter().zip(at) {
            let span = match at {
                // A heading over headings spans what those do.
                Some(id) => [0, 1].map(|side| {
                    let mut id = *id;
                    while let Some(under) = heads.get(&id) {
                        id = under[side];
                    }
                    index[id]
                }),
                None => {
                    let across: Vec<usize> = live
                        .iter()
                        .enumerate()
                        .filter(|(_, id)| {
                            columns[**id].1.min(text.x1) - columns[**id].0.max(text.x0) > 0.5
                        })
                        .map(|(at, _)| at)
                        .collect();
                    [*across.first()?, *across.last()?]
                }
            };
            // Columns that joining others put in another order are none.
            if span[0] > span[1] {
                return None;
            }
            // A text across every column is a line over or under a table.
            if span[0] != span[1] && span[1] - span[0] + 1 == live.len() {
                return None;
            }
            if spans.last().is_some_and(|last| last[1] >= span[0]) {
                return None;
            }
            spans.push(span);
        }
        out.push(spans);
    }
    Some(out)
}

/// What texts with gaps running down between them are.
enum Columns {
    /// A table: the columns share their lines, and half its rows (two or
    /// more), the first and the last among them, have texts in several.
    Table(Table),
    /// Columns read one after another: side by side they each have lines
    /// of their own, are filled to their width line after line, as running
    /// text is, or are lists.
    Apart,
    /// Lines read one after another, a line here or there with a text set
    /// apart on it, as a heading is from the indented text under it.
    Lines,
}

/// Whether a text begins as an item of a list does: with a bullet, or a
/// number and a full stop or bracket.
fn listed(text: &str) -> bool {
    let mut chars = text.trim_start().chars();
    match chars.next() {
        // Bullets, and the geometric shapes and dingbats used as bullets.
        Some('・' | '※' | '-' | '–' | '*' | '\u{2022}'..='\u{2043}') => true,
        Some('\u{25A0}'..='\u{25FF}' | '\u{2600}'..='\u{27BF}' | '\u{2B00}'..='\u{2BFF}') => true,
        Some('①'..='⑳') => true,
        Some(first) if first.is_ascii_digit() || first == '(' || first == '（' => {
            let rest: String = std::iter::once(first).chain(chars).collect();
            let digits = rest
                .trim_start_matches(['(', '（'])
                .trim_start_matches(|c: char| c.is_ascii_digit());
            digits.len() < rest.len()
                && rest.chars().any(|c| c.is_ascii_digit())
                && digits.starts_with(['.', ')', '）', '．'])
        }
        _ => false,
    }
}

/// What the texts set in `columns` are.
///
/// The rows of a table are its lines, with these put together. A line
/// whose texts each run on from the row above in their column is of that
/// row: the line above was wrapped (the first word of this one would not
/// have fitted on it, it is long, and it does not end a sentence), and a
/// cell holds the lines it was wrapped into; only running text wraps, not a
/// value as long as its column is wide. So is a line whose texts all run on
/// into the row below, the first line of a cell set at the middle of its
/// row. A line that stands between two others closer than lines of one text
/// can follow one another is set at the middle of what is beside it: where
/// the lines around it hold fewer columns they are the lines of a cell
/// wrapped beside it, and are of its row; where they hold more they are rows,
/// and its texts are cells spanning them ([`spanned`]).
///
/// A line where one text runs on and another begins shows columns each
/// wrapped on its own, which are not the columns of a table: they are read
/// one after another when each holds sentences, and columns that are all
/// lists are lists side by side.
///
/// `ruled` are the lines a page draws between the rows, top to bottom with
/// the first above them and the last under them, where it draws them: level
/// rulings, or the edges of the stripes it shades its rows with. A row does
/// not reach across one; where most of the parts they make hold one row
/// each, every part is a row, whatever lines its cells are wrapped into. A
/// text set on such a line spans the rows on either side of it. Lines
/// drawn only over and under the rows and under those that head them say
/// which rows head the table.
fn unruled(
    columns: Vec<Vec<Fragment>>,
    shown: &[Shown<'_>],
    ruled: Option<&[f64]>,
    shades: &[Shade],
) -> Columns {
    let baselines = |texts: &mut dyn Iterator<Item = &Fragment>| {
        let mut ys: Vec<(f64, f64)> = texts.map(|f| (f.y, f.size)).collect();
        ys.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut lines: Vec<(f64, f64)> = vec![];
        let mut start = (f64::MIN, 0.0);
        for (y, size) in ys {
            if y - start.0 > 0.3 * size.min(start.1) {
                lines.push((y, size));
                start = (y, size);
            } else if let Some(last) = lines.last_mut() {
                last.1 = last.1.max(size);
            }
        }
        lines
    };
    let rows = baselines(&mut columns.iter().flatten());
    if rows.len() < 2 {
        return Columns::Lines;
    }
    // The lines that stand between two others closer than the lines of one
    // text follow one another, about as far from each, with no such line
    // before or after the three.
    // Or, where the rows stand far apart, much closer than most rows do:
    // than the lines of the column that holds most, where that is further.
    // Labels set at the middle of two rows each put a line between every
    // two, and most lines of all the columns are then half a row apart.
    let step = |lines: &[(f64, f64)]| -> Option<f64> {
        let mut apart: Vec<f64> = lines.windows(2).map(|pair| pair[1].0 - pair[0].0).collect();
        apart.sort_by(f64::total_cmp);
        apart.get(apart.len() / 2).copied()
    };
    let fullest = columns
        .iter()
        .map(|column| baselines(&mut column.iter()))
        .max_by_key(Vec::len)
        .unwrap_or_default();
    let pitch = step(&rows)
        .into_iter()
        .chain(step(&fullest))
        .fold(0.0, f64::max);
    let near = |a: usize, b: usize| {
        let gap = rows[b].0 - rows[a].0;
        gap < 0.95 * rows[a].1.max(rows[b].1) || gap <= 0.62 * pitch
    };
    let middle: Vec<bool> = (0..rows.len())
        .map(|i| {
            i > 0
                && i + 1 < rows.len()
                && near(i - 1, i)
                && near(i, i + 1)
                && !(i > 1 && near(i - 2, i - 1))
                && !(i + 2 < rows.len() && near(i + 1, i + 2))
                && ((rows[i].0 - rows[i - 1].0) - (rows[i + 1].0 - rows[i].0)).abs()
                    <= 0.25 * rows[i].1
        })
        .collect();
    let between = middle.iter().filter(|middle| **middle).count();
    let own: Vec<usize> = columns
        .iter()
        .map(|column| baselines(&mut column.iter()).len())
        .collect();
    let most = own.iter().copied().max().unwrap_or(0);
    if (rows.len() - between) as f64 > 1.3 * most as f64 || columns.len() > MAX_COLUMNS {
        // Columns of running text stand side by side, each with about as
        // many lines there as the others.
        let extent = |column: &Vec<Fragment>| {
            column
                .iter()
                .fold((f64::MAX, f64::MIN), |(top, bottom), f| {
                    (top.min(f.y), bottom.max(f.y))
                })
        };
        let (top, bottom) = columns
            .iter()
            .map(extent)
            .fold((f64::MIN, f64::MAX), |(top, bottom), (t, b)| {
                (top.max(t), bottom.min(b))
            });
        let beside: Vec<usize> = columns
            .iter()
            .map(|column| {
                let mut within = column.iter().filter(|f| (top..=bottom).contains(&f.y));
                baselines(&mut within).len()
            })
            .collect();
        let (least, most) = (
            beside.iter().copied().min().unwrap_or(0),
            beside.iter().copied().max().unwrap_or(0),
        );
        return if least >= 2 && 2 * least >= most {
            Columns::Apart
        } else {
            Columns::Lines
        };
    }
    // Running text fills its column line after line, and its lines are
    // long: values of one length (codes, dates) fill a narrow column too.
    let running = columns.len() <= 3
        && columns.iter().zip(&own).all(|(column, lines)| {
            let (left, right) = column
                .iter()
                .fold((f64::MAX, f64::MIN), |(l, r), f| (l.min(f.x0), r.max(f.x1)));
            let full = column
                .iter()
                .filter(|f| f.x1 - f.x0 >= 0.85 * (right - left))
                .count();
            let size = column.iter().map(|f| f.size).fold(0.0, f64::max);
            *lines >= 4 && full as f64 >= 0.6 * *lines as f64 && right - left >= 8.0 * size
        });
    if running {
        return Columns::Apart;
    }
    // Columns read apart need two lines or more each.
    let apart = if own.iter().all(|lines| *lines >= 2) {
        Columns::Apart
    } else {
        Columns::Lines
    };
    // The texts of each line, and the columns each is of. Texts that stand
    // in no columns are read line by line, the lines of a table among them
    // found there.
    let mut lines: Vec<Vec<Fragment>> = vec![vec![]; rows.len()];
    for text in columns.iter().flatten() {
        let row = rows
            .partition_point(|(y, _)| *y <= text.y + 0.01)
            .saturating_sub(1);
        lines[row].push(text.clone());
    }
    for line in &mut lines {
        line.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    }
    let Some(placed) = grid(&lines) else {
        return Columns::Lines;
    };
    let width = placed
        .iter()
        .flatten()
        .map(|span| span[1] + 1)
        .max()
        .unwrap_or(0);
    // How far the texts of each column reach.
    let mut reach = vec![(f64::MAX, f64::MIN); width];
    for (line, placed) in lines.iter().zip(&placed) {
        for (text, span) in line.iter().zip(placed) {
            if span[0] == span[1] {
                let (left, right) = &mut reach[span[0]];
                (*left, *right) = (left.min(text.x0), right.max(text.x1));
            } else {
                reach[span[0]].0 = reach[span[0]].0.min(text.x0);
                reach[span[1]].1 = reach[span[1]].1.max(text.x1);
            }
        }
    }
    let text = |f: &Fragment| composed(&f.pieces, |i| shown[i].text);
    // Whether `next`, on the line after `last` in the column that reaches
    // `left..right`, runs on from it.
    let runs_on = |last: &Fragment, next: &Fragment, (left, right): (f64, f64)| {
        let size = last.size.max(next.size);
        let written = text(next);
        let word = match written.chars().next() {
            Some(c) if unspaced(c) => 1,
            _ => written.chars().take_while(|c| !c.is_whitespace()).count(),
        };
        let wide = (next.x1 - next.x0) * word as f64 / written.chars().count().max(1) as f64;
        let ended = text(last)
            .trim_end()
            .chars()
            .next_back()
            .is_some_and(|c| matches!(c, '。' | '．' | '.' | '！' | '？' | '!' | '?'));
        // Running text, which is what wraps: a code, a date or a name
        // as long as its column is wide is a value of its own.
        let above = text(last);
        let running = above.chars().filter(|c| unspaced(*c)).count() >= 8
            || above.split_whitespace().count() >= 4;
        next.y - last.last <= 2.0 * size
            && last.x1 - last.x0 >= 8.0 * last.size
            && running
            && next.x0 <= left + 1.5 * size
            && !ended
            && last.x1 + wide > right - 0.5 * size
    };
    // How many lines of each column run on from the line above it in the
    // column, which may stand between the lines of another.
    let mut ran = vec![0usize; width];
    let mut above: Vec<Option<&Fragment>> = vec![None; width];
    for (line, placed) in lines.iter().zip(&placed) {
        for (text, span) in line.iter().zip(placed) {
            if span[0] != span[1] {
                continue;
            }
            if above[span[0]].is_some_and(|last| runs_on(last, text, reach[span[0]])) {
                ran[span[0]] += 1;
            }
            above[span[0]] = Some(text);
        }
    }
    // The lines of each row to be. A line in the middle of two that hold
    // more columns than it is no row: its texts span rows.
    let mut units: Vec<Vec<usize>> = vec![];
    let mut spanning: Vec<usize> = vec![];
    // The part between the lines drawn that each line of text is in, and
    // whether it is set on one of them.
    let centre = |line: usize| rows[line].0 - 0.3 * rows[line].1;
    let part =
        |line: usize| ruled.map_or(0, |ruled| ruled.partition_point(|at| *at <= centre(line)));
    let astride = |line: usize| {
        ruled.is_some_and(|ruled| {
            ruled.len() > 2
                && ruled[1..ruled.len() - 1]
                    .iter()
                    .any(|at| (at - centre(line)).abs() <= 0.25 * rows[line].1)
        })
    };
    let mut row = 0;
    while row < rows.len() {
        if row + 2 < rows.len() && astride(row + 1) {
            units.push(vec![row]);
            spanning.push(row + 1);
            row += 2;
            continue;
        }
        if row + 2 < rows.len() && middle[row + 1] && part(row) == part(row + 2) {
            let around: std::collections::BTreeSet<usize> = placed[row]
                .iter()
                .chain(&placed[row + 2])
                .map(|span| span[0])
                .collect();
            let inner = placed[row + 1].len();
            let size = rows[row].1.max(rows[row + 2].1);
            if inner > around.len()
                || (inner == around.len() && rows[row + 2].0 - rows[row].0 <= 1.5 * size)
            {
                units.push(vec![row, row + 1, row + 2]);
                row += 3;
            } else {
                units.push(vec![row]);
                spanning.push(row + 1);
                row += 2;
            }
            continue;
        }
        units.push(vec![row]);
        row += 1;
    }
    // The texts of a unit that stand in one column, by column: the first
    // and the last of each.
    let ends_of = |unit: &[usize]| {
        let mut ends: BTreeMap<usize, (&Fragment, &Fragment)> = BTreeMap::new();
        let mut across = false;
        for line in unit {
            for (text, span) in lines[*line].iter().zip(&placed[*line]) {
                if span[0] != span[1] {
                    across = true;
                    continue;
                }
                ends.entry(span[0])
                    .and_modify(|(_, last)| *last = text)
                    .or_insert((text, text));
            }
        }
        (ends, across)
    };
    // The rows: a unit and those that run on from it or into it, or when
    // `whole` every unit of a part between the lines drawn. How many lines
    // run on, and whether only some texts of a line do.
    let rows_of = |whole: bool| {
        let mut grouped: Vec<Vec<usize>> = vec![];
        let mut wrapped = 0;
        let mut mixed = false;
        for unit in &units {
            let joins = grouped.last().is_some_and(|last| {
                if part(last[0]) != part(unit[0]) {
                    return false;
                }
                if whole {
                    // The lines of a row of headings under headings hold
                    // more texts than the line over them, or stand under
                    // a heading over several columns: they are a row.
                    let across = last
                        .iter()
                        .flat_map(|line| &placed[*line])
                        .any(|span| span[0] != span[1]);
                    let texts = |unit: &[usize]| {
                        unit.iter()
                            .map(|line| placed[*line].len())
                            .max()
                            .unwrap_or(0)
                    };
                    return !across && texts(unit) <= placed[last[0]].len();
                }
                let ((before, across_before), (after, across_after)) =
                    (ends_of(last), ends_of(unit));
                let on = after
                    .iter()
                    .filter(|(column, (first, _))| {
                        before
                            .get(*column)
                            .is_some_and(|(_, last)| runs_on(last, first, reach[**column]))
                    })
                    .count();
                let down = on == after.len() && !across_after;
                let up = on == before.len() && !across_before && before.len() < after.len();
                mixed |= on > 0 && !down && !up;
                on > 0 && (down || up)
            });
            match grouped.last_mut() {
                Some(last) if joins => {
                    wrapped += unit.len();
                    last.extend(unit);
                }
                _ => grouped.push(unit.clone()),
            }
        }
        (grouped, wrapped, mixed)
    };
    let (mut grouped, mut wrapped, mut mixed) = rows_of(false);
    // Lines drawn between the rows: most parts hold one row.
    let parts: std::collections::BTreeSet<usize> = grouped.iter().map(|row| part(row[0])).collect();
    let single = parts
        .iter()
        .filter(|at| grouped.iter().filter(|row| part(row[0]) == **at).count() == 1)
        .count();
    let between = ruled.is_some() && parts.len() >= 3 && 5 * single >= 4 * parts.len();
    if between {
        (grouped, wrapped, _) = rows_of(true);
        mixed = false;
    }
    // Sentences in every column are running text side by side.
    let sentences = columns.iter().all(|column| {
        column.iter().any(|f| {
            text(f)
                .trim_end()
                .ends_with(['。', '．', '.', '！', '？', '!', '?'])
        })
    });
    // A line where one text runs on and another begins: columns of
    // sentences each wrapped on its own. Without sentences in each, the
    // longest cell of a column reaches its edge as a wrapped line would,
    // and the line under it is the next row.
    if mixed && sentences {
        return apart;
    }
    let depth = grouped.len();
    // The rows over the line drawn under those that head the table, where
    // lines are not drawn between all rows.
    let heading = parts
        .first()
        .filter(|_| ruled.is_some() && !between && parts.len() == 2)
        .map(|first| grouped.iter().filter(|row| part(row[0]) == *first).count())
        .filter(|rows| 2 * *rows <= depth);
    let mut row_of = vec![0usize; rows.len()];
    for (row, unit) in grouped.iter().enumerate() {
        for line in unit {
            row_of[*line] = row;
        }
    }
    // The cells by the row and column each starts in, with its last
    // column, and the texts that span rows by where each stands: the rows
    // it is between.
    let mut cells: BTreeMap<(usize, usize), (usize, Vec<Fragment>)> = BTreeMap::new();
    let mut labels: Vec<Label> = vec![];
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for (at, (line, placed)) in lines.into_iter().zip(placed).enumerate() {
        let label = spanning.contains(&at);
        for (text, span) in line.into_iter().zip(placed) {
            bounds = [
                bounds[0].min(text.x0),
                bounds[1].min(text.top()),
                bounds[2].max(text.x1),
                bounds[3].max(text.bottom()),
            ];
            let (upper, lower) = (
                row_of[at - usize::from(label)],
                row_of[at + usize::from(label)],
            );
            if label && upper != lower {
                labels.push(([upper, lower], span, text));
            } else {
                let cell = cells.entry((upper, span[0])).or_insert((span[1], vec![]));
                cell.0 = cell.0.max(span[1]);
                cell.1.push(text);
            }
        }
    }
    let mut filled = vec![0usize; depth];
    for (row, _) in cells.keys() {
        filled[*row] += 1;
    }
    for ([upper, _], ..) in &labels {
        filled[*upper] += 1;
    }
    // A table has texts in several columns on two rows or more, on half
    // its rows, and on its first and last: fewer are lines with a text
    // set apart here and there, and a line of one text over or under a
    // table is what stands before or after it. Between the lines a page
    // rules over and under a table, the first and the last row are its
    // own, however few of their cells are filled.
    let several = filled.iter().filter(|columns| **columns > 1).count();
    let ends = ruled.is_some()
        || (filled.first().is_some_and(|n| *n > 1) && filled.last().is_some_and(|n| *n > 1));
    if several < 2 || 2 * several < depth || !ends {
        // Text wrapped line after line in each column is running text,
        // whether the columns share their lines or each has its own.
        return if 2 * wrapped >= rows.len() || ran.iter().all(|lines| *lines >= 1) {
            apart
        } else {
            Columns::Lines
        };
    }
    if cells
        .values()
        .flat_map(|(_, texts)| texts)
        .chain(labels.iter().map(|(.., text)| text))
        .all(|f| listed(&text(f)))
    {
        return apart;
    }
    // Columns of running text whose paragraphs happen to end on the same
    // lines look like the rows of a table: every column wraps line after
    // line and holds sentences, which the cells of a table seldom all do.
    if sentences && ran.iter().all(|lines| *lines >= 2) {
        return apart;
    }
    widened(&mut cells, &labels, &reach, depth, shown);
    let most = 0.8 * (bounds[2] - bounds[0]) * (bounds[3] - bounds[1]);
    let mut fills = vec![];
    let cells: Vec<([usize; 4], Vec<Piece>)> = spanned(cells, labels, depth)
        .into_iter()
        .map(|(span, mut texts)| {
            texts.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x0.total_cmp(&b.x0)));
            fills.push(
                texts
                    .first()
                    .map_or(0, |text| shade_at(shades, start(text), most)),
            );
            // The texts of a line a space apart, the lines as a paragraph's
            // are: joined where one was wrapped into the next.
            let mut of_lines: Vec<Fragment> = vec![];
            for text in texts {
                match of_lines.last_mut() {
                    Some(line) if text.y - line.y <= 0.3 * text.size.min(line.size) => {
                        let first = line.pieces.len();
                        line.pieces.extend(text.pieces);
                        line.pieces[first].before = " ";
                        line.x1 = line.x1.max(text.x1);
                    }
                    _ => of_lines.push(text),
                }
            }
            let whole = paragraph(of_lines, shown, Some(reach[span[2]].1));
            (span, whole.pieces)
        })
        .collect();
    Columns::Table(Table {
        plain: false,
        bounds,
        columns: width,
        rows: depth,
        cells,
        blanks: vec![],
        fills: if fills.iter().any(|fill| *fill > 0) {
            fills
        } else {
            vec![]
        },
        ruled: false,
        header_rows: heading,
    })
}

/// The most cells of a table without rulings whose empty cells are looked
/// at for the cells that span them.
const MAX_WIDENED: usize = 1_000_000;

/// Widens the `cells` of a table without rulings that span columns
/// (`cells` by the row and column each starts in, with its last column;
/// `labels` the cells between rows; `reach` how far the texts of each column
/// reach).
///
/// A cell spanning columns is set at the middle of them, and leaves the
/// cells beside it empty. In the rows that head a table (those over the
/// first row with a cell in every column) a heading takes the empty cells
/// beside it that have a heading under them, when it then stands at the
/// middle of what it spans: a heading over three columns stands over the
/// second, as one over the second alone does. In other rows a text that
/// stands neither where the texts of its column start, nor where they end,
/// nor at their middle, as the label of a row of totals does, takes the
/// empty cells beside it that put it at the middle.
fn widened(
    cells: &mut BTreeMap<(usize, usize), (usize, Vec<Fragment>)>,
    labels: &[Label],
    reach: &[(f64, f64)],
    depth: usize,
    shown: &[Shown<'_>],
) {
    let width = reach.len();
    if width < 2 || depth.saturating_mul(width) > MAX_WIDENED {
        return;
    }
    let mut covered = vec![vec![false; width]; depth];
    for ((row, first), (last, _)) in cells.iter() {
        covered[*row][*first..=*last].fill(true);
    }
    for ([upper, lower], span, _) in labels {
        for row in &mut covered[*upper..=*lower] {
            row[span[0]..=span[1]].fill(true);
        }
    }
    let head = covered
        .iter()
        .position(|row| row.iter().all(|cell| *cell))
        .unwrap_or(0);
    let extent = |texts: &[Fragment]| {
        texts
            .iter()
            .fold((f64::MAX, f64::MIN, 0.0), |(l, r, size), f| {
                (l.min(f.x0), r.max(f.x1), f64::max(size, f.size))
            })
    };
    // Where the cells of one column each stand, by row.
    let mut stood: Vec<Vec<(usize, f64, f64)>> = vec![vec![]; width];
    for ((row, first), (last, texts)) in cells.iter() {
        if first == last {
            let (left, right, _) = extent(texts);
            stood[*first].push((*row, left, right));
        }
    }
    let keys: Vec<(usize, usize)> = cells.keys().copied().collect();
    for (row, first) in keys {
        let (last, texts) = &cells[&(row, first)];
        let last = *last;
        let (left, right, size) = extent(texts);
        let centre = (left + right) / 2.0;
        let before = (0..first).rev().take_while(|c| !covered[row][*c]).count();
        let after = (last + 1..width).take_while(|c| !covered[row][*c]).count();
        if before + after == 0 {
            continue;
        }
        // The first cell of a row, where every other row starts in the
        // first column, starts there too when it is words that start
        // where no other text of the column does: it is set to the right
        // of the columns it spans, as the label of a row of totals often is.
        let aside = stood[first]
            .iter()
            .all(|(other, l, _)| *other == row || (l - left).abs() > 0.5 * size);
        let words = !texts
            .iter()
            .flat_map(|text| &text.pieces)
            .any(|piece| shown[piece.string].text.chars().any(|c| c.is_ascii_digit()));
        // In the last row, with nothing but numbers after it, it is the
        // label of the totals wherever the texts of its column start: a
        // label and numbers both set to the right start at one place. A
        // number is told by all that its cell holds: what reads a picture
        // gives the separators of a number as words of their own.
        let totals = row + 1 == depth
            && last + 1 < width
            && cells
                .range((row, last + 1)..(row + 1, 0))
                .all(|(_, (_, texts))| {
                    let written: String = texts
                        .iter()
                        .flat_map(|text| &text.pieces)
                        .map(|piece| shown[piece.string].text)
                        .collect();
                    written.chars().any(|c| c.is_ascii_digit())
                        && written.chars().all(|c| {
                            c.is_ascii_digit() || c.is_whitespace() || ",.%-+()¥$".contains(c)
                        })
                });
        if first > 0
            && before == first
            && depth >= 3
            && (aside || totals)
            && words
            && (0..depth).all(|other| other == row || covered[other][0])
        {
            // It covers the cells left empty after it too, up to the
            // first of the row's other cells: a label set at the middle of
            // the columns it covers leaves some empty on either side.
            let last = last + after;
            let (_, texts) = cells.remove(&(row, first)).expect("the cell");
            covered[row][..=last].fill(true);
            cells.insert((row, 0), (last, texts));
            continue;
        }
        // The label of the totals that starts the last row covers the
        // cells left empty after it as well, however it is set in its own.
        if first == 0 && after > 0 && depth >= 3 && totals && words {
            let last = last + after;
            let (_, texts) = cells.remove(&(row, first)).expect("the cell");
            covered[row][..=last].fill(true);
            cells.insert((row, 0), (last, texts));
            continue;
        }
        let heads = row < head;
        let fits = first == last
            && stood[first].iter().any(|(other, l, r)| {
                *other != row
                    && ((l - left).abs() <= 0.5 * size
                        || (r - right).abs() <= 0.5 * size
                        || ((l + r) / 2.0 - centre).abs() <= 0.5 * size)
            });
        if !heads && fits {
            continue;
        }
        let off = |a: usize, b: usize| {
            let (l, r) = (reach[a].0, reach[b].1);
            (l < r).then(|| (centre - (l + r) / 2.0).abs())
        };
        let own = off(first, last).unwrap_or(f64::MAX);
        let mut best = (first, last, own);
        for i in 0..=before {
            for j in 0..=after {
                let (a, b) = (first - i, last + j);
                let Some(apart) = off(a, b).filter(|_| i + j > 0) else {
                    continue;
                };
                let under = (a..first)
                    .chain(last + 1..=b)
                    .all(|c| row + 1 < depth && covered[row + 1][c]);
                let better = if heads {
                    under
                        && apart <= 2.0 * size
                        && (apart + 0.25 * size < best.2
                            || (b - a > best.1 - best.0 && apart <= best.2 + 0.25 * size))
                } else {
                    apart <= size && apart + 0.25 * size < best.2
                };
                if better {
                    best = (a, b, apart);
                }
            }
        }
        if (best.0, best.1) != (first, last) {
            let (_, texts) = cells.remove(&(row, first)).expect("the cell");
            covered[row][best.0..=best.1].fill(true);
            cells.insert((row, best.0), (best.1, texts));
        }
    }
}

/// A text of a table without rulings that stands between two rows: the
/// rows it is between, the columns it stands in and the text.
type Label = ([usize; 2], [usize; 2], Fragment);

/// The cells of a table without rulings with the columns and rows each
/// spans. `cells` are those that stand on a row, by the row and column each
/// starts in, with its last column; `labels` those that stand between two
/// rows, with their columns: each is set at the middle of the rows it
/// spans.
///
/// A column that holds a text between rows is one of cells spanning rows,
/// each set at the middle of its rows: the cells of the column, top to
/// bottom, each span as many rows as put it at their middle, one after
/// another from the first row down to the last. Where they do not fit so, a
/// text between two rows spans the two when the column is empty there, and
/// is otherwise of the upper.
fn spanned(
    mut cells: BTreeMap<(usize, usize), (usize, Vec<Fragment>)>,
    labels: Vec<Label>,
    depth: usize,
) -> Vec<([usize; 4], Vec<Fragment>)> {
    let mut out: Vec<([usize; 4], Vec<Fragment>)> = vec![];
    let mut columns: BTreeMap<usize, Vec<Label>> = BTreeMap::new();
    for label in labels {
        columns.entry(label.1[0]).or_default().push(label);
    }
    let width = cells
        .iter()
        .map(|((_, first), (last, _))| (*first).max(*last) + 1)
        .chain(columns.keys().map(|column| column + 1))
        .max()
        .unwrap_or(0);
    // Whether every column so far holds cells spanning rows: the columns
    // that name groups of rows stand first.
    let mut stub = true;
    for column in 0..width {
        let labels = columns.remove(&column).unwrap_or_default();
        if labels.is_empty() && !stub {
            if columns.is_empty() {
                break;
            }
            continue;
        }
        // Twice where each cell of the column stands, in rows: a cell on a
        // row at an even place, one between two at the odd place between.
        let mut places: Vec<usize> = cells
            .keys()
            .filter(|(_, c)| *c == column)
            .map(|(row, _)| 2 * row)
            .chain(labels.iter().map(|([upper, _], ..)| 2 * upper + 1))
            .collect();
        places.sort_unstable();
        let Some(start) = places.first().map(|place| place / 2) else {
            stub = false;
            continue;
        };
        // From each row the first cell may start on: the rows of each.
        let fitted = (0..=start).find_map(|first| {
            let mut next = first;
            let mut spans = vec![];
            for place in &places {
                // The cell from `next` whose middle is at `place`.
                let last = place.checked_sub(next)?;
                if last < next || last >= depth {
                    return None;
                }
                spans.push((*place, [next, last]));
                next = last + 1;
            }
            (next == depth).then_some(spans)
        });
        // Without a text between rows, cells on every second or third row
        // may be all a column holds: two or more must span rows, with none
        // of one row among them.
        let fitted = fitted.filter(|spans| {
            let wide: Vec<bool> = spans.iter().map(|(_, rows)| rows[1] > rows[0]).collect();
            let (first, last) = (wide.iter().position(|w| *w), wide.iter().rposition(|w| *w));
            !labels.is_empty()
                || first.zip(last).is_some_and(|(first, last)| {
                    last > first && wide[first..=last].iter().all(|w| *w)
                })
        });
        stub &= fitted
            .as_ref()
            .is_some_and(|spans| spans.iter().any(|(_, rows)| rows[1] > rows[0]));
        let rows_of = |place: usize| -> Option<[usize; 2]> {
            fitted
                .as_ref()?
                .iter()
                .find(|(at, _)| *at == place)
                .map(|(_, rows)| *rows)
        };
        if fitted.is_some() {
            let on_rows: Vec<usize> = cells
                .keys()
                .filter(|(_, c)| *c == column)
                .map(|(row, _)| *row)
                .collect();
            for row in on_rows {
                let (last, texts) = cells.remove(&(row, column)).expect("a cell of the column");
                let [top, bottom] = rows_of(2 * row).expect("a cell fitted");
                out.push(([column, top, last, bottom], texts));
            }
        }
        for ([upper, lower], span, text) in labels {
            match rows_of(2 * upper + 1) {
                Some([top, bottom]) => out.push(([span[0], top, span[1], bottom], vec![text])),
                None => {
                    let free = |row: usize| {
                        !cells.iter().any(|((r, c), (last, _))| {
                            *r == row && *c <= span[1] && span[0] <= *last
                        })
                    };
                    if free(upper) && free(lower) {
                        out.push(([span[0], upper, span[1], lower], vec![text]));
                    } else {
                        let cell = cells.entry((upper, span[0])).or_insert((span[1], vec![]));
                        cell.0 = cell.0.max(span[1]);
                        cell.1.push(text);
                    }
                }
            }
        }
    }
    out.extend(
        cells
            .into_iter()
            .map(|((row, column), (last, texts))| ([column, row, last, row], texts)),
    );
    // A cell spanning rows that would cover another is left on its row.
    let covered: Vec<bool> = out
        .iter()
        .enumerate()
        .map(|(i, (span, _))| {
            span[1] != span[3]
                && out.iter().enumerate().any(|(j, (other, _))| {
                    i != j
                        && other[0] <= span[2]
                        && span[0] <= other[2]
                        && other[1] <= span[3]
                        && span[1] <= other[3]
                })
        })
        .collect();
    for ((span, _), covered) in out.iter_mut().zip(covered) {
        if covered {
            let row = (span[1] + span[3]) / 2;
            (span[1], span[3]) = (row, row);
        }
    }
    out.sort_by_key(|(span, _)| (span[1], span[0]));
    // Those left on one place are one cell.
    let mut cells: Vec<([usize; 4], Vec<Fragment>)> = vec![];
    for (span, texts) in out {
        match cells.last_mut() {
            Some((last, held)) if last[..2] == span[..2] => {
                (last[2], last[3]) = (last[2].max(span[2]), last[3].max(span[3]));
                held.extend(texts);
            }
            _ => cells.push((span, texts)),
        }
    }
    cells
}

/// Where the words of each of `lines` part though they stand closer than
/// texts do: the indices of the words that begin a text there.
///
/// A gap narrower than the one that parts texts is the space between
/// columns when it runs down the page: three lines or more leave it free,
/// two or more of them with words on both sides of it, and four and three
/// where lines that run further leave little of it; or six leave it free,
/// three or more with words left of it and three or more right of it, as
/// columns do whose lines stand at heights of their own. A line alone cannot
/// tell such a gap from the space between words, nor can lines that all
/// leave it as narrow as a space. The gap after the bullets or numbers of
/// a list is not one: an item is one text with its bullet.
fn rivers(lines: &[Vec<Word>], shown: &[Shown<'_>]) -> Vec<Vec<usize>> {
    let mut parts = vec![vec![]; lines.len()];
    if lines.len() < 3 || lines.len() > MAX_RIVER_LINES {
        return parts;
    }
    // The band `a..b` as line `j` leaves it: none when a word runs through
    // it or it is left narrower than `least`; and whether the line has
    // words left of it, and right of it.
    let left = |j: usize, a: f64, b: f64, least: f64| -> Option<(f64, f64, bool, bool)> {
        let (mut a, mut b) = (a, b);
        for word in &lines[j] {
            if word.x1 <= a || word.x0 >= b {
                continue;
            }
            if word.x0 <= a && word.x1 >= b {
                return None;
            }
            if word.x0 <= a {
                a = a.max(word.x1);
            } else {
                b = b.min(word.x0);
            }
        }
        (b - a >= least).then(|| {
            (
                a,
                b,
                lines[j].iter().any(|w| w.x1 <= a + 0.5),
                lines[j].iter().any(|w| w.x0 >= b - 0.5),
            )
        })
    };
    for (i, line) in lines.iter().enumerate() {
        if !line.first().is_some_and(|w| w.upright) {
            continue;
        }
        let mut reach = f64::MIN;
        for (k, word) in line.iter().enumerate() {
            let size = word.size.max(1.0);
            let (a, b) = (reach, word.x0);
            reach = reach.max(word.x1);
            // Half the width may be taken by the lines that run further.
            let (least, wide) = ((0.5 * size).max(4.0), (0.8 * size).max(6.0));
            if k == 0 || b - a < least || b - a > TEXT_GAP * size {
                continue;
            }
            // The gap after the bullet or number of a list item, which the
            // items of a list share, is the item's own.
            let first = (1..k)
                .rev()
                .find(|j| line[*j].x0 - line[j - 1].x1 >= least)
                .unwrap_or(0);
            let before: String = line[first..k]
                .iter()
                .map(|w| shown[w.string].text)
                .collect();
            if before.trim().chars().count() <= 4 && listed(&before) {
                continue;
            }
            // How wide the widest line leaves it between its own words.
            let mut widest = b - a;
            let (mut a, mut b) = (a, b);
            let (mut span, mut sided) = (1, 1);
            // The lines with words on one side of it alone.
            let (mut lefts, mut rights) = (0, 0);
            // Down the page, then up, as far as lines follow one another.
            for step in [1isize, -1] {
                let mut at = i as isize;
                loop {
                    let next = at + step;
                    if next < 0 || next >= lines.len() as isize {
                        break;
                    }
                    let (here, there) = (&lines[at as usize][0], &lines[next as usize][0]);
                    if !there.upright || (there.y - here.y).abs() > 3.0 * size {
                        break;
                    }
                    let Some((left_a, left_b, before, after)) = left(next as usize, a, b, least)
                    else {
                        break;
                    };
                    (a, b) = (left_a, left_b);
                    span += 1;
                    if before && after {
                        let line = &lines[next as usize];
                        let from = line
                            .iter()
                            .filter(|w| w.x1 <= a + 0.5)
                            .map(|w| w.x1)
                            .fold(f64::MIN, f64::max);
                        let to = line
                            .iter()
                            .filter(|w| w.x0 >= b - 0.5)
                            .map(|w| w.x0)
                            .fold(f64::MAX, f64::min);
                        widest = widest.max(to - from);
                    }
                    sided += usize::from(before && after);
                    lefts += usize::from(before && !after);
                    rights += usize::from(after && !before);
                    at = next;
                }
            }
            // A gap left narrow by the lines beside it needs more of them.
            // Columns whose lines stand at heights of their own have few
            // lines with words on both sides: lines on either side show
            // the gap as well.
            let apart = span >= 6 && sided + lefts >= 3 && sided + rights >= 3;
            // A gap every line leaves as narrow as a space, at one place,
            // is the space in the names of a column (a family name of two
            // letters, a space, a given name): columns set close leave a
            // wider one on the lines whose text is shorter, as on the line
            // that heads them.
            let space = widest < wide;
            if (b - a >= wide && (span >= 3 && sided >= 2 || apart))
                || (span >= 4 && sided >= 3 && !space)
            {
                parts[i].push(k);
            }
        }
    }
    parts
}

/// The grids `paths` rule, whether or not their cells hold text: where each
/// lies on the page, `[x0, y0, x1, y1]`, and the share of it its closed
/// cells cover.
pub(super) fn grids(paths: &[PdfPath]) -> Vec<([f64; 4], f64)> {
    lattices(rulings(paths).0)
        .into_iter()
        .map(|lattice| {
            (
                [
                    lattice.xs[0],
                    lattice.ys[0],
                    lattice.xs[lattice.xs.len() - 1],
                    lattice.ys[lattice.ys.len() - 1],
                ],
                lattice.closed,
            )
        })
        .collect()
}

/// The fewest letters set one under another from which a page is one set
/// in upright lines.
const UPRIGHT_LINES: usize = 12;

/// A page whose text is set in upright lines, read top to bottom and the
/// lines right to left, as the page it is when turned a quarter the other
/// way: its strings and paths with the top of each line at the left and the
/// first line at the top, so that it is laid out as any page is. None for a
/// page that is not set so. `down` tells of each string of `shown` whether
/// it is written top to bottom, and `width` is that of the page; a point
/// `(x, y)` of the page is at `(y, width - x)` of the turned one.
///
/// Programs set such a line letter by letter, each standing upright under
/// the one before, and turn the letters and digits in it a quarter; others
/// turn the whole line and its ideographs back. A page is set so where
/// more of its letters stand close under another than close beside one, or
/// most of its text is written top to bottom.
pub(super) fn upended<'a>(
    shown: &[Shown<'a>],
    down: &[bool],
    paths: &[PdfPath],
    width: f64,
) -> Option<(Vec<Shown<'a>>, Vec<PdfPath>)> {
    let letters = |s: &Shown<'_>| s.text.chars().filter(|c| !c.is_whitespace()).count();
    let size = |s: &Shown<'_>| if s.size > 0.0 { s.size } else { 10.0 };
    // A letter standing by itself: one of a line set letter by letter.
    let alone = |s: &Shown<'_>| s.upright && (1..=2).contains(&letters(s));
    let single: Vec<&Shown<'_>> = shown.iter().filter(|s| alone(s)).collect();
    let (mut under, mut beside) = (0, 0);
    if single.len() <= MAX_RIVER_LINES {
        for a in &single {
            let em = size(a);
            let near = |dx: f64, dy: f64| {
                single.iter().any(|b| {
                    let (x, y) = (b.x - a.x, b.y - a.y);
                    (x - dx).abs() <= 0.3 * em && (y - dy).abs() <= 0.3 * em
                })
            };
            under += usize::from(near(0.0, em));
            beside += usize::from(near(em, 0.0));
        }
    }
    let (turned, level) = shown
        .iter()
        .zip(down)
        .fold((0, 0), |(turned, level), (s, down)| {
            if *down {
                (turned + letters(s), level)
            } else if s.upright && !alone(s) {
                (turned, level + letters(s))
            } else {
                (turned, level)
            }
        });
    let stacked = under >= UPRIGHT_LINES && under > 2 * beside && under > level;
    let written_down = turned >= UPRIGHT_LINES && turned > 2 * (level + single.len());
    if !stacked && !written_down {
        return None;
    }
    let shown = shown
        .iter()
        .zip(down)
        .map(|(s, down)| {
            let em = size(s);
            if *down {
                // Its line runs down the page; the tops of its letters are
                // at the right.
                Shown {
                    x: s.y,
                    y: width - s.x,
                    upright: true,
                    ..*s
                }
            } else if alone(s) && stacked {
                // A letter of an upright line: as high as its size, in the
                // middle of its line.
                Shown {
                    x: s.y - 0.88 * em,
                    y: width - (s.x + s.width.max(0.0) / 2.0) + 0.3 * em,
                    width: em,
                    upright: true,
                    ..*s
                }
            } else {
                Shown {
                    x: s.y,
                    y: width - s.x,
                    upright: false,
                    ..*s
                }
            }
        })
        .collect();
    let paths = paths
        .iter()
        .map(|path| {
            let mut outline = String::with_capacity(path.outline.len());
            let mut rest = path.outline.as_str();
            while let Some(command) = rest.chars().next() {
                let end = rest[1..]
                    .find(['M', 'L', 'C', 'Z'])
                    .map_or(rest.len(), |i| i + 1);
                outline.push(command);
                let mut first = true;
                for point in rest[1..end].split(' ') {
                    let Some((x, y)) = point.split_once(',') else {
                        continue;
                    };
                    let (Ok(x), Ok(y)) = (x.parse::<f64>(), y.parse::<f64>()) else {
                        continue;
                    };
                    if !first {
                        outline.push(' ');
                    }
                    first = false;
                    outline.push_str(&format!("{:.2},{:.2}", y, width - x));
                }
                rest = &rest[end..];
            }
            PdfPath {
                outline,
                fill: path.fill.clone(),
                even_odd: path.even_odd,
                stroke: path.stroke.clone(),
                width: path.width,
            }
        })
        .collect();
    Some((shown, paths))
}

/// The address of the cell at a 1-based `column` and `row`.
fn address(column: u32, row: u32) -> String {
    let column = crate::excel::column_name(column).expect("a column of a sheet");
    format!("{column}{row}")
}

/// The sheet of a page that shows `shown`, paints `paths`, names the tables
/// `marked` and draws the figures `figures` (see [`ruled_layout`]). `sure`
/// are its tables beyond doubt ([`sure_tables`]): a box drawn against one
/// is a shape of a figure beside it, and does not rule a cell of it.
pub(super) fn layout(
    shown: &[Shown<'_>],
    paths: &[PdfPath],
    marked: &[Marked],
    figures: &[([f64; 4], bool)],
    sure: &[[f64; 4]],
    width: Option<f64>,
) -> Layout {
    let against = |path: &PdfPath| {
        boxed(path).is_some_and(|b| {
            sure.iter().any(|t| {
                let within = b[0] >= t[0] - MEET
                    && b[1] >= t[1] - MEET
                    && b[2] <= t[2] + MEET
                    && b[3] <= t[3] + MEET;
                let near = b[0] <= t[2] + 2.0 * MEET
                    && t[0] <= b[2] + 2.0 * MEET
                    && b[1] <= t[3] + 2.0 * MEET
                    && t[1] <= b[3] + 2.0 * MEET;
                near && !within
            })
        })
    };
    let (mut rules, shades, edges) = if sure.is_empty() {
        painted(paths.iter())
    } else {
        painted(paths.iter().filter(|path| !against(path)))
    };
    let edges = ruling_edges(&rules, edges, shown);
    rules.extend(edges);
    ruled_layout(shown, rules, &shades, marked, figures, width)
}

/// The table a page names by its rows and cells, whose text is that of the
/// paragraphs whose lines `units` holds; those it takes are taken from
/// `units`. None when it shows no text, or when the page rules the table:
/// each of its cells is in a ruled cell of its own (`ruled` names the ruled
/// cell a point is in, and `claims` counts the cells of the page's tables
/// in each). The rulings then show the table as it is drawn,
/// with its merged cells and the heading it repeats on a page, and its
/// paragraphs are left to them. Tables drawn into one another's rulings
/// are not ruled so, and are taken as the page names them.
///
/// Writers leave out the cells a merged cell covers, so a row may have
/// fewer cells than the table has columns. The rows with all of them say
/// where each column stands; a cell of a shorter row is of the column its
/// text stands in.
fn marked_table(
    marked: &Marked,
    units: &mut BTreeMap<usize, Vec<Fragment>>,
    shown: &[Shown<'_>],
    ruled: impl Fn([f64; 2]) -> Option<(usize, usize)>,
    claims: &BTreeMap<(usize, usize), usize>,
) -> Option<Table> {
    let mut any = false;
    let own = marked.rows.iter().flatten().all(|cell| {
        let mut within = cell
            .units
            .iter()
            .filter_map(|unit| units.get(unit))
            .map(|lines| ruled(start(&lines[0])));
        match within.next() {
            // A cell without text is in no one's way.
            None => true,
            Some(None) => false,
            Some(Some(first)) => {
                any = true;
                within.all(|next| next == Some(first)) && claims.get(&first) == Some(&1)
            }
        }
    });
    if own && any {
        return None;
    }
    // Each row's cells with their text, the columns each spans and how far
    // down it reaches.
    let mut rows: Vec<Vec<(Vec<Fragment>, usize, usize)>> = marked
        .rows
        .iter()
        .map(|cells| {
            cells
                .iter()
                .map(|cell| {
                    let texts = cell
                        .units
                        .iter()
                        .filter_map(|unit| units.remove(unit))
                        .map(|lines| paragraph(lines, shown, None))
                        .collect();
                    (texts, cell.columns.max(1), cell.rows.max(1))
                })
                .collect()
        })
        .collect();
    // Where each cell stands going by its place in its row, past the cells
    // reaching down into the row.
    let mut taken: std::collections::BTreeSet<(usize, usize)> = Default::default();
    let mut placed: Vec<Vec<usize>> = vec![];
    let mut widths = vec![];
    for (row, cells) in rows.iter().enumerate() {
        let mut column = 0;
        let mut at = vec![];
        for (_, columns, deep) in cells {
            while taken.contains(&(row, column)) {
                column += 1;
            }
            for r in row..row + deep {
                for c in column..column + columns {
                    taken.insert((r, c));
                }
            }
            at.push(column);
            column += columns;
        }
        while taken.contains(&(row, column)) {
            column += 1;
        }
        placed.push(at);
        widths.push(column);
    }
    let columns = widths.iter().copied().max().unwrap_or(0);
    if columns == 0 || columns > MAX_COLUMNS {
        return None;
    }
    if widths.iter().any(|width| *width != columns) {
        // How far the text of each column reaches in the rows that have
        // every cell.
        let mut reach: Vec<Option<(f64, f64)>> = vec![None; columns];
        for ((cells, at), _) in rows
            .iter()
            .zip(&placed)
            .zip(&widths)
            .filter(|(_, width)| **width == columns)
        {
            for ((texts, spans, _), column) in cells.iter().zip(at) {
                for text in texts.iter().filter(|_| *spans == 1) {
                    let (left, right) = reach[*column].unwrap_or((text.x0, text.x1));
                    reach[*column] = Some((left.min(text.x0), right.max(text.x1)));
                }
            }
        }
        for ((cells, at), _) in rows
            .iter()
            .zip(&mut placed)
            .zip(&widths)
            .filter(|(_, width)| **width != columns)
        {
            let mut least = 0;
            for ((texts, spans, _), column) in cells.iter().zip(at.iter_mut()) {
                let extent = texts.iter().fold(None, |extent: Option<(f64, f64)>, text| {
                    let (left, right) = extent.unwrap_or((text.x0, text.x1));
                    Some((left.min(text.x0), right.max(text.x1)))
                });
                // The column whose text the cell's overlaps most, else the
                // nearest; never left of the cell before it.
                let best = extent.and_then(|(left, right)| {
                    (least..columns)
                        .filter_map(|c| Some((c, reach[c]?)))
                        .map(|(c, (l, r))| {
                            let apart = (l - right).max(left - r);
                            (c, apart)
                        })
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(c, _)| c)
                });
                *column = best.unwrap_or((*column).max(least)).min(columns - 1);
                least = (*column + spans).min(columns - 1);
            }
        }
    }
    // A writer that names no merged cell at all (Word) still leaves out
    // the cells one covers along a row, and writes an empty cell for each
    // one covers down a column. In its shorter rows each cell reaches up
    // to the next. The first, where it is words standing in a column of
    // numbers, is the label of the row set to the right of the columns it
    // covers, and starts in the first. A cell whose text stands lower than
    // the texts of its row, half way to a row under it, covers the empty
    // cells under it down to that row.
    let plain = rows
        .iter()
        .flatten()
        .all(|(_, columns, deep)| *columns == 1 && *deep == 1);
    if plain {
        let written = |texts: &[Fragment]| -> String {
            texts
                .iter()
                .flat_map(|text| &text.pieces)
                .map(|piece| shown[piece.string].text)
                .collect()
        };
        let digits = |text: &str| text.chars().any(|c| c.is_ascii_digit());
        // The columns whose cells under the heading rows are all numbers.
        let numbers: Vec<bool> = (0..columns)
            .map(|column| {
                let mut cells = rows
                    .iter()
                    .zip(&placed)
                    .zip(&widths)
                    .skip(marked.header_rows.max(1))
                    .filter(|(_, width)| **width == columns)
                    .filter_map(|((cells, at), _)| {
                        let n = at.iter().position(|c| *c == column)?;
                        Some(written(&cells[n].0)).filter(|text| !text.is_empty())
                    })
                    .peekable();
                cells.peek().is_some() && cells.all(|text| digits(&text))
            })
            .collect();
        for ((cells, at), width) in rows.iter_mut().zip(&mut placed).zip(&widths) {
            let rising = at.windows(2).all(|pair| pair[0] < pair[1]);
            if *width == columns || cells.is_empty() || !rising {
                continue;
            }
            let label = written(&cells[0].0);
            if !label.is_empty() && !digits(&label) && numbers[at[0]] {
                at[0] = 0;
            }
            for i in 0..cells.len() {
                let end = at.get(i + 1).copied().unwrap_or(at[i] + 1);
                cells[i].1 = end - at[i];
            }
        }
        // Where the texts of each row stand, but for those of a column.
        let level = |rows: &[Vec<(Vec<Fragment>, usize, usize)>], row: usize, but: usize| {
            let ys: Vec<f64> = rows[row]
                .iter()
                .zip(&placed[row])
                .filter(|(_, column)| **column != but)
                .flat_map(|((texts, ..), _)| texts.iter().map(|text| text.y))
                .collect();
            (!ys.is_empty()).then(|| ys.iter().sum::<f64>() / ys.len() as f64)
        };
        let cell_at = |row: usize, column: usize| placed[row].iter().position(|c| *c == column);
        for row in 0..rows.len() {
            for i in 0..rows[row].len() {
                let column = placed[row][i];
                let (texts, wide, _) = &rows[row][i];
                let [text] = texts.as_slice() else {
                    continue;
                };
                if *wide != 1 || text.y != text.last {
                    continue;
                }
                let Some(own) = level(&rows, row, column) else {
                    continue;
                };
                // The empty cells under it, and the row whose texts stand
                // as far under the text as those of its own stand over it.
                let empty = (row + 1..rows.len())
                    .take_while(|under| {
                        cell_at(*under, column)
                            .is_some_and(|n| rows[*under][n].0.is_empty() && rows[*under][n].1 == 1)
                    })
                    .count();
                let down = (1..=empty).find(|n| {
                    level(&rows, row + n, column).is_some_and(|under| {
                        (text.y - (own + under) / 2.0).abs() <= 0.25 * text.size
                    })
                });
                if let Some(down) = down.filter(|_| text.y - own > 0.25 * text.size) {
                    rows[row][i].2 = down + 1;
                }
            }
        }
    }
    let mut cells = vec![];
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    let mut depth = rows.len();
    for (row, (row_cells, at)) in rows.into_iter().zip(placed).enumerate() {
        for ((texts, spans, deep), column) in row_cells.into_iter().zip(at) {
            for text in &texts {
                bounds = [
                    bounds[0].min(text.x0),
                    bounds[1].min(text.top()),
                    bounds[2].max(text.x1),
                    bounds[3].max(text.bottom()),
                ];
            }
            if !texts.is_empty() {
                let (right, bottom) = ((column + spans).min(columns), row + deep);
                depth = depth.max(bottom);
                cells.push(([column, row, right - 1, bottom - 1], cell_pieces(texts)));
            }
        }
    }
    if cells.is_empty() {
        return None;
    }
    // Rows the tags mark as headers; a table tagged without any tells none.
    let header_rows = Some(marked.header_rows).filter(|rows| *rows > 0 && *rows < depth);
    Some(Table {
        plain: false,
        bounds,
        columns,
        rows: depth,
        cells,
        blanks: vec![],
        fills: vec![],
        ruled: false,
        header_rows,
    })
}

/// The point by which a text is in a ruled cell: a little into its first
/// line.
fn start(text: &Fragment) -> [f64; 2] {
    [
        text.x0 + (0.25 * text.size).min((text.x1 - text.x0) / 2.0),
        text.y - 0.3 * text.size,
    ]
}

/// Where the words of `rows` (lines top to bottom, each left to right)
/// leave a gap running down them, as the columns of a table do: from where
/// to where it is left free, and the first and the last line it runs
/// through. The gap is as
/// wide as texts stand apart ([`FRAMED_TEXT_GAP`]) on the line it is found
/// on, three lines or more one after another leave it free, and two or
/// more of them have words on both sides of it.
fn gaps_down(rows: &[Vec<Word>]) -> Vec<([f64; 2], usize, usize)> {
    // What line `j` leaves of the band `a..b`: a word that reaches into the
    // band takes the side of it the word stands nearer, so that lines whose
    // texts are long and short leave the same gap whichever is looked at
    // first. None when they leave less than `least`; and whether the line
    // has words on both sides of what it leaves.
    let left = |j: usize, a: f64, b: f64, least: f64| -> Option<(f64, f64, bool)> {
        let (mut a, mut b) = (a, b);
        let (mut before, mut after) = (false, false);
        for word in &rows[j] {
            if word.x1 <= a {
                before = true;
            } else if word.x0 >= b {
                after = true;
            } else if word.x0 - a >= b - word.x1 {
                b = word.x0;
                after = true;
            } else {
                a = word.x1;
                before = true;
            }
            if b - a < least {
                return None;
            }
        }
        Some((a, b, before && after))
    };
    let mut found: Vec<([f64; 2], usize, usize)> = vec![];
    for (j, row) in rows.iter().enumerate() {
        for pair in row.windows(2) {
            let size = pair[0].size.min(pair[1].size);
            let (mut a, mut b) = (pair[0].x1, pair[1].x0);
            if b - a < FRAMED_TEXT_GAP * size {
                continue;
            }
            let least = 0.5 * size;
            let (mut first, mut last, mut both) = (j, j, 1);
            for k in (0..j).rev() {
                let Some((a1, b1, sides)) = left(k, a, b, least) else {
                    break;
                };
                (a, b, first) = (a1, b1, k);
                both += usize::from(sides);
            }
            for k in j + 1..rows.len() {
                let Some((a1, b1, sides)) = left(k, a, b, least) else {
                    break;
                };
                (a, b, last) = (a1, b1, k);
                both += usize::from(sides);
            }
            // One gap however many lines it was found from.
            let known = found
                .iter()
                .any(|(gap, from, to)| gap[0] < b && a < gap[1] && *from <= last && first <= *to);
            if last - first >= 2 && both >= 2 && !known {
                found.push(([a, b], first, last));
            }
        }
    }
    found
}

/// The rulings a table leaves undrawn, where its texts show them: a table
/// ruled about its rows alone, or about its columns alone, and one a scan
/// or a fax lost lines of, holds in one ruled cell what stands in rows and
/// columns of its own. Each is told only where the texts leave little doubt:
///
/// - ruled cells one under another between the same rulings (rows ruled
///   without their columns), or one alone, whose lines leave a gap running
///   down them hold columns, parted along the gap; one of several lines
///   holds rows too: a line begins one unless it holds a text in one column
///   alone under a line that holds more, the line a text of that column was
///   wrapped onto;
/// - ruled cells side by side of one height, whose texts stand on four lines
///   or more together, are columns ruled without their rows, parted between
///   the lines as above.
fn undrawn(lattices: &[Lattice], words: &[Word]) -> Vec<Rule> {
    use std::collections::BTreeSet;
    let mut rules = vec![];
    let between = |above: &[Word], under: &[Word]| {
        let bottom = above
            .iter()
            .map(|w| w.y + 0.2 * w.size)
            .fold(f64::MIN, f64::max);
        let top = under
            .iter()
            .map(|w| w.y - 0.8 * w.size)
            .fold(f64::MAX, f64::min);
        (bottom + top) / 2.0
    };
    // The lines of `rows` that begin a row, the first left out, where each
    // word is of the column `column` gives it.
    let begins = |rows: &[Vec<Word>], column: &dyn Fn(&Word) -> usize| -> Vec<usize> {
        let mut starts = vec![];
        let mut held: BTreeSet<usize> = BTreeSet::new();
        for (i, row) in rows.iter().enumerate() {
            let here: BTreeSet<usize> = row.iter().map(column).collect();
            let wrapped = i > 0 && here.len() == 1 && held.len() > 1 && held.is_superset(&here);
            if !wrapped {
                if i > 0 {
                    starts.push(i);
                }
                held.clear();
            }
            held.extend(here);
        }
        starts
    };
    for lattice in lattices {
        let mut held: Vec<Vec<Word>> = vec![vec![]; lattice.spans.len()];
        for word in words.iter().filter(|word| word.upright) {
            let at = [
                word.x0 + (0.25 * word.size).min((word.x1 - word.x0) / 2.0),
                word.y - 0.3 * word.size,
            ];
            if let Some(region) = lattice.region_at(at[0], at[1]) {
                held[region].push(*word);
            }
        }
        let bounds = |region: usize| {
            let [c0, r0, c1, r1] = lattice.spans[region];
            [
                lattice.xs[c0],
                lattice.ys[r0],
                lattice.xs[c1 + 1],
                lattice.ys[r1 + 1],
            ]
        };
        // Cells one under another between the same rulings, or one alone,
        // whose lines leave gaps running down them: columns, parted along
        // the gaps through all of the cells, and in a cell of several
        // lines rows.
        let mut stacks: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
        for (region, [c0, _, c1, _]) in lattice.spans.iter().enumerate() {
            if !held[region].is_empty() {
                stacks.entry((*c0, *c1)).or_default().push(region);
            }
        }
        for mut stack in stacks.into_values() {
            stack.sort_by_key(|region| lattice.spans[*region][1]);
            let mut from = 0;
            while from < stack.len() {
                let mut to = from + 1;
                while to < stack.len()
                    && lattice.spans[stack[to]][1] == lattice.spans[stack[to - 1]][3] + 1
                {
                    to += 1;
                }
                let run = &stack[from..to];
                from = to;
                // The lines of the cells, and the cell each is of.
                let mut rows = vec![];
                let mut of = vec![];
                for region in run {
                    for row in lines(held[*region].clone()) {
                        rows.push(row);
                        of.push(*region);
                    }
                }
                // Along the ruling the table draws in the gap elsewhere,
                // where it draws one: the head of a table keeps the lines
                // its body lost.
                let gaps: Vec<(f64, usize, usize)> = gaps_down(&rows)
                    .into_iter()
                    .map(|([a, b], first, last)| {
                        let middle = (a + b) / 2.0;
                        let drawn = lattice
                            .xs
                            .iter()
                            .filter(|x| a < **x && **x < b)
                            .min_by(|p, q| (**p - middle).abs().total_cmp(&(**q - middle).abs()));
                        (drawn.copied().unwrap_or(middle), first, last)
                    })
                    .collect();
                if gaps.is_empty() {
                    continue;
                }
                let mut parts: Vec<f64> = gaps.iter().map(|(x, ..)| *x).collect();
                parts.sort_by(f64::total_cmp);
                let column = |word: &Word| {
                    let middle = (word.x0 + word.x1) / 2.0;
                    parts.partition_point(|x| *x < middle)
                };
                for (x, first, last) in gaps {
                    rules.push(Rule {
                        level: false,
                        at: x,
                        from: bounds(of[first])[1],
                        to: bounds(of[last])[3],
                    });
                }
                let mut first = 0;
                while first < rows.len() {
                    let region = of[first];
                    let count = of[first..].iter().take_while(|r| **r == region).count();
                    let cell = &rows[first..first + count];
                    let b = bounds(region);
                    for start in begins(cell, &column) {
                        rules.push(Rule {
                            level: true,
                            at: between(&cell[start - 1], &cell[start]),
                            from: b[0],
                            to: b[2],
                        });
                    }
                    first += count;
                }
            }
        }
        // Columns ruled without their rows: cells of one height side by
        // side.
        let mut high: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
        for (region, [_, r0, _, r1]) in lattice.spans.iter().enumerate() {
            if !held[region].is_empty() {
                high.entry((*r0, *r1)).or_default().push(region);
            }
        }
        for mut run in high.into_values() {
            run.sort_by_key(|region| lattice.spans[*region][0]);
            if run.len() < 2 {
                continue;
            }
            let all: Vec<Word> = run
                .iter()
                .flat_map(|region| held[*region].clone())
                .collect();
            let rows = lines(all);
            let column = |word: &Word| {
                let middle = (word.x0 + word.x1) / 2.0;
                lattice.xs.partition_point(|x| *x < middle)
            };
            let side_by_side = rows
                .iter()
                .filter(|row| row.iter().map(column).collect::<BTreeSet<_>>().len() > 1)
                .count();
            if side_by_side < 4 {
                continue;
            }
            let (left, right) = (bounds(run[0])[0], bounds(run[run.len() - 1])[2]);
            for start in begins(&rows, &column) {
                rules.push(Rule {
                    level: true,
                    at: between(&rows[start - 1], &rows[start]),
                    from: left,
                    to: right,
                });
            }
        }
    }
    rules
}

/// The sheet of a page that shows `shown`, is ruled by `rules`, has the
/// areas `shades` filled with a colour and names the tables `marked`.
///
/// `figures` are the boxes of the figures the page draws, each with whether
/// it is a diagram of boxes. The lines of a figure (its boxes and the lines
/// joining them) rule no table: rulings in a figure are a table only when
/// they hold text in four or more cells of two or more columns and rows,
/// and never in a diagram of boxes. The text of a figure that is in no such
/// table is read row by row where the figure stands, a row a line of it,
/// and is no table however its labels are set.
pub(crate) fn ruled_layout(
    shown: &[Shown<'_>],
    rules: Vec<Rule>,
    shades: &[Shade],
    marked: &[Marked],
    figures: &[([f64; 4], bool)],
    width: Option<f64>,
) -> Layout {
    let mut tables = vec![];
    // The strings of each paragraph the page names are one text; a table
    // it names takes those of its cells.
    let mut held: BTreeMap<usize, Vec<Word>> = BTreeMap::new();
    let mut units = BTreeMap::new();
    let words: Vec<Word> = shown
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.text.is_empty())
        .map(|(string, s)| Word {
            string,
            x0: s.x,
            x1: s.x + s.width.max(0.0),
            y: s.y,
            size: if s.size > 0.0 { s.size } else { 10.0 },
            upright: s.upright,
        })
        .collect();
    let (held_words, words): (Vec<Word>, Vec<Word>) = words
        .into_iter()
        .partition(|word| shown[word.string].unit.is_some());
    for word in held_words {
        if let Some(unit) = shown[word.string].unit {
            held.entry(unit).or_default().push(word);
        }
    }
    for (unit, words) in held {
        let lines = drawn_lines(words, shown);
        if !lines.is_empty() {
            units.insert(unit, lines);
        }
    }
    let (mut lattices, mut spare) = lattices_and_spare(rules.clone());
    // A table ruled in part is ruled out by where its texts stand. A page
    // that names its paragraphs and tables has said what its texts are.
    if units.is_empty() {
        let more = undrawn(&lattices, &words);
        if !more.is_empty() {
            let mut rules = rules;
            rules.extend(more);
            (lattices, spare) = lattices_and_spare(rules);
        }
    }
    let ruled = |[x, y]: [f64; 2]| {
        lattices
            .iter()
            .enumerate()
            .filter_map(|(i, lattice)| Some((i, lattice.region_at(x, y)?)))
            .min_by(|a, b| lattices[a.0].area(a.1).total_cmp(&lattices[b.0].area(b.1)))
    };
    // How many cells of the tables the page names start in each ruled cell.
    let mut claims: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for cell in marked
        .iter()
        .flat_map(|marked| marked.rows.iter().flatten())
    {
        let within: std::collections::BTreeSet<(usize, usize)> = cell
            .units
            .iter()
            .filter_map(|unit| units.get(unit))
            .filter_map(|lines| ruled(start(&lines[0])))
            .collect();
        for region in within {
            *claims.entry(region).or_default() += 1;
        }
    }
    for marked in marked {
        tables.extend(marked_table(marked, &mut units, shown, ruled, &claims));
    }
    // A string, or a paragraph, is of the smallest ruled cell it starts in.
    let within = |lattices: &[Lattice], [x, y]: [f64; 2]| {
        lattices
            .iter()
            .enumerate()
            .filter_map(|(i, lattice)| Some((i, lattice.region_at(x, y)?)))
            .min_by(|a, b| lattices[a.0].area(a.1).total_cmp(&lattices[b.0].area(b.1)))
    };
    // The figure a point is in, and the words and texts of each figure
    // that are in no table.
    let drawn_at = |[x, y]: [f64; 2]| {
        figures
            .iter()
            .position(|(b, _)| (b[0]..=b[2]).contains(&x) && (b[1]..=b[3]).contains(&y))
    };
    let mut drawn_words: Vec<Vec<Word>> = vec![vec![]; figures.len()];
    let mut drawn: Vec<Vec<Fragment>> = vec![vec![]; figures.len()];
    let mut free = vec![];
    for word in words {
        let at = [
            word.x0 + (0.25 * word.size).min((word.x1 - word.x0) / 2.0),
            word.y - 0.3 * word.size,
        ];
        match (within(&lattices, at), drawn_at(at)) {
            (Some((lattice, region)), _) => lattices[lattice].words[region].push(word),
            (None, Some(figure)) => drawn_words[figure].push(word),
            (None, None) => free.push(word),
        }
    }
    let mut items = vec![];
    for lines in units.into_values() {
        let at = start(&lines[0]);
        match (within(&lattices, at), drawn_at(at)) {
            (Some((lattice, region)), _) => {
                // The paragraph may run to the right edge of its cell.
                let lattice = &mut lattices[lattice];
                let right = lattice.xs[lattice.spans[region][2] + 1];
                lattice.texts[region].push(paragraph(lines, shown, Some(right)));
            }
            (None, Some(figure)) => drawn[figure].push(paragraph(lines, shown, None)),
            (None, None) => items.push(paragraph(lines, shown, None)),
        }
    }
    for mut lattice in lattices {
        let bounds = [
            lattice.xs[0],
            lattice.ys[0],
            lattice.xs[lattice.xs.len() - 1],
            lattice.ys[lattice.ys.len() - 1],
        ];
        let whole = (bounds[2] - bounds[0]) * (bounds[3] - bounds[1]);
        let mut held = vec![];
        for region in 0..lattice.spans.len() {
            let mut texts = line_texts(std::mem::take(&mut lattice.words[region]), shown);
            texts.append(&mut lattice.texts[region]);
            if !texts.is_empty() {
                held.push((region, texts));
            }
        }
        let (columns, rows) = (lattice.columns(), lattice.ys.len() - 1);
        // The lines of a figure are its boxes, not a table.
        if let Some(figure) = figures.iter().position(|(b, diagram)| {
            bounds[0] >= b[0] - MEET
                && bounds[1] >= b[1] - MEET
                && bounds[2] <= b[2] + MEET
                && bounds[3] <= b[3] + MEET
                && (*diagram || held.len() < 4 || columns < 2 || rows < 2)
        }) {
            drawn[figure].extend(held.into_iter().flat_map(|(_, texts)| texts));
            continue;
        }
        let mut cells = vec![];
        let mut fills = vec![];
        let mut filled = vec![false; lattice.spans.len()];
        for (region, texts) in held {
            let [c0, r0, c1, r1] = lattice.spans[region];
            let pieces = ruled_cell(texts, shown, lattice.xs[c0], lattice.xs[c1 + 1]);
            if pieces.is_empty() {
                continue;
            }
            filled[region] = true;
            let centre = [
                (lattice.xs[c0] + lattice.xs[c1 + 1]) / 2.0,
                (lattice.ys[r0] + lattice.ys[r1 + 1]) / 2.0,
            ];
            fills.push(shade_at(shades, centre, 0.8 * whole));
            cells.push((lattice.spans[region], pieces));
        }
        if cells.is_empty() {
            continue;
        }
        // A box ruled over several columns or rows is one cell though it
        // holds no text, as the boxes of a form to be filled in are.
        let blanks = (0..lattice.spans.len())
            .filter(|region| !filled[*region] && lattice.shut[*region])
            .map(|region| lattice.spans[region])
            .filter(|[c0, r0, c1, r1]| c0 != c1 || r0 != r1)
            .collect();
        tables.push(Table {
            plain: false,
            bounds,
            columns,
            rows,
            header_rows: None,
            cells,
            blanks,
            fills,
            ruled: true,
        });
    }
    // The text of each figure, a row a line of it, where the figure stands.
    for (mut texts, words) in drawn.into_iter().zip(drawn_words) {
        for line in lines(words) {
            texts.extend(fragments(&line, shown, true));
        }
        // It stands where its text is: a figure may reach over a table.
        let bounds = texts
            .iter()
            .fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, t| {
                [
                    b[0].min(t.x0),
                    b[1].min(t.top()),
                    b[2].max(t.x1),
                    b[3].max(t.bottom()),
                ]
            });
        texts.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x0.total_cmp(&b.x0)));
        let mut rows: Vec<Vec<Fragment>> = vec![];
        for text in texts {
            match rows.last_mut() {
                Some(row) if text.y - row[0].y <= 0.3 * text.size.min(row[0].size) => {
                    row.push(text);
                }
                _ => rows.push(vec![text]),
            }
        }
        if rows.is_empty() {
            continue;
        }
        let mut cells = vec![];
        for (row, mut texts) in rows.into_iter().enumerate() {
            texts.sort_by(|a, b| a.x0.total_cmp(&b.x0));
            for (column, text) in texts.into_iter().enumerate() {
                let column = column.min(MAX_COLUMNS - 1);
                cells.push(([column, row, column, row], text.pieces));
            }
        }
        tables.push(Table {
            plain: true,
            bounds,
            columns: cells.iter().map(|(span, _)| span[0] + 1).max().unwrap_or(1),
            rows: cells.iter().map(|(span, _)| span[1] + 1).max().unwrap_or(1),
            header_rows: Some(0),
            cells,
            blanks: vec![],
            fills: vec![],
            ruled: false,
        });
    }
    // The texts of each line, parted where texts stand apart and where a
    // narrower gap runs down the lines between columns.
    // The rows a page sets apart without ruling their columns are tables
    // where their texts stand in columns. Between the lines of such rows
    // texts stand apart at a narrower gap than elsewhere: a cell is set
    // close to the next where the columns are narrow.
    let taken: Vec<[f64; 4]> = tables
        .iter()
        .map(|table| table.bounds)
        .chain(figures.iter().map(|(bounds, _)| *bounds))
        .collect();
    let frames = frames(&spare, shades, &taken);
    let set_apart = |word: &Word| {
        let at = [word.x0, word.y - 0.3 * word.size];
        frames.iter().any(|frame| {
            (frame.bounds[0] - MEET..=frame.bounds[2] + MEET).contains(&at[0])
                && (frame.bounds[1]..=frame.bounds[3]).contains(&at[1])
        })
    };
    let mut texts: Vec<Fragment> = items;
    let free = lines(free);
    for (line, parts) in free.iter().zip(rivers(&free, shown)) {
        let gap = if line.first().is_some_and(set_apart) {
            FRAMED_TEXT_GAP
        } else {
            TEXT_GAP
        };
        let mut from = 0;
        for to in parts.into_iter().chain([line.len()]) {
            texts.extend(fragments_apart(&line[from..to], shown, Some(gap)));
            from = to;
        }
    }
    for frame in &frames {
        tables.extend(framed(frame, &mut texts, shown, shades));
    }
    let mut items: Vec<Item> = texts.into_iter().map(Item::Text).collect();
    items.extend((0..tables.len()).map(Item::Table));
    let mut free = Free {
        tables: &tables,
        shown,
        out: vec![],
    };
    free.lay(items);
    // A page that names its paragraphs has said which lines are one text.
    let named = shown.iter().any(|s| s.unit.is_some());
    let blocks = match width {
        Some(width) if !named => paragraphs(free.out, shown, width),
        _ => free.out,
    };
    let mut layout = Layout::default();
    let mut palette: Vec<u32> = vec![];
    let mut row = 1u32;
    for block in blocks {
        match block {
            Block::Row(texts) => {
                for (column, text) in texts.into_iter().enumerate() {
                    // Texts beyond the columns of a sheet join the last.
                    match layout.cells.last_mut() {
                        Some(last) if column >= MAX_COLUMNS => {
                            let first = last.pieces.len();
                            last.pieces.extend(text.pieces);
                            last.pieces[first].before = " ";
                        }
                        _ => layout.cells.push(Cell {
                            column: column as u32 + 1,
                            row,
                            pieces: text.pieces,
                            fill: 0,
                            ruled: false,
                        }),
                    }
                }
                row += 1;
            }
            Block::Table(mut table) => {
                if table.fills.len() == table.cells.len() {
                    let mut both: Vec<_> = table.cells.into_iter().zip(table.fills).collect();
                    both.sort_by_key(|((span, _), _)| (span[1], span[0]));
                    (table.cells, table.fills) = both.into_iter().unzip();
                } else {
                    table.fills.clear();
                    table.cells.sort_by_key(|(span, _)| (span[1], span[0]));
                }
                if table.plain {
                    // Texts beyond the columns of a sheet join the last.
                    let mut last = None;
                    for ([column, line, ..], pieces) in table.cells {
                        if last == Some((column, line))
                            && let Some(cell) = layout.cells.last_mut()
                        {
                            let first = cell.pieces.len();
                            cell.pieces.extend(pieces);
                            cell.pieces[first].before = " ";
                            continue;
                        }
                        last = Some((column, line));
                        layout.cells.push(Cell {
                            column: column as u32 + 1,
                            row: row + line as u32,
                            pieces,
                            fill: 0,
                            ruled: false,
                        });
                    }
                    row += table.rows as u32;
                    continue;
                }
                let mut fills = table.fills.into_iter();
                for ([c0, r0, c1, r1], pieces) in table.cells {
                    // The colours of the page by the order they are met in.
                    let fill = match fills.next().unwrap_or(0) {
                        0 => 0,
                        colour => {
                            let at = palette.iter().position(|seen| *seen == colour);
                            at.unwrap_or_else(|| {
                                palette.push(colour);
                                palette.len() - 1
                            }) as u32
                                + 1
                        }
                    };
                    let (column, top) = (c0 as u32 + 1, row + r0 as u32);
                    if [c0, r0] != [c1, r1] {
                        layout.merges.push(format!(
                            "{}:{}",
                            address(column, top),
                            address(c1 as u32 + 1, row + r1 as u32)
                        ));
                    }
                    layout.cells.push(Cell {
                        column,
                        row: top,
                        pieces,
                        fill,
                        ruled: table.ruled,
                    });
                }
                for [c0, r0, c1, r1] in table.blanks {
                    layout.merges.push(format!(
                        "{}:{}",
                        address(c0 as u32 + 1, row + r0 as u32),
                        address(c1 as u32 + 1, row + r1 as u32)
                    ));
                }
                let last = row + table.rows as u32 - 1;
                layout.table_bounds.push(table.bounds);
                let mut definition = json!({
                    "name":format!("table-{}", layout.tables.len() + 1),
                    "range":format!("{}:{}", address(1, row), address(table.columns as u32, last)),
                    "totals_rows":0});
                if let Some(header_rows) = table.header_rows {
                    definition["header_rows"] = json!(header_rows);
                }
                layout.tables.push(definition);
                row = last + 1;
            }
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strings of size 10 at `(x, y)`, each as wide as half its size a
    /// character.
    fn shown<'a>(strings: &[(&'a str, f64, f64)]) -> Vec<Shown<'a>> {
        strings
            .iter()
            .map(|(text, x, y)| Shown {
                text,
                x: *x,
                y: *y,
                width: text.chars().count() as f64 * 5.0,
                size: 10.0,
                upright: true,
                invisible: false,
                unit: None,
            })
            .collect()
    }

    /// [`layout`] of a page that names no tables.
    fn layout(shown: &[Shown<'_>], paths: &[PdfPath]) -> Layout {
        super::layout(shown, paths, &[], &[], &[], Some(600.0))
    }

    fn line(x0: f64, y0: f64, x1: f64, y1: f64) -> PdfPath {
        PdfPath {
            outline: format!("M{x0:.2},{y0:.2}L{x1:.2},{y1:.2}"),
            fill: None,
            even_odd: false,
            stroke: Some("000000".into()),
            width: 0.5,
        }
    }

    /// A rectangle filled with `colour`.
    fn area(x0: f64, y0: f64, x1: f64, y1: f64, colour: &str) -> PdfPath {
        PdfPath {
            outline: format!("M{x0:.2},{y0:.2}L{x1:.2},{y0:.2}L{x1:.2},{y1:.2}L{x0:.2},{y1:.2}Z"),
            fill: Some(colour.into()),
            even_odd: false,
            stroke: None,
            width: 0.0,
        }
    }

    /// Three rows of texts in three columns, 100 wide and 20 high from
    /// (100, 100), the heading of the last two columns one text over both.
    fn tiled_texts() -> Vec<Shown<'static>> {
        shown(&[
            ("Item", 105.0, 114.0),
            ("Period", 205.0, 114.0),
            ("Bolt", 105.0, 134.0),
            ("12", 205.0, 134.0),
            ("34", 305.0, 134.0),
            ("Nut", 105.0, 154.0),
            ("56", 205.0, 154.0),
            ("78", 305.0, 154.0),
        ])
    }

    /// Cells filled each as a box of its own, a gap between them, are the
    /// cells of a table: a box over two columns is one merged cell.
    #[test]
    fn filled_cells_a_gap_apart_are_ruled_by_their_sides() {
        let shown = tiled_texts();
        let mut paths = vec![
            area(100.0, 100.0, 196.0, 116.0, "DDEBF7"),
            area(200.0, 100.0, 396.0, 116.0, "DDEBF7"),
        ];
        for row in 1..3 {
            for column in 0..3 {
                let (x, y) = (100.0 + 100.0 * column as f64, 100.0 + 20.0 * row as f64);
                paths.push(area(x, y, x + 96.0, y + 16.0, "F2F2F2"));
            }
        }
        let read = layout(&shown, &paths);
        assert_eq!(read.merges, ["B1:C1"]);
        assert_eq!(read.tables.len(), 1);
        assert_eq!(
            texts(&read, &shown),
            pairs(&[
                ("A1", "Item"),
                ("B1", "Period"),
                ("A2", "Bolt"),
                ("B2", "12"),
                ("C2", "34"),
                ("A3", "Nut"),
                ("B3", "56"),
                ("C3", "78"),
            ])
        );
    }

    /// A white line is a ruling where it lies over a colour: cells filled
    /// alike are parted by the white lines drawn between them.
    #[test]
    fn white_lines_over_a_colour_are_rulings() {
        let shown = tiled_texts();
        let white = |x0: f64, y0: f64, x1: f64, y1: f64| PdfPath {
            stroke: Some("FFFFFF".into()),
            width: 2.0,
            ..line(x0, y0, x1, y1)
        };
        let paths = vec![
            area(100.0, 100.0, 400.0, 160.0, "F2F2F2"),
            white(100.0, 120.0, 400.0, 120.0),
            white(100.0, 140.0, 400.0, 140.0),
            white(200.0, 100.0, 200.0, 160.0),
            white(300.0, 120.0, 300.0, 160.0),
        ];
        let read = layout(&shown, &paths);
        assert_eq!(read.merges, ["B1:C1"]);
        assert_eq!(texts(&read, &shown).len(), 8);
        // On the ground of the page the same lines are not seen.
        let unseen = layout(&shown, &paths[1..]);
        assert!(unseen.merges.is_empty(), "{:?}", unseen.merges);
    }

    /// A page set in upright lines, letter under letter and the lines right
    /// to left, is read as the page turned a quarter: each line one text,
    /// the line at the right first. A page set in level lines is left as
    /// it is.
    #[test]
    fn upright_lines_are_read_top_to_bottom_and_right_to_left() {
        let lines = [
            "あいうえおかきくけこさしすせ",
            "たちつてとなにぬねのはひふへ",
        ];
        let letters: Vec<(String, f64, f64)> = lines
            .iter()
            .enumerate()
            .flat_map(|(line, text)| {
                text.chars().enumerate().map(move |(at, letter)| {
                    (
                        letter.to_string(),
                        300.0 - 20.0 * line as f64,
                        100.0 + 10.0 * at as f64,
                    )
                })
            })
            .collect();
        let placed: Vec<(&str, f64, f64)> = letters
            .iter()
            .map(|(text, x, y)| (text.as_str(), *x, *y))
            .collect();
        let page = shown(&placed);
        let down = vec![false; page.len()];
        let (turned, paths) = upended(&page, &down, &[], 400.0).expect("a page of upright lines");
        let read = super::layout(&turned, &paths, &[], &[], &[], Some(600.0));
        let texts: Vec<String> = texts(&read, &turned).into_iter().map(|(_, t)| t).collect();
        assert_eq!(texts.concat(), lines.concat());
        assert!(texts.len() <= 2, "{texts:?}");
        assert!(read.tables.is_empty());

        let level = shown(&[
            ("あいうえおかきくけこさしすせ", 100.0, 100.0),
            ("たちつてとなにぬねのはひふへ", 100.0, 120.0),
        ]);
        assert!(upended(&level, &[false, false], &[], 400.0).is_none());
    }

    /// A box ruled over two columns is one cell though it holds no text.
    #[test]
    fn empty_boxes_over_columns_are_merged_cells() {
        let shown = shown(&[
            ("Name", 105.0, 114.0),
            ("Date", 105.0, 134.0),
            ("2026", 205.0, 134.0),
            ("05", 305.0, 134.0),
        ]);
        let paths = vec![
            line(100.0, 100.0, 400.0, 100.0),
            line(100.0, 120.0, 400.0, 120.0),
            line(100.0, 140.0, 400.0, 140.0),
            line(100.0, 100.0, 100.0, 140.0),
            line(200.0, 100.0, 200.0, 140.0),
            line(300.0, 120.0, 300.0, 140.0),
            line(400.0, 100.0, 400.0, 140.0),
        ];
        let read = layout(&shown, &paths);
        assert_eq!(read.merges, ["B1:C1"]);
    }

    /// Two cells filled alike that touch show no edge between them: where
    /// the texts of such a row stand in the columns the other rows show, the
    /// row is not one merged cell.
    #[test]
    fn a_row_filled_as_one_is_parted_where_its_texts_stand_in_columns() {
        let shown = shown(&[
            ("Author", 105.0, 114.0),
            ("Ito", 205.0, 114.0),
            ("Version", 105.0, 134.0),
            ("2.5", 205.0, 134.0),
            ("Number", 105.0, 154.0),
            ("DOC-8527", 205.0, 154.0),
        ]);
        let paths = vec![
            area(100.0, 100.0, 200.0, 120.0, "DDEBF7"),
            area(100.0, 120.0, 300.0, 140.0, "F2F2F2"),
            area(100.0, 140.0, 200.0, 160.0, "DDEBF7"),
        ];
        let read = layout(&shown, &paths);
        assert!(read.merges.is_empty(), "{:?}", read.merges);
        assert_eq!(texts(&read, &shown).len(), 6);
    }

    /// The cells of a layout as `(address, text)`.
    fn texts(layout: &Layout, shown: &[Shown<'_>]) -> Vec<(String, String)> {
        layout
            .cells
            .iter()
            .map(|cell| {
                (
                    address(cell.column, cell.row),
                    composed(&cell.pieces, |i| shown[i].text),
                )
            })
            .collect()
    }

    fn pairs(cells: &[(&str, &str)]) -> Vec<(String, String)> {
        cells
            .iter()
            .map(|(a, t)| ((*a).to_owned(), (*t).to_owned()))
            .collect()
    }

    #[test]
    fn strings_of_a_line_are_one_text_in_the_order_they_are_read() {
        // Drawn out of order and in pieces: a heading a character at a
        // time, words a space apart, and a line under them.
        let shown = shown(&[
            ("second line", 50.0, 130.0),
            ("書", 60.0, 100.0),
            ("world", 130.0, 115.0),
            ("仕", 50.0, 100.0),
            ("Hello", 50.0, 115.0),
            ("様", 55.0, 100.0),
            (",", 75.0, 115.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "仕様書"),
                ("A2", "Hello,"),
                ("B2", "world"),
                ("A3", "second line")
            ])
        );
        assert!(layout.tables.is_empty() && layout.merges.is_empty());
    }

    #[test]
    fn a_gap_between_words_is_a_space_but_not_between_japanese_characters() {
        let shown = shown(&[
            ("Order", 50.0, 100.0),
            ("number", 79.0, 100.0),
            ("受", 50.0, 120.0),
            ("注", 65.0, 120.0),
        ]);
        assert_eq!(
            texts(&layout(&shown, &[]), &shown),
            pairs(&[("A1", "Order number"), ("A2", "受注")])
        );
    }

    #[test]
    fn rulings_that_cross_are_a_table_with_its_merged_cells() {
        // Three columns and three rows; the first row is one cell, and the
        // last two rows of the first column are one.
        let mut paths = vec![];
        for y in [100.0, 120.0, 140.0, 160.0] {
            let from = if y == 140.0 { 200.0 } else { 100.0 };
            paths.push(line(from, y, 400.0, y));
        }
        for x in [100.0, 200.0, 300.0, 400.0] {
            let from = if x == 200.0 || x == 300.0 {
                120.0
            } else {
                100.0
            };
            paths.push(line(x, from, x, 160.0));
        }
        let shown = shown(&[
            ("9", 305.0, 155.0),
            ("Title", 105.0, 115.0),
            ("above", 100.0, 80.0),
            ("key", 105.0, 135.0),
            ("a", 205.0, 135.0),
            ("b", 305.0, 135.0),
            ("two", 205.0, 150.0),
            ("lines", 205.0, 158.0),
            ("below", 100.0, 190.0),
        ]);
        let layout = layout(&shown, &paths);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "above"),
                ("A2", "Title"),
                ("A3", "key"),
                ("B3", "a"),
                ("C3", "b"),
                ("B4", "two\nlines"),
                ("C4", "9"),
                ("A5", "below"),
            ])
        );
        assert_eq!(layout.merges, ["A2:C2", "A3:A4"]);
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A2:C4","totals_rows":0})]
        );
    }

    /// A box about a table, drawn as four lines.
    fn boxed_table(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<PdfPath> {
        vec![
            line(x0, y0, x1, y0),
            line(x0, y1, x1, y1),
            line(x0, y0, x0, y1),
            line(x1, y0, x1, y1),
        ]
    }

    /// The texts of `rows` lines in three columns, the first line at `y`.
    fn three_columns(rows: usize, y: f64) -> Vec<(String, f64, f64)> {
        (0..rows)
            .flat_map(|row| {
                [60.0, 160.0, 260.0]
                    .into_iter()
                    .enumerate()
                    .map(move |(column, x)| {
                        let name = ["a", "b", "c"][column];
                        (format!("{name}{}", row + 1), x, y + 20.0 * row as f64)
                    })
            })
            .collect()
    }

    fn cells_of(layout: &Layout, shown: &[Shown<'_>]) -> Vec<String> {
        texts(layout, shown)
            .into_iter()
            .map(|(address, text)| format!("{address}={text}"))
            .collect()
    }

    #[test]
    fn a_table_ruled_about_its_rows_alone_or_its_columns_alone_has_both() {
        let strings = three_columns(4, 115.0);
        let strings: Vec<(&str, f64, f64)> = strings
            .iter()
            .map(|(t, x, y)| (t.as_str(), *x, *y))
            .collect();
        let shown = shown(&strings);
        let expected: Vec<String> = (1..=4)
            .flat_map(|row| ["A", "B", "C"].map(|c| (c, row)))
            .map(|(c, row)| format!("{c}{row}={}{row}", c.to_lowercase()))
            .collect();
        // Rows ruled, columns not.
        let mut paths = boxed_table(50.0, 100.0, 350.0, 180.0);
        paths.extend([120.0, 140.0, 160.0].map(|y| line(50.0, y, 350.0, y)));
        let rows = layout(&shown, &paths);
        assert_eq!(cells_of(&rows, &shown), expected);
        assert_eq!(rows.tables[0]["range"], "A1:C4");
        assert!(rows.merges.is_empty(), "{:?}", rows.merges);
        // Columns ruled, rows not.
        let mut paths = boxed_table(50.0, 100.0, 350.0, 180.0);
        paths.extend([150.0, 250.0].map(|x| line(x, 100.0, x, 180.0)));
        let columns = layout(&shown, &paths);
        assert_eq!(cells_of(&columns, &shown), expected);
        assert_eq!(columns.tables[0]["range"], "A1:C4");
        assert!(columns.merges.is_empty(), "{:?}", columns.merges);
    }

    #[test]
    fn a_ruled_cell_holding_rows_and_columns_is_parted_and_a_wrapped_line_is_not() {
        // A head ruled off, and under it one cell of all the rest: a table
        // whose inner lines a scan lost. The second line of `b2` is wrapped.
        let mut strings = three_columns(4, 115.0);
        strings.push(("more".into(), 160.0, 146.0));
        let strings: Vec<(&str, f64, f64)> = strings
            .iter()
            .map(|(t, x, y)| (t.as_str(), *x, *y))
            .collect();
        let shown = shown(&strings);
        let mut paths = boxed_table(50.0, 100.0, 350.0, 180.0);
        paths.push(line(50.0, 120.0, 350.0, 120.0));
        paths.extend([150.0, 250.0].map(|x| line(x, 100.0, x, 120.0)));
        let read = layout(&shown, &paths);
        assert_eq!(
            cells_of(&read, &shown),
            [
                "A1=a1",
                "B1=b1",
                "C1=c1",
                "A2=a2",
                "B2=b2
more",
                "C2=c2",
                "A3=a3",
                "B3=b3",
                "C3=c3",
                "A4=a4",
                "B4=b4",
                "C4=c4"
            ]
        );
        assert!(read.merges.is_empty(), "{:?}", read.merges);
        // A cell of lines that leave no gap is one text.
        let one = shown_one();
        let read = layout(&one, &boxed_table(50.0, 100.0, 350.0, 180.0));
        assert_eq!(read.cells.len(), 1);
    }

    /// Three lines of running text.
    fn shown_one() -> Vec<Shown<'static>> {
        shown(&[
            ("These lines run on from one", 60.0, 115.0),
            ("to the next as a paragraph", 60.0, 127.0),
            ("does in the cell of a form.", 60.0, 139.0),
        ])
    }

    #[test]
    fn thin_filled_rectangles_and_dashes_rule_a_table_and_shading_heads_it() {
        let fill = |x0: f64, y0: f64, x1: f64, y1: f64, color: &str| PdfPath {
            outline: format!("M{x0:.2},{y0:.2}L{x1:.2},{y0:.2} {x1:.2},{y1:.2} {x0:.2},{y1:.2}Z"),
            fill: Some(color.into()),
            even_odd: false,
            stroke: None,
            width: 1.0,
        };
        let mut paths = vec![fill(100.0, 100.0, 300.0, 120.0, "D9D9D9")];
        for y in [100.0, 120.0, 140.0] {
            paths.push(fill(100.0, y - 0.5, 300.0, y + 0.5, "000000"));
        }
        for x in [100.0, 200.0, 300.0] {
            // Dashes two points long, a point apart.
            let mut y = 100.0;
            while y < 140.0 {
                paths.push(line(x, y, x, (y + 2.0_f64).min(140.0)));
                y += 3.0;
            }
        }
        let shown = shown(&[
            ("Name", 105.0, 115.0),
            ("Value", 205.0, 115.0),
            ("x", 105.0, 135.0),
            ("1", 205.0, 135.0),
        ]);
        let layout = layout(&shown, &paths);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[("A1", "Name"), ("B1", "Value"), ("A2", "x"), ("B2", "1")])
        );
        // The shading of the first row is told by the fill of its cells,
        // from which the rows that head the table are read.
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A1:B2","totals_rows":0})]
        );
        let looks: Vec<(u32, bool)> = layout.cells.iter().map(|c| (c.fill, c.ruled)).collect();
        assert_eq!(looks, [(1, true), (1, true), (0, true), (0, true)]);
    }

    #[test]
    fn a_frame_around_text_and_an_underline_are_not_tables() {
        let paths = vec![
            line(40.0, 90.0, 300.0, 90.0),
            line(40.0, 140.0, 300.0, 140.0),
            line(40.0, 90.0, 40.0, 140.0),
            line(300.0, 90.0, 300.0, 140.0),
            line(50.0, 162.0, 120.0, 162.0),
        ];
        let shown = shown(&[("framed note", 50.0, 110.0), ("underlined", 50.0, 160.0)]);
        let layout = layout(&shown, &paths);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[("A1", "framed note"), ("A2", "underlined")])
        );
        assert!(layout.tables.is_empty());
    }

    #[test]
    fn lines_set_in_the_same_columns_are_a_table_without_rulings() {
        let shown = shown(&[
            ("Item list", 50.0, 80.0),
            ("Code", 50.0, 100.0),
            ("Name", 150.0, 100.0),
            ("Price", 300.0, 100.0),
            ("A-1", 50.0, 114.0),
            ("Bolt", 150.0, 114.0),
            ("120", 300.0, 114.0),
            ("A-2", 50.0, 128.0),
            ("300", 300.0, 128.0),
            (
                "Prices are per piece and exclude tax where one applies.",
                50.0,
                150.0,
            ),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "Item list"),
                ("A2", "Code"),
                ("B2", "Name"),
                ("C2", "Price"),
                ("A3", "A-1"),
                ("B3", "Bolt"),
                ("C3", "120"),
                ("A4", "A-2"),
                ("C4", "300"),
                (
                    "A5",
                    "Prices are per piece and exclude tax where one applies."
                ),
            ])
        );
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A2:C4","totals_rows":0})]
        );
    }

    #[test]
    fn columns_of_running_text_are_read_one_after_another() {
        // Two columns whose lines do not share baselines, under a title
        // across both.
        let mut strings = vec![("A title across both columns of the page", 50.0, 60.0)];
        let left = ["left one", "left two", "left three", "left four"];
        let right = ["right one", "right two", "right three"];
        for (i, text) in left.iter().enumerate() {
            strings.push((text, 50.0, 100.0 + 14.0 * i as f64));
        }
        for (i, text) in right.iter().enumerate() {
            strings.push((text, 320.0, 105.0 + 17.0 * i as f64));
        }
        let shown = shown(&strings);
        let layout = layout(&shown, &[]);
        let read: Vec<String> = texts(&layout, &shown).into_iter().map(|(_, t)| t).collect();
        assert_eq!(
            read,
            [
                "A title across both columns of the page",
                "left one",
                "left two",
                "left three",
                "left four",
                "right one",
                "right two",
                "right three"
            ]
        );
        assert!(layout.tables.is_empty());
        assert!(layout.cells.iter().all(|cell| cell.column == 1));
    }

    #[test]
    fn headings_over_indented_text_are_read_line_by_line() {
        let shown = shown(&[
            ("1. Scope", 40.0, 100.0),
            (
                "The first section says what the document covers.",
                100.0,
                114.0,
            ),
            ("It runs over two lines.", 100.0, 128.0),
            ("2. Terms", 40.0, 142.0),
            ("The second section defines its terms.", 100.0, 156.0),
        ]);
        let layout = layout(&shown, &[]);
        let read: Vec<String> = texts(&layout, &shown).into_iter().map(|(_, t)| t).collect();
        assert_eq!(
            read,
            [
                "1. Scope",
                "The first section says what the document covers.",
                "It runs over two lines.",
                "2. Terms",
                "The second section defines its terms."
            ]
        );
        assert!(layout.tables.is_empty());
    }

    #[test]
    fn tables_side_by_side_are_read_left_then_right() {
        let mut paths = vec![];
        for left in [100.0, 400.0] {
            for y in [100.0, 120.0, 140.0] {
                paths.push(line(left, y, left + 200.0, y));
            }
            for x in [0.0, 100.0, 200.0] {
                paths.push(line(left + x, 100.0, left + x, 140.0));
            }
        }
        let shown = shown(&[
            ("r1", 405.0, 115.0),
            ("l1", 105.0, 115.0),
            ("r2", 505.0, 135.0),
            ("l2", 205.0, 135.0),
        ]);
        let layout = layout(&shown, &paths);
        // A row is left empty between them: the right table stands beside
        // the left one, not under it.
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[("A1", "l1"), ("B2", "l2"), ("A4", "r1"), ("B5", "r2")])
        );
        assert_eq!(layout.tables.len(), 2);
        assert_eq!(layout.tables[1]["range"], "A4:B5");
    }

    /// `strings` with the unit each is of.
    fn held<'a>(strings: &[(&'a str, f64, f64, Option<usize>)]) -> Vec<Shown<'a>> {
        let plain: Vec<(&str, f64, f64)> =
            strings.iter().map(|(t, x, y, _)| (*t, *x, *y)).collect();
        let mut shown = shown(&plain);
        for (shown, (.., unit)) in shown.iter_mut().zip(strings) {
            shown.unit = *unit;
        }
        shown
    }

    #[test]
    fn the_lines_of_a_paragraph_a_page_names_are_one_text() {
        let shown = held(&[
            // Wrapped where the next word would not fit, and ended early.
            ("A paragraph that the page wraps", 50.0, 100.0, Some(0)),
            ("where its line is full.", 50.0, 114.0, Some(0)),
            ("Ended here", 50.0, 128.0, Some(0)),
            ("and begun again.", 50.0, 142.0, Some(0)),
            // Japanese wraps without a space; a word broken at a hyphen too.
            ("受注を登録すると在庫を", 50.0, 170.0, Some(1)),
            ("引き当てる", 50.0, 184.0, Some(1)),
            // Not of a paragraph: line by line.
            ("page 1", 50.0, 220.0, None),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                (
                    "A1",
                    "A paragraph that the page wraps where its line is full.\nEnded here\nand begun again."
                ),
                ("A2", "受注を登録すると在庫を引き当てる"),
                ("A3", "page 1"),
            ])
        );
    }

    #[test]
    fn a_paragraph_running_into_the_next_column_is_read_column_by_column() {
        // One paragraph in two columns whose lines stand at the same
        // heights, drawn in the order it is read.
        let shown = held(&[
            ("Running text set in two", 50.0, 100.0, Some(0)),
            ("columns goes down the", 50.0, 114.0, Some(0)),
            ("first and then on up", 50.0, 128.0, Some(0)),
            ("into the second, where", 300.0, 100.0, Some(0)),
            ("it ends.", 300.0, 114.0, Some(0)),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[(
                "A1",
                "Running text set in two columns goes down the first and then on up into the second, where it ends."
            )])
        );
    }

    #[test]
    fn a_paragraph_in_a_ruled_cell_wraps_at_the_edge_of_the_cell() {
        // A cell 28 wide and one 372 wide. Each string is 5 wide a
        // character: after "NOT", "NULL" does not fit in the narrow cell,
        // so the line was wrapped; after "1:first", "2:second" fits in the
        // wide one, so the line was ended. A character a line is text
        // written downwards.
        let mut paths = vec![];
        for y in [100.0, 160.0, 220.0] {
            paths.push(line(100.0, y, 500.0, y));
        }
        for x in [100.0, 128.0, 500.0] {
            paths.push(line(x, 100.0, x, 220.0));
        }
        let shown = held(&[
            ("NOT", 105.0, 120.0, Some(0)),
            ("NULL", 105.0, 134.0, Some(0)),
            ("1:first", 205.0, 120.0, Some(1)),
            ("2:second", 205.0, 134.0, Some(1)),
            ("受", 105.0, 180.0, Some(2)),
            ("注", 105.0, 194.0, Some(2)),
            ("票", 105.0, 208.0, Some(2)),
        ]);
        let layout = layout(&shown, &paths);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "NOT NULL"),
                ("B1", "1:first\n2:second"),
                ("A2", "受注票")
            ])
        );
    }

    #[test]
    fn a_table_a_page_names_is_that_table_without_rulings() {
        // A heading cell across two columns and three rows of cells, one
        // of two paragraphs; nothing is ruled, and the columns are ragged.
        let shown = held(&[
            ("Before", 50.0, 80.0, None),
            ("Order", 50.0, 100.0, Some(0)),
            ("No", 50.0, 114.0, Some(1)),
            ("Customer and address", 70.0, 114.0, Some(2)),
            ("7", 50.0, 128.0, Some(3)),
            ("Acme", 70.0, 128.0, Some(4)),
            ("Osaka", 70.0, 142.0, Some(5)),
            ("After", 50.0, 170.0, None),
        ]);
        let cell = |units: &[usize], columns: usize| MarkedCell {
            units: units.to_vec(),
            columns,
            rows: 1,
        };
        let marked = [Marked {
            rows: vec![
                vec![cell(&[0], 2)],
                vec![cell(&[1], 1), cell(&[2], 1)],
                vec![cell(&[3], 1), cell(&[4, 5], 1)],
            ],
            header_rows: 2,
        }];
        let layout = super::layout(&shown, &[], &marked, &[], &[], Some(600.0));
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "Before"),
                ("A2", "Order"),
                ("A3", "No"),
                ("B3", "Customer and address"),
                ("A4", "7"),
                ("B4", "Acme\nOsaka"),
                ("A5", "After"),
            ])
        );
        assert_eq!(layout.merges, ["A2:B2"]);
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A2:B4","header_rows":2,"totals_rows":0})]
        );
    }

    #[test]
    fn a_table_named_without_its_merged_cells_shows_them_by_where_its_text_stands() {
        // As Word names a table: no cell says what it spans. The label of
        // the two records stands between their lines over an empty cell.
        // The row of the total has two cells for four columns, its label
        // set to the right of the three it covers, in a column of numbers.
        let shown = held(&[
            ("区分", 50.0, 100.0, Some(0)),
            ("品名", 100.0, 100.0, Some(1)),
            ("数量", 160.0, 100.0, Some(2)),
            ("金額", 220.0, 100.0, Some(3)),
            ("部品", 50.0, 121.0, Some(4)),
            ("ねじ", 100.0, 114.0, Some(5)),
            ("2", 165.0, 114.0, Some(6)),
            ("10", 220.0, 114.0, Some(7)),
            ("ばね", 100.0, 128.0, Some(8)),
            ("3", 165.0, 128.0, Some(9)),
            ("20", 220.0, 128.0, Some(10)),
            ("合計", 160.0, 142.0, Some(11)),
            ("30", 220.0, 142.0, Some(12)),
        ]);
        let cell = |units: &[usize]| MarkedCell {
            units: units.to_vec(),
            columns: 1,
            rows: 1,
        };
        let marked = [Marked {
            rows: vec![
                vec![cell(&[0]), cell(&[1]), cell(&[2]), cell(&[3])],
                vec![cell(&[4]), cell(&[5]), cell(&[6]), cell(&[7])],
                vec![cell(&[]), cell(&[8]), cell(&[9]), cell(&[10])],
                vec![cell(&[11]), cell(&[12])],
            ],
            header_rows: 1,
        }];
        let layout = super::layout(&shown, &[], &marked, &[], &[], Some(600.0));
        assert_eq!(
            texts(&layout, &shown)[4..],
            pairs(&[
                ("A2", "部品"),
                ("B2", "ねじ"),
                ("C2", "2"),
                ("D2", "10"),
                ("B3", "ばね"),
                ("C3", "3"),
                ("D3", "20"),
                ("A4", "合計"),
                ("D4", "30"),
            ])
        );
        assert_eq!(layout.merges, ["A2:A3", "A4:C4"]);
    }

    #[test]
    fn a_space_in_the_names_of_a_column_parts_no_columns() {
        // Each name is a family name of two letters, a space as wide on
        // every line, and a given name: no line leaves the gap wider.
        let mut strings = vec![
            ("No", 40.0, 100.0),
            ("氏名", 108.0, 100.0),
            ("内線", 200.0, 100.0),
        ];
        let names = [
            ("佐藤", "健"),
            ("渡辺", "恵"),
            ("山本", "翔"),
            ("小林", "直樹"),
            ("高橋", "誠"),
        ];
        let numbers = ["1", "2", "3", "4", "5"];
        let lines = ["196", "318", "126", "170", "126"];
        for (n, (family, given)) in names.iter().enumerate() {
            let y = 114.0 + 14.0 * n as f64;
            strings.push((numbers[n], 40.0, y));
            strings.push((family, 100.0, y));
            strings.push((given, 115.5, y));
            strings.push((lines[n], 200.0, y));
        }
        let shown = shown(&strings);
        let laid = layout(&shown, &[]);
        let read: Vec<String> = texts(&laid, &shown).into_iter().map(|(_, t)| t).collect();
        assert_eq!(read[..6], ["No", "氏名", "内線", "1", "佐藤健", "196"]);
        assert_eq!(read.len(), 18, "{read:?}");
    }

    #[test]
    fn long_rules_a_gap_apart_are_two_and_the_strokes_of_a_dashed_line_one() {
        let rule = |from: f64, to: f64| Rule {
            level: false,
            at: 100.0,
            from,
            to,
        };
        // The sides of two tables one over the other, three points apart.
        let sides = super::joined(vec![rule(10.0, 100.0), rule(103.0, 200.0)]);
        assert_eq!(sides.len(), 2);
        // A line drawn cell by cell, and a dashed one.
        let cells = super::joined(vec![rule(10.0, 100.0), rule(100.5, 200.0)]);
        assert_eq!(cells, [rule(10.0, 200.0)]);
        let dashes = super::joined(
            (0..20)
                .map(|n| rule(7.0 * f64::from(n), 7.0 * f64::from(n) + 4.0))
                .collect(),
        );
        assert_eq!(dashes, [rule(0.0, 137.0)]);
    }

    /// The edge found by the runs is the one comparing every line finds.
    #[test]
    fn the_edge_of_a_column_is_the_one_every_line_beside_shows() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = |n: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            f64::from((state % u64::from(n)) as u32)
        };
        let (mut shown, mut hidden, mut together_shown) = (0, 0, 0);
        for page in 0..3000 {
            let size = 10.0;
            // Lines of one, two or three columns, some of which end together.
            let lines: Vec<Line> = (0..1 + page % 23)
                .map(|_| {
                    let x0 = 50.0 + 180.0 * below(1 + page % 3) + 5.0 * below(4);
                    let x1 = match below(3) as u32 {
                        0 => x0 + 150.0,
                        1 => x0 + 145.0 + below(12),
                        _ => x0 + below(300),
                    };
                    let within = if below(4) == 0.0 { x1 - size } else { x1 };
                    Line {
                        size,
                        x0,
                        x1,
                        within,
                    }
                })
                .collect();
            let held = Lines::of(lines.iter().copied());
            for line in &lines {
                let beside: Vec<_> = lines
                    .iter()
                    .filter(|f| f.x0 < line.x1 && line.x0 < f.x1)
                    .collect();
                let right = beside.iter().map(|f| f.within).fold(line.within, f64::max);
                let left = beside.iter().map(|f| f.x0).fold(line.x0, f64::min);
                let reach = beside.iter().filter(|f| f.x1 >= right - 1.5 * size).count();
                let together = beside
                    .iter()
                    .filter(|f| (f.x1 - line.x1).abs() <= 0.25 * size)
                    .count();
                let own = together >= 3 && line.x1 >= right - 2.0 * size;
                let right = if own { line.x1 } else { right };
                let edge =
                    (reach >= 2 || (400.0 - right - left).abs() <= 1.5 * size).then_some(right);
                assert_eq!(held.edge(line, 400.0), edge, "{line:?} of {lines:?}");
                shown += usize::from(edge.is_some());
                hidden += usize::from(edge.is_none());
                together_shown += usize::from(edge.is_some() && own);
            }
        }
        assert!(
            shown > 1000 && hidden > 1000 && together_shown > 1000,
            "{shown} {hidden} {together_shown}"
        );
    }

    #[test]
    fn paragraphs_side_by_side_are_the_cells_of_a_table_however_close() {
        // Cells that touch, as a table without rulings sets them when its
        // columns are as narrow as their text; a row lacks its first cell.
        let shown = held(&[
            ("Kind", 50.0, 100.0, Some(0)),
            ("Name", 80.0, 100.0, Some(1)),
            ("Need", 150.0, 100.0, Some(2)),
            ("Note", 171.0, 100.0, Some(3)),
            ("Head", 50.0, 114.0, Some(4)),
            ("Customer code", 80.0, 114.0, Some(5)),
            ("must", 150.0, 114.0, Some(6)),
            ("shown at once", 171.0, 114.0, Some(7)),
            ("Customer", 80.0, 128.0, Some(8)),
            ("read only", 171.0, 128.0, Some(9)),
            (
                "A paragraph under the table that runs across its columns.",
                50.0,
                150.0,
                Some(10),
            ),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "Kind"),
                ("B1", "Name"),
                ("C1", "Need"),
                ("D1", "Note"),
                ("A2", "Head"),
                ("B2", "Customer code"),
                ("C2", "must"),
                ("D2", "shown at once"),
                ("B3", "Customer"),
                ("D3", "read only"),
                (
                    "A4",
                    "A paragraph under the table that runs across its columns."
                ),
            ])
        );
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A1:D3","totals_rows":0})]
        );
    }

    #[test]
    fn a_few_lines_with_a_text_set_apart_do_not_make_the_page_a_table() {
        // A heading, a title and a footer over and under a table of two
        // lines: the table is those two lines, in their three columns.
        let shown = shown(&[
            ("Header", 90.0, 46.0),
            ("A title wider than a column", 90.0, 96.0),
            ("Product", 90.0, 160.0),
            ("Quantity", 234.0, 160.0),
            ("Price", 378.0, 160.0),
            ("Original product", 90.0, 184.0),
            ("2", 234.0, 184.0),
            ("1200.5", 378.0, 184.0),
            ("Footer", 90.0, 750.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "Header"),
                ("A2", "A title wider than a column"),
                ("A3", "Product"),
                ("B3", "Quantity"),
                ("C3", "Price"),
                ("A4", "Original product"),
                ("B4", "2"),
                ("C4", "1200.5"),
                ("A5", "Footer"),
            ])
        );
        assert_eq!(layout.tables.len(), 1);
        assert_eq!(layout.tables[0]["range"], "A3:C4");
    }

    #[test]
    fn a_named_table_takes_its_columns_from_its_full_rows_and_yields_to_rulings() {
        // The second row lacks the cell a merged cell above covers: its
        // cells are of the columns their text stands in.
        let strings = [
            ("Group", 50.0, 100.0, Some(0)),
            ("Item", 120.0, 100.0, Some(1)),
            ("Count", 200.0, 100.0, Some(2)),
            ("Parts", 50.0, 114.0, Some(3)),
            ("Bolt", 120.0, 114.0, Some(4)),
            ("7", 200.0, 114.0, Some(5)),
            ("Nut", 120.0, 128.0, Some(6)),
            ("9", 200.0, 128.0, Some(7)),
        ];
        let shown = held(&strings);
        let cell = |unit: usize| MarkedCell {
            units: vec![unit],
            columns: 1,
            rows: 1,
        };
        let marked = [Marked {
            rows: vec![
                vec![cell(0), cell(1), cell(2)],
                vec![cell(3), cell(4), cell(5)],
                vec![cell(6), cell(7)],
            ],
            header_rows: 1,
        }];
        let named = super::layout(&shown, &[], &marked, &[], &[], Some(600.0));
        assert_eq!(
            texts(&named, &shown)[6..],
            pairs(&[("B3", "Nut"), ("C3", "9")])
        );
        assert_eq!(named.tables[0]["range"], "A1:C3");
        assert!(named.merges.is_empty());

        // Ruled, each cell in a ruled cell of its own, the table is read
        // from its rulings, which show the merged cell.
        let mut paths = vec![];
        for y in [88.0, 104.0, 118.0, 132.0] {
            let from = if y == 118.0 { 110.0 } else { 40.0 };
            paths.push(line(from, y, 260.0, y));
        }
        for x in [40.0, 110.0, 190.0, 260.0] {
            paths.push(line(x, 88.0, x, 132.0));
        }
        let ruled = super::layout(&shown, &paths, &marked, &[], &[], Some(600.0));
        assert_eq!(ruled.merges, ["A2:A3"]);
        assert_eq!(texts(&ruled, &shown), texts(&named, &shown));
    }

    #[test]
    fn an_edit_is_written_to_the_strings_it_changes() {
        let strings = ["受", "注", "管理", "No", "12"];
        let pieces: Vec<Piece> = [(0, ""), (1, ""), (2, ""), (3, "\n"), (4, " ")]
            .into_iter()
            .map(|(string, before)| Piece { string, before })
            .collect();
        let text = |i: usize| strings[i];
        assert_eq!(composed(&pieces, text), "受注管理\nNo 12");
        let changed = |after: &str| distribute(&pieces, text, after);
        assert!(changed("受注管理\nNo 12").unwrap().is_empty());
        // Within one string, and typed over several: the first takes it.
        assert_eq!(
            changed("受注管理\nNo 34").unwrap(),
            BTreeMap::from([(4, "34".to_owned())])
        );
        assert_eq!(
            changed("販売管理\nNo 12").unwrap(),
            BTreeMap::from([(0, "販売".to_owned()), (1, String::new())])
        );
        assert_eq!(
            changed("受注管理部\nNo 12").unwrap(),
            BTreeMap::from([(2, "管理部".to_owned())])
        );
        assert_eq!(
            changed("\nNo 12").unwrap(),
            BTreeMap::from([(0, String::new()), (1, String::new()), (2, String::new())])
        );
        // The line break and the space are where the page places strings.
        for after in ["受注管理 No 12", "受注管理\nNo12"] {
            let error = changed(after).unwrap_err().to_string();
            assert!(error.contains("space or line break"), "{error}");
        }
    }

    #[test]
    fn the_lines_of_a_figure_rule_no_table_and_its_text_is_read_row_by_row() {
        // Two boxes joined by a line, a label in each and one over the
        // line, above a ruled table of two columns and two rows.
        let mut paths = vec![];
        for x in [100.0, 260.0] {
            paths.extend([
                line(x, 100.0, x + 100.0, 100.0),
                line(x, 130.0, x + 100.0, 130.0),
                line(x, 100.0, x, 130.0),
                line(x + 100.0, 100.0, x + 100.0, 130.0),
            ]);
        }
        paths.push(line(200.0, 115.0, 260.0, 115.0));
        for y in [200.0, 220.0, 240.0] {
            paths.push(line(100.0, y, 300.0, y));
        }
        for x in [100.0, 200.0, 300.0] {
            paths.push(line(x, 200.0, x, 240.0));
        }
        let shown = shown(&[
            ("Order", 110.0, 120.0),
            ("Stock", 270.0, 120.0),
            ("many", 215.0, 110.0),
            ("Key", 105.0, 214.0),
            ("Kind", 205.0, 214.0),
            ("a", 105.0, 234.0),
            ("b", 205.0, 234.0),
        ]);
        // Read from its lines alone, the figure is a table of its own.
        let read = layout(&shown, &paths);
        assert_eq!(read.tables.len(), 2, "{:?}", read.tables);
        // As a figure it is rows of its text; the table below stays one.
        let figure = [([100.0, 100.0, 360.0, 130.0], false)];
        let read = super::layout(&shown, &paths, &[], &figure, &[], Some(600.0));
        assert_eq!(read.tables.len(), 1);
        assert_eq!(read.tables[0]["range"], "A3:B4");
        assert!(read.merges.is_empty(), "{:?}", read.merges);
        assert_eq!(
            texts(&read, &shown),
            pairs(&[
                ("A1", "many"),
                ("A2", "Order"),
                ("B2", "Stock"),
                ("A3", "Key"),
                ("B3", "Kind"),
                ("A4", "a"),
                ("B4", "b"),
            ])
        );
        // Rulings in a figure that hold text in four cells of two columns
        // and rows are a table still, unless the figure is a diagram of
        // boxes.
        let around = [([90.0, 90.0, 370.0, 250.0], false)];
        let read = super::layout(&shown, &paths, &[], &around, &[], Some(600.0));
        assert_eq!(read.tables.len(), 1, "{:?}", read.tables);
        let boxes = [([90.0, 90.0, 370.0, 250.0], true)];
        let read = super::layout(&shown, &paths, &[], &boxes, &[], Some(600.0));
        assert!(read.tables.is_empty(), "{:?}", read.tables);
        assert_eq!(read.cells.len(), 7);
    }

    #[test]
    fn a_box_drawn_against_a_table_does_not_rule_a_cell_of_it() {
        // A ruled table of two columns and two rows with text in each
        // cell, and a box with a label drawn against its last ruling.
        let mut paths = vec![];
        for y in [100.0, 120.0, 140.0] {
            paths.push(line(100.0, y, 300.0, y));
        }
        for x in [100.0, 200.0, 300.0] {
            paths.push(line(x, 100.0, x, 140.0));
        }
        paths.push(PdfPath {
            outline: "M100.00,142.00L200.00,142.00 200.00,170.00 100.00,170.00Z".into(),
            fill: None,
            even_odd: false,
            stroke: Some("000000".into()),
            width: 0.5,
        });
        let shown = shown(&[
            ("Key", 105.0, 114.0),
            ("Kind", 205.0, 114.0),
            ("a", 105.0, 134.0),
            ("b", 205.0, 134.0),
            ("Start", 105.0, 160.0),
        ]);
        // Read with the box, the table has a third row holding its label.
        let read = super::layout(&shown, &paths, &[], &[], &[], Some(600.0));
        assert_eq!(read.tables[0]["range"], "A1:B3");
        // The table is one beyond doubt without the box, and is read so.
        let sure = sure_tables(&shown, &paths);
        assert_eq!(sure.len(), 1);
        assert_eq!(sure[0].map(f64::round), [100.0, 100.0, 300.0, 140.0]);
        let read = super::layout(&shown, &paths, &[], &[], &sure, Some(600.0));
        assert_eq!(read.tables[0]["range"], "A1:B2");
        assert_eq!(
            texts(&read, &shown)[4],
            ("A3".to_owned(), "Start".to_owned())
        );
        // Rulings with text in fewer than four cells are not beyond doubt.
        assert!(sure_tables(&shown[..3], &paths).is_empty());
    }

    #[test]
    fn a_cell_wrapped_onto_lines_is_one_cell_of_a_table_without_rulings() {
        // The second column of the first row is wrapped onto a line of its
        // own, on which the first column has nothing.
        let shown = shown(&[
            ("Item", 50.0, 100.0),
            ("Note", 150.0, 100.0),
            ("A-1", 50.0, 114.0),
            ("this text is long enough to wrap onto", 150.0, 114.0),
            ("the next line.", 150.0, 128.0),
            ("A-2", 50.0, 142.0),
            ("short.", 150.0, 142.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "Item"),
                ("B1", "Note"),
                ("A2", "A-1"),
                ("B2", "this text is long enough to wrap onto the next line."),
                ("A3", "A-2"),
                ("B3", "short."),
            ])
        );
        assert_eq!(layout.tables[0]["range"], "A1:B3");
        // A value as long as its column is wide is not wrapped: the row
        // under it is a row.
        let values = shown_values();
        let read = super::layout(&values, &[], &[], &[], &[], Some(600.0));
        assert_eq!(read.tables[0]["range"], "A1:B3");
        assert_eq!(read.cells.len(), 6);
    }

    /// A key and a value on each of three lines, the first value a code as
    /// long as its column is wide.
    fn shown_values() -> Vec<Shown<'static>> {
        shown(&[
            ("Number", 50.0, 100.0),
            ("DOC-2026-0142-REV-A", 150.0, 100.0),
            ("Author", 50.0, 114.0),
            ("Yamada", 150.0, 114.0),
            ("State", 50.0, 128.0),
            ("Approved", 150.0, 128.0),
        ])
    }

    #[test]
    fn texts_of_different_lengths_side_by_side_are_not_a_table() {
        // A note of two lines beside a list of three: their first two lines
        // stand in two columns, and the list runs on.
        let note = shown(&[
            ("Note: no updates at night", 50.0, 100.0),
            ("two servers", 300.0, 100.0),
            ("from two to four", 50.0, 114.0),
            ("watched daily", 300.0, 114.0),
            ("backed up nightly", 300.0, 128.0),
        ]);
        let read = layout(&note, &[]);
        assert!(read.tables.is_empty(), "{:?}", read.tables);
        assert_eq!(read.cells.len(), 5);
        // Lists side by side are lists, though their items stand in rows.
        let shown = shown(&[
            ("- enter the order", 50.0, 100.0),
            ("- print the slip", 300.0, 100.0),
            ("- reserve the stock", 50.0, 114.0),
            ("- send the invoice", 300.0, 114.0),
            ("- ship the goods", 50.0, 128.0),
            ("- check the payment", 300.0, 128.0),
        ]);
        let layout = layout(&shown, &[]);
        assert!(layout.tables.is_empty(), "{:?}", layout.tables);
        let read: Vec<String> = texts(&layout, &shown).into_iter().map(|(_, t)| t).collect();
        assert_eq!(
            read[..3],
            [
                "- enter the order",
                "- reserve the stock",
                "- ship the goods"
            ]
        );
    }

    /// The texts of a page 400 points wide with the `lines` of size 10
    /// (text, x and y of each), in the order they are read.
    fn read_of(lines: &[(&str, f64, f64)]) -> Vec<String> {
        let shown = shown(lines);
        let laid = super::layout(&shown, &[], &[], &[], &[], Some(400.0));
        assert!(laid.tables.is_empty(), "{:?}", laid.tables);
        texts(&laid, &shown).into_iter().map(|(_, t)| t).collect()
    }

    #[test]
    fn lines_wrapped_at_the_edge_of_their_column_are_one_paragraph() {
        // Lines of sixty letters reach from 50 to 350 on a page 400 wide. A
        // line short of the edge ends its paragraph, and so does a wider
        // step down to the next.
        let full = |c: &str| c.repeat(60);
        let (a, b, c, d) = (full("あ"), full("い"), full("う"), full("え"));
        let read = read_of(&[
            ("見出し", 50.0, 80.0),
            (&a, 50.0, 100.0),
            (&b, 50.0, 116.0),
            ("ここで終わる。", 50.0, 132.0),
            (&c, 50.0, 148.0),
            (&d, 50.0, 172.0),
            ("最後の行。", 50.0, 188.0),
        ]);
        assert_eq!(
            read,
            [
                "見出し".to_owned(),
                format!("{a}{b}ここで終わる。"),
                c.clone(),
                format!("{d}最後の行。"),
            ]
        );
        // Words are a space apart where a line was wrapped between them.
        let read = read_of(&[
            (
                "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll",
                50.0,
                100.0,
            ),
            (
                "mmmm nnnn oooo pppp qqqq rrrr ssss tttt uuuu vvvv wwww xxxx",
                50.0,
                116.0,
            ),
            ("yyyy zzzz.", 50.0, 132.0),
        ]);
        assert_eq!(
            read,
            [
                "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp qqqq rrrr ssss tttt uuuu vvvv wwww xxxx yyyy zzzz."
            ]
        );
    }

    #[test]
    fn a_mark_hung_past_the_edge_of_a_column_is_not_its_edge() {
        // Lines of sixty letters reach from 50 to 350. One ends in a mark
        // hung past the edge, at 355: a line a letter short of the edge,
        // which the next letter did not fit after, was wrapped all the
        // same, though it ends two letters short of the mark.
        let full = "あ".repeat(60);
        let hung = format!("{}、", "い".repeat(60));
        let short = "う".repeat(59);
        let read = read_of(&[
            (&full, 50.0, 100.0),
            (&hung, 50.0, 116.0),
            (&short, 50.0, 132.0),
            ("ここで終わる。", 50.0, 148.0),
        ]);
        assert_eq!(read, [format!("{full}{hung}{short}ここで終わる。")]);
    }

    #[test]
    fn a_paragraph_wrapped_at_the_foot_of_a_column_runs_on_into_the_next() {
        // Two columns of lines of 28 letters, from 50 and from 210. The
        // last line of the first was wrapped, and the paragraph ends on the
        // second line of the second; where the first column ends with a
        // sentence, the second begins a paragraph.
        let full = |c: &str| c.repeat(28);
        let (a, b, c, d) = (full("あ"), full("い"), full("う"), full("え"));
        let (e, f, g) = (full("か"), full("き"), full("く"));
        let read = read_of(&[
            (&a, 50.0, 100.0),
            (&b, 50.0, 116.0),
            (&c, 50.0, 132.0),
            (&d, 50.0, 148.0),
            (&e, 210.0, 100.0),
            ("ここまで。", 210.0, 116.0),
            (&f, 210.0, 132.0),
            (&g, 210.0, 148.0),
        ]);
        assert_eq!(
            read,
            [format!("{a}{b}{c}{d}{e}ここまで。"), format!("{f}{g}")]
        );
        let ended = format!("{}。", "え".repeat(27));
        let read = read_of(&[
            (&a, 50.0, 100.0),
            (&b, 50.0, 116.0),
            (&c, 50.0, 132.0),
            (&ended, 50.0, 148.0),
            (&e, 210.0, 100.0),
            ("ここまで。", 210.0, 116.0),
            (&f, 210.0, 132.0),
            (&g, 210.0, 148.0),
        ]);
        assert_eq!(
            read,
            [
                format!("{a}{b}{c}{ended}"),
                format!("{e}ここまで。"),
                format!("{f}{g}")
            ]
        );
    }

    #[test]
    fn columns_set_close_with_lines_at_heights_of_their_own_are_read_apart() {
        // Fifteen points part the columns, closer than texts of a line may
        // stand, and only their first lines stand at one height: a heading
        // sets the lines of the second lower than those of the first.
        let full = |c: &str| c.repeat(28);
        let (a, b, c) = (full("あ"), full("い"), full("う"));
        let (e, f, g) = (full("か"), full("き"), full("く"));
        let read = read_of(&[
            (&a, 50.0, 100.0),
            (&b, 50.0, 116.0),
            (&c, 50.0, 132.0),
            ("左の終わり。", 50.0, 148.0),
            ("右の見出し", 205.0, 100.0),
            (&e, 205.0, 124.0),
            (&f, 205.0, 140.0),
            (&g, 205.0, 156.0),
            ("右の終わり。", 205.0, 172.0),
        ]);
        assert_eq!(
            read,
            [
                format!("{a}{b}{c}左の終わり。"),
                "右の見出し".to_owned(),
                format!("{e}{f}{g}右の終わり。")
            ]
        );
    }

    #[test]
    fn columns_are_read_apart_under_a_page_number_and_where_their_lines_agree() {
        // The number of the page stands at its foot between the columns:
        // set aside by the widest gap, it leaves them columns. Their
        // paragraphs end on the same lines, as the rows of a table would,
        // and are running text all the same.
        let full = |c: &str| c.repeat(28);
        let (a, b, c) = (full("あ"), full("い"), full("う"));
        let (e, f, g) = (full("か"), full("き"), full("く"));
        let read = read_of(&[
            (&a, 50.0, 100.0),
            ("左の一つ目。", 50.0, 116.0),
            (&b, 50.0, 140.0),
            (&c, 50.0, 156.0),
            ("左の二つ目。", 50.0, 172.0),
            (&e, 210.0, 100.0),
            ("右の一つ目。", 210.0, 116.0),
            (&f, 210.0, 140.0),
            (&g, 210.0, 156.0),
            ("右の二つ目。", 210.0, 172.0),
            ("- 1 -", 190.0, 380.0),
        ]);
        assert_eq!(
            read,
            [
                format!("{a}左の一つ目。"),
                format!("{b}{c}左の二つ目。"),
                format!("{e}右の一つ目。"),
                format!("{f}{g}右の二つ目。"),
                "- 1 -".to_owned(),
            ]
        );
    }

    #[test]
    fn a_text_wrapped_in_a_ruled_cell_is_one_text() {
        // A cell from 100 to 200: the first line reaches as near its right
        // as it starts from its left, the second ends the text; two short
        // lines are two lines still.
        let shown = shown(&[
            ("Name", 105.0, 112.0),
            ("Note", 205.0, 112.0),
            ("Pump", 105.0, 132.0),
            ("あいうえおかきくけこさしすせそたちつ", 205.0, 132.0),
            ("てと。", 205.0, 144.0),
            ("Valve", 105.0, 172.0),
            ("個数", 205.0, 172.0),
            ("(個)", 205.0, 184.0),
        ]);
        let mut paths = vec![];
        for y in [100.0, 120.0, 160.0, 200.0] {
            paths.push(line(100.0, y, 300.0, y));
        }
        for x in [100.0, 200.0, 300.0] {
            paths.push(line(x, 100.0, x, 200.0));
        }
        let laid = layout(&shown, &paths);
        let read: Vec<String> = texts(&laid, &shown).into_iter().map(|(_, t)| t).collect();
        assert_eq!(
            read,
            [
                "Name",
                "Note",
                "Pump",
                "あいうえおかきくけこさしすせそたちつてと。",
                "Valve",
                "個数\n(個)"
            ]
        );
    }

    #[test]
    fn lines_that_show_no_edge_or_begin_anew_are_not_joined() {
        // The longer of two short lines shows no edge of a column.
        let lines = [
            ("東京都千代田区丸の内一丁目一番一号", 50.0, 100.0),
            ("株式会社サンプル商事", 50.0, 116.0),
            ("営業部", 50.0, 132.0),
        ];
        assert_eq!(read_of(&lines), lines.map(|(text, ..)| text.to_owned()));
        // Paragraphs whose first lines stand in: a full line that the next
        // stands left of begins one, though it follows a full line closely.
        let full = |c: &str, n: usize| c.repeat(n);
        let (a, b, c) = (full("あ", 58), full("い", 58), full("う", 60));
        let read = read_of(&[
            (&a, 60.0, 100.0),
            (&b, 60.0, 116.0),
            (&c, 50.0, 132.0),
            ("終わり。", 50.0, 148.0),
        ]);
        assert_eq!(read, [a.clone(), format!("{b}{c}終わり。")]);
        // A full line that ends a sentence ends its paragraph where the
        // page sets no paragraphs apart; where a gap sets them apart, the
        // line after it is of the same one.
        let (f, g) = (format!("{}。", full("さ", 59)), full("し", 60));
        let tight = [(f.as_str(), 50.0, 100.0), ("次の段落。", 50.0, 116.0)];
        assert_eq!(read_of(&tight), [f.clone(), "次の段落。".to_owned()]);
        let read = read_of(&[
            (&g, 50.0, 100.0),
            ("ここまで。", 50.0, 116.0),
            (&f, 50.0, 140.0),
            ("同じ段落。", 50.0, 156.0),
        ]);
        assert_eq!(read, [format!("{g}ここまで。"), format!("{f}同じ段落。")]);
        // The items of a list each begin one; under an item its lines stand in.
        let (d, e) = (
            format!("・{}", full("か", 58)),
            format!("・{}", full("き", 58)),
        );
        let read = read_of(&[
            (&d, 50.0, 100.0),
            ("つづき", 60.0, 116.0),
            (&e, 50.0, 132.0),
            (&d, 50.0, 148.0),
        ]);
        assert_eq!(read, [format!("{d}つづき"), e.clone(), d.clone()]);
    }

    #[test]
    fn a_gap_running_down_the_lines_parts_columns_set_close() {
        // Two columns of running text ten points apart, closer than texts
        // of one line may stand: each is read down, one after the other,
        // its lines one paragraph.
        let mut strings = vec![];
        let left = [
            "aaaa bbbb cccc dddd eeee ffff",
            "gggg hhhh iiii jjjj kkkk llll",
            "mmmm nnnn oooo pppp qqqq rrrr",
            "ssss tttt uuuu.",
        ];
        let right = [
            "AAAA BBBB CCCC DDDD EEEE FFFF",
            "GGGG HHHH IIII JJJJ KKKK LLLL",
            "MMMM NNNN OOOO PPPP QQQQ RRRR",
            "SSSS TTTT UUUU.",
        ];
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            strings.push((*l, 50.0, 100.0 + 14.0 * i as f64));
            strings.push((r, 205.0, 100.0 + 14.0 * i as f64));
        }
        let columns = shown(&strings);
        let laid = layout(&columns, &[]);
        assert!(laid.tables.is_empty(), "{:?}", laid.tables);
        let read: Vec<String> = texts(&laid, &columns).into_iter().map(|(_, t)| t).collect();
        assert_eq!(read, [left.join(" "), right.join(" ")]);
        // The gap after the numbers of a list is the items' own.
        let shown = shown(&[
            ("1.", 50.0, 100.0),
            ("first item of the list", 68.0, 100.0),
            ("2.", 50.0, 114.0),
            ("second item of the list", 68.0, 114.0),
            ("3.", 50.0, 128.0),
            ("third item of the list", 68.0, 128.0),
        ]);
        let layout = layout(&shown, &[]);
        let read: Vec<String> = texts(&layout, &shown).into_iter().map(|(_, t)| t).collect();
        assert_eq!(
            read,
            [
                "1. first item of the list",
                "2. second item of the list",
                "3. third item of the list"
            ]
        );
    }

    #[test]
    fn a_heading_spans_a_column_joined_to_the_one_beside_it() {
        // "Both" stands over "Left" and "Right"; "Right" then stands above
        // "ok" beside it, and is one column with it.
        let shown = shown(&[
            ("Code", 50.0, 100.0),
            ("Both", 150.0, 100.0),
            ("A-1", 50.0, 114.0),
            ("Left", 110.0, 114.0),
            ("Right", 190.0, 114.0),
            ("A-2", 50.0, 128.0),
            ("10", 110.0, 128.0),
            ("ok", 230.0, 128.0),
            ("A-3", 50.0, 142.0),
            ("20", 110.0, 142.0),
            ("ok", 230.0, 142.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(layout.merges, ["B1:C1"]);
        let texts = texts(&layout, &shown);
        assert!(texts.contains(&("C2".into(), "Right".into())), "{texts:?}");
        assert!(texts.contains(&("C3".into(), "ok".into())), "{texts:?}");
    }

    #[test]
    fn headings_over_columns_and_rows_span_them_in_a_table_without_rulings() {
        // A heading over two columns stands across them, and one over two
        // rows of headings stands between their lines.
        let shown = shown(&[
            ("前年度の実績値", 110.0, 100.0),
            ("今年度の実績値", 190.0, 100.0),
            ("地域", 50.0, 109.0),
            ("件数", 100.0, 118.0),
            ("金額", 140.0, 118.0),
            ("件数", 180.0, 118.0),
            ("金額", 220.0, 118.0),
            ("近畿", 50.0, 136.0),
            ("1234", 100.0, 136.0),
            ("5678", 140.0, 136.0),
            ("1234", 180.0, 136.0),
            ("5678", 220.0, 136.0),
            ("九州", 50.0, 154.0),
            ("1234", 100.0, 154.0),
            ("5678", 140.0, 154.0),
            ("1234", 180.0, 154.0),
            ("5678", 220.0, 154.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A1:E4","totals_rows":0})]
        );
        assert_eq!(layout.merges, ["A1:A2", "B1:C1", "D1:E1"]);
        let texts = texts(&layout, &shown);
        assert_eq!(
            texts[..7],
            pairs(&[
                ("A1", "地域"),
                ("B1", "前年度の実績値"),
                ("D1", "今年度の実績値"),
                ("B2", "件数"),
                ("C2", "金額"),
                ("D2", "件数"),
                ("E2", "金額"),
            ])
        );
    }

    #[test]
    fn labels_set_at_the_middle_of_their_rows_span_them() {
        // The first column names groups of rows: of three, the label on
        // the line of the second, and of two, between their lines.
        let shown = shown(&[
            ("区分", 50.0, 100.0),
            ("項目", 120.0, 100.0),
            ("数量", 200.0, 100.0),
            ("ボルト", 120.0, 118.0),
            ("10", 200.0, 118.0),
            ("総務部", 50.0, 136.0),
            ("ナット", 120.0, 136.0),
            ("20", 200.0, 136.0),
            ("ばね", 120.0, 154.0),
            ("30", 200.0, 154.0),
            ("ねじ", 120.0, 172.0),
            ("40", 200.0, 172.0),
            ("営業部", 50.0, 181.0),
            ("歯車", 120.0, 190.0),
            ("50", 200.0, 190.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A1:C6","totals_rows":0})]
        );
        assert_eq!(layout.merges, ["A2:A4", "A5:A6"]);
    }

    #[test]
    fn a_label_between_rows_set_far_apart_spans_them() {
        // The rows stand three heights of the text apart, as those of a
        // table shown in a picture do: a label half way between two is
        // further from each than lines of one text are, and between them
        // all the same.
        let shown = shown(&[
            ("区分", 50.0, 100.0),
            ("項目", 120.0, 100.0),
            ("数量", 200.0, 100.0),
            ("ボルト", 120.0, 130.0),
            ("10", 200.0, 130.0),
            ("総務部", 50.0, 160.0),
            ("ナット", 120.0, 160.0),
            ("20", 200.0, 160.0),
            ("ばね", 120.0, 190.0),
            ("30", 200.0, 190.0),
            ("ねじ", 120.0, 220.0),
            ("40", 200.0, 220.0),
            ("営業部", 50.0, 235.0),
            ("歯車", 120.0, 250.0),
            ("50", 200.0, 250.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A1:C6","totals_rows":0})]
        );
        assert_eq!(layout.merges, ["A2:A4", "A5:A6"]);
    }

    #[test]
    fn a_cell_wrapped_beside_cells_set_at_its_middle_is_one_row() {
        let shown = shown(&[
            ("番号", 50.0, 100.0),
            ("名称", 100.0, 100.0),
            ("説明", 200.0, 100.0),
            ("一覧は更新日時の降順に並べ、", 200.0, 120.0),
            ("A-1", 50.0, 126.0),
            ("部品", 100.0, 126.0),
            ("先頭の二十件を表示する", 200.0, 132.0),
            ("一覧は更新日時の降順に並べ、", 200.0, 150.0),
            ("A-2", 50.0, 156.0),
            ("部品", 100.0, 156.0),
            ("先頭の二十件を表示する", 200.0, 162.0),
        ]);
        let layout = layout(&shown, &[]);
        assert_eq!(
            texts(&layout, &shown),
            pairs(&[
                ("A1", "番号"),
                ("B1", "名称"),
                ("C1", "説明"),
                ("A2", "A-1"),
                ("B2", "部品"),
                ("C2", "一覧は更新日時の降順に並べ、先頭の二十件を表示する"),
                ("A3", "A-2"),
                ("B3", "部品"),
                ("C3", "一覧は更新日時の降順に並べ、先頭の二十件を表示する"),
            ])
        );
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A1:C3","totals_rows":0})]
        );
    }

    #[test]
    fn level_rulings_between_rows_set_the_rows_of_a_table() {
        // A line over and under every row, none between the columns: the
        // second row holds a cell of two lines, and the text over the first
        // line is not of the table.
        let shown = shown(&[
            ("表1 一覧", 40.0, 86.0),
            ("番号", 50.0, 103.0),
            ("名称", 100.0, 103.0),
            ("備考", 200.0, 103.0),
            ("A-1", 50.0, 119.0),
            ("部品", 100.0, 119.0),
            ("要確認", 200.0, 119.0),
            ("追記", 200.0, 131.0),
            ("A-2", 50.0, 147.0),
            ("部品", 100.0, 147.0),
            ("A-3", 50.0, 163.0),
            ("部品", 100.0, 163.0),
            ("済", 200.0, 163.0),
            ("A-4", 50.0, 179.0),
            ("部品", 100.0, 179.0),
        ]);
        let rules: Vec<PdfPath> = [92.0, 108.0, 136.0, 152.0, 168.0, 184.0]
            .iter()
            .map(|y| line(40.0, *y, 300.0, *y))
            .collect();
        let layout = layout(&shown, &rules);
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A2:C6","totals_rows":0})]
        );
        let texts = texts(&layout, &shown);
        assert_eq!(texts[0], ("A1".to_owned(), "表1 一覧".to_owned()));
        assert!(texts.contains(&("C3".to_owned(), "要確認追記".to_owned())));
        assert!(texts.contains(&("A4".to_owned(), "A-2".to_owned())));
    }

    #[test]
    fn a_line_under_the_rows_that_head_a_table_tells_them() {
        let shown = shown(&[
            ("番号", 50.0, 103.0),
            ("名称", 100.0, 103.0),
            ("数量", 200.0, 103.0),
            ("A-1", 50.0, 119.0),
            ("部品", 100.0, 119.0),
            ("10", 200.0, 119.0),
            ("A-2", 50.0, 135.0),
            ("部品", 100.0, 135.0),
            ("20", 200.0, 135.0),
            ("A-3", 50.0, 151.0),
            ("部品", 100.0, 151.0),
            ("30", 200.0, 151.0),
        ]);
        let rules: Vec<PdfPath> = [92.0, 108.0, 156.0]
            .iter()
            .map(|y| line(40.0, *y, 300.0, *y))
            .collect();
        let layout = layout(&shown, &rules);
        assert_eq!(
            layout.tables,
            [json!({"name":"table-1","range":"A1:C4","header_rows":1,"totals_rows":0})]
        );
    }
}
