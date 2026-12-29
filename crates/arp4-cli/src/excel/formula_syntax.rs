//! The text of a formula an edit gives, read as Excel reads the text the file
//! holds: whether it is a formula at all, and what it reaches. The cells, the
//! rules (data validations and conditional formats) and the checks for what
//! lies outside the workbook read it by the same parts, so that none takes
//! what another refuses.
use super::*;

/// Functions added after Excel 2007. The file writes them with `_xlfn.`;
/// without it Excel reads an unknown name and shows #NAME?.
const FUTURE_FUNCTIONS: &[&str] = &[
    "ACOT",
    "ACOTH",
    "AGGREGATE",
    "ANCHORARRAY",
    "ARABIC",
    "ARRAYTOTEXT",
    "BASE",
    "BETA.DIST",
    "BETA.INV",
    "BINOM.DIST",
    "BINOM.DIST.RANGE",
    "BINOM.INV",
    "BITAND",
    "BITLSHIFT",
    "BITOR",
    "BITRSHIFT",
    "BITXOR",
    "BYCOL",
    "BYROW",
    "CEILING.MATH",
    "CEILING.PRECISE",
    "CHISQ.DIST",
    "CHISQ.DIST.RT",
    "CHISQ.INV",
    "CHISQ.INV.RT",
    "CHISQ.TEST",
    "CHOOSECOLS",
    "CHOOSEROWS",
    "COMBINA",
    "CONCAT",
    "CONFIDENCE.NORM",
    "CONFIDENCE.T",
    "COT",
    "COTH",
    "COVARIANCE.P",
    "COVARIANCE.S",
    "CSC",
    "CSCH",
    "DAYS",
    "DECIMAL",
    "DROP",
    "ENCODEURL",
    "ERF.PRECISE",
    "ERFC.PRECISE",
    "EXPAND",
    "EXPON.DIST",
    "F.DIST",
    "F.DIST.RT",
    "F.INV",
    "F.INV.RT",
    "F.TEST",
    "FIELDVALUE",
    "FILTER",
    "FILTERXML",
    "FLOOR.MATH",
    "FLOOR.PRECISE",
    "FORECAST.ETS",
    "FORECAST.ETS.CONFINT",
    "FORECAST.ETS.SEASONALITY",
    "FORECAST.ETS.STAT",
    "FORECAST.LINEAR",
    "FORMULATEXT",
    "GAMMA",
    "GAMMA.DIST",
    "GAMMA.INV",
    "GAMMALN.PRECISE",
    "GAUSS",
    "GROUPBY",
    "HSTACK",
    "HYPGEOM.DIST",
    "IFNA",
    "IFS",
    "IMAGE",
    "IMCOSH",
    "IMCOT",
    "IMCSC",
    "IMCSCH",
    "IMSEC",
    "IMSECH",
    "IMSINH",
    "IMTAN",
    "ISFORMULA",
    "ISO.CEILING",
    "ISOMITTED",
    "ISOWEEKNUM",
    "LAMBDA",
    "LET",
    "LOGNORM.DIST",
    "LOGNORM.INV",
    "MAKEARRAY",
    "MAP",
    "MAXIFS",
    "MINIFS",
    "MODE.MULT",
    "MODE.SNGL",
    "MUNIT",
    "NEGBINOM.DIST",
    "NETWORKDAYS.INTL",
    "NORM.DIST",
    "NORM.INV",
    "NORM.S.DIST",
    "NORM.S.INV",
    "NUMBERVALUE",
    "PDURATION",
    "PERCENTILE.EXC",
    "PERCENTILE.INC",
    "PERCENTOF",
    "PERCENTRANK.EXC",
    "PERCENTRANK.INC",
    "PERMUTATIONA",
    "PHI",
    "PIVOTBY",
    "POISSON.DIST",
    "QUARTILE.EXC",
    "QUARTILE.INC",
    "RANDARRAY",
    "RANK.AVG",
    "RANK.EQ",
    "REDUCE",
    "REGEXEXTRACT",
    "REGEXREPLACE",
    "REGEXTEST",
    "RRI",
    "SCAN",
    "SEC",
    "SECH",
    "SEQUENCE",
    "SHEET",
    "SHEETS",
    "SINGLE",
    "SKEW.P",
    "SORT",
    "SORTBY",
    "STDEV.P",
    "STDEV.S",
    "STOCKHISTORY",
    "SWITCH",
    "T.DIST",
    "T.DIST.2T",
    "T.DIST.RT",
    "T.INV",
    "T.INV.2T",
    "T.TEST",
    "TAKE",
    "TEXTAFTER",
    "TEXTBEFORE",
    "TEXTJOIN",
    "TEXTSPLIT",
    "TOCOL",
    "TOROW",
    "TRIMRANGE",
    "UNICHAR",
    "UNICODE",
    "UNIQUE",
    "VALUETOTEXT",
    "VAR.P",
    "VAR.S",
    "VSTACK",
    "WEBSERVICE",
    "WEIBULL.DIST",
    "WORKDAY.INTL",
    "WRAPCOLS",
    "WRAPROWS",
    "XLOOKUP",
    "XMATCH",
    "XOR",
    "Z.TEST",
];

/// Functions whose result spills over neighboring cells or that bind names.
/// Excel stores them with array metadata or `_xlpm.` parameter names that a
/// formula text alone lacks; written without them, Excel reads a different
/// formula (`=@FILTER(...)`).
const EXCEL_ONLY_FUNCTIONS: &[&str] = &[
    "ANCHORARRAY",
    "BYCOL",
    "BYROW",
    "CHOOSECOLS",
    "CHOOSEROWS",
    "DROP",
    "EXPAND",
    "FILTER",
    "GROUPBY",
    "HSTACK",
    "ISOMITTED",
    "LAMBDA",
    "LET",
    "MAKEARRAY",
    "MAP",
    "PIVOTBY",
    "RANDARRAY",
    "REDUCE",
    "SCAN",
    "SEQUENCE",
    "SORT",
    "SORTBY",
    "TAKE",
    "TEXTSPLIT",
    "TOCOL",
    "TOROW",
    "TRIMRANGE",
    "UNIQUE",
    "VSTACK",
    "WRAPCOLS",
    "WRAPROWS",
];

/// Error values a formula can name.
const ERRORS: &[&str] = &[
    "#NULL!",
    "#DIV/0!",
    "#VALUE!",
    "#REF!",
    "#NAME?",
    "#NUM!",
    "#N/A",
    "#GETTING_DATA",
    "#SPILL!",
    "#CALC!",
    "#FIELD!",
    "#BLOCKED!",
    "#CONNECT!",
    "#BUSY!",
    "#UNKNOWN!",
];

/// Functions that fetch from, send to or open what lies outside the
/// workbook when Excel calculates the formula or its cell is clicked.
const OUTSIDE_FUNCTIONS: [&str; 6] = [
    "WEBSERVICE",
    "IMAGE",
    "RTD",
    "HYPERLINK",
    "CALL",
    "REGISTER.ID",
];

/// Excel's limit on the length of a formula.
const MAX_FORMULA_CHARACTERS: usize = 8192;

/// Excel's limit on the length of a text written in a formula.
const MAX_TEXT_CHARACTERS: usize = 255;

/// The last column and the last row of a sheet.
const LAST_CELL: (u32, u32) = (16_384, 1_048_576);

/// A part of a formula text.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Token<'a> {
    Space,
    /// A text with the quotes around it.
    Text(&'a str),
    Number(&'a str),
    /// A cell, a column, a row (`$5`), a defined name, TRUE or FALSE.
    Word(&'a str),
    /// The name of a function with the `(` after it, and whether spaces part
    /// the two.
    Function(&'a str, bool),
    /// The sheets, the workbook or the DDE topic before a `!`.
    Place(&'a str),
    /// A structured reference, with the name of its table when it has one.
    Structured(&'a str),
    Error(&'a str),
    /// What an array constant holds between its braces.
    Array(&'a str),
    Open,
    Close,
    Comma,
    Semicolon,
    Operator(&'a str),
}

impl<'a> Token<'a> {
    /// The token as a message names it.
    fn shown(self) -> &'a str {
        match self {
            Token::Space => " ",
            Token::Text(text)
            | Token::Number(text)
            | Token::Word(text)
            | Token::Function(text, _)
            | Token::Place(text)
            | Token::Structured(text)
            | Token::Error(text)
            | Token::Operator(text) => text,
            Token::Array(_) => "{...}",
            Token::Open => "(",
            Token::Close => ")",
            Token::Comma => ",",
            Token::Semicolon => ";",
        }
    }
}

/// The byte after the literal opened at `start` by `quote`, where a doubled
/// quote stands for the quote itself.
fn literal_end(text: &str, start: usize, quote: char) -> Option<usize> {
    let mut index = start + 1;
    loop {
        let offset = text[index..].find(quote)?;
        index += offset + 1;
        if !text[index..].starts_with(quote) {
            return Some(index);
        }
        index += 1;
    }
}

/// The byte after the bracket opened at `start`: structured references nest
/// brackets, and an apostrophe in them stands before a bracket of a heading.
fn bracket_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0;
    let mut characters = text[start..].char_indices().peekable();
    while let Some((offset, c)) = characters.next() {
        match c {
            '\'' => {
                characters.next_if(|(_, next)| matches!(next, '[' | ']' | '#' | '\''));
            }
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + offset + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// The full-width forms of the signs formulas are written with, which a
/// Japanese keyboard types and no formula holds, and typographic quotes.
fn wide_sign(c: char) -> bool {
    matches!(c, '\u{ff01}'..='\u{ff0f}' | '\u{ff1a}'..='\u{ff20}' | '\u{ff3b}'..='\u{ff40}'
        | '\u{ff5b}'..='\u{ff5e}' | '\u{2018}'..='\u{201f}')
}

/// Whether `c` is written in the name of a cell, a sheet, a function or a
/// defined name without quotes.
fn in_word(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(c, '_' | '.' | '\\' | '?' | '$')
        || !c.is_ascii() && !c.is_whitespace() && !c.is_control() && !wide_sign(c)
}

/// How many bytes from `start` hold characters `within`.
fn run(text: &str, start: usize, within: impl Fn(char) -> bool) -> usize {
    text[start..]
        .find(|c| !within(c))
        .unwrap_or(text.len() - start)
}

/// The parts of a formula text in turn; the last is the one that cannot be
/// read, when there is one.
struct Tokens<'a> {
    text: &'a str,
    at: usize,
    /// Whether the part before named the place of the one to come.
    placed: bool,
}

impl<'a> Tokens<'a> {
    fn of(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            placed: false,
        }
    }

    fn take(&mut self, end: usize) -> &'a str {
        let taken = &self.text[self.at..end];
        self.at = end;
        taken
    }

    fn quoted(&mut self) -> Result<Token<'a>> {
        let end =
            literal_end(self.text, self.at, '\'').context("a sheet name is not closed with '")?;
        match self.text[end..].chars().next() {
            Some('!') => {
                let place = self.take(end);
                self.at += 1;
                Ok(Token::Place(place))
            }
            Some('|') => self.topic(end),
            _ => bail!(
                "{} is a sheet name in single quotes, which ! and a cell follow; a text is written in double quotes",
                &self.text[self.at..end]
            ),
        }
    }

    /// The application and the topic of a DDE link, `cmd|'/c calc'!`, whose
    /// `|` is at `bar`.
    fn topic(&mut self, bar: usize) -> Result<Token<'a>> {
        let start = bar + 1;
        let end = if self.text[start..].starts_with('\'') {
            literal_end(self.text, start, '\'')
        } else {
            Some(start + run(self.text, start, in_word))
        };
        let end = end
            .filter(|end| self.text[*end..].starts_with('!'))
            .context("| belongs to a DDE link, which goes on with a topic and !")?;
        let place = self.take(end);
        self.at += 1;
        Ok(Token::Place(place))
    }

    /// The bracket at `open` with what is written before it and, for the
    /// sheet of another workbook (`[1]Sheet1!`), after it.
    fn bracket(&mut self, open: usize) -> Result<Token<'a>> {
        let end = bracket_end(self.text, open).context("a [ is not closed with ]")?;
        let sheet = end + run(self.text, end, |c| in_word(c) || c == ':');
        // Table1[A]:S!B2 goes on with a range, [1]!Name with a name.
        let table = self.at < open;
        if self.text[sheet..].starts_with('!')
            && !self.text[end..].starts_with(':')
            && (sheet > end || !table)
        {
            let place = self.take(sheet);
            self.at += 1;
            return Ok(Token::Place(place));
        }
        Ok(Token::Structured(self.take(end)))
    }

    fn word(&mut self, placed: bool) -> Result<Token<'a>> {
        let end = self.at + run(self.text, self.at, in_word);
        let word = &self.text[self.at..end];
        let rest = &self.text[end..];
        match rest.chars().next() {
            Some('!') => {
                self.at = end + 1;
                return Ok(Token::Place(word));
            }
            Some('|') => return self.topic(end),
            Some('[') => return self.bracket(end),
            // Sheet1:Sheet3!A1 names the sheets between the two.
            Some(':') if !placed && !matches!(form(word), Form::Cell(..)) => {
                let last = end + 1 + run(self.text, end + 1, in_word);
                if last > end + 1 && self.text[last..].starts_with('!') {
                    let place = self.take(last);
                    self.at += 1;
                    return Ok(Token::Place(place));
                }
            }
            _ => {}
        }
        let spaces = run(self.text, end, char::is_whitespace);
        if self.text[end + spaces..].starts_with('(')
            // A column or a defined name before a space and a ( is told as a
            // function too: a file holds SUM(, and Excel may read SUM (.
            && (spaces == 0 || !matches!(form(word), Form::Cell(..) | Form::Row))
        {
            self.at = end + spaces + 1;
            return Ok(Token::Function(word, spaces > 0));
        }
        self.at = end;
        Ok(Token::Word(word))
    }

    fn number(&mut self) -> Result<Token<'a>> {
        let digits = |at: usize| run(self.text, at, |c| c.is_ascii_digit());
        let mut end = self.at + digits(self.at);
        if self.text[end..].starts_with('.') {
            end += 1 + digits(end + 1);
        }
        if self.text[end..].starts_with(['e', 'E']) {
            let sign = usize::from(self.text[end + 1..].starts_with(['+', '-']));
            let exponent = digits(end + 1 + sign);
            if exponent > 0 {
                end += 1 + sign + exponent;
            }
        }
        let after = run(self.text, end, in_word);
        ensure!(
            after == 0,
            "{} starts with a digit: a sheet named so is written in single quotes, a text in double quotes",
            &self.text[self.at..end + after]
        );
        Ok(Token::Number(self.take(end)))
    }

    fn array(&mut self) -> Result<Token<'a>> {
        let start = self.at + 1;
        let mut end = start;
        loop {
            let offset = self.text[end..]
                .find(['"', '{', '}'])
                .context("a { is not closed with }")?;
            end += offset;
            match self.text.as_bytes()[end] {
                b'}' => break,
                b'"' => {
                    end = literal_end(self.text, end, '"')
                        .context("a string literal is not closed with \"")?;
                }
                _ => bail!("an array constant {{...}} holds no other"),
            }
        }
        self.at = end + 1;
        Ok(Token::Array(&self.text[start..end]))
    }

    fn read(&mut self, c: char, placed: bool) -> Result<Token<'a>> {
        let one = self.at + c.len_utf8();
        Ok(match c {
            ' ' | '\t' | '\r' | '\n' => {
                let end = self.at + run(self.text, self.at, |c| c.is_ascii_whitespace());
                self.at = end;
                Token::Space
            }
            '"' => {
                let end = literal_end(self.text, self.at, c)
                    .context("a string literal is not closed with \"")?;
                Token::Text(self.take(end))
            }
            '\'' => self.quoted()?,
            '[' => self.bracket(self.at)?,
            '{' => self.array()?,
            '}' => bail!("a }} has no matching {{"),
            '(' => {
                self.at = one;
                Token::Open
            }
            ')' => {
                self.at = one;
                Token::Close
            }
            ',' => {
                self.at = one;
                Token::Comma
            }
            ';' => {
                self.at = one;
                Token::Semicolon
            }
            '#' => {
                let rest = &self.text.as_bytes()[self.at..];
                let error = ERRORS
                    .iter()
                    .find(|error| {
                        rest.get(..error.len())
                            .is_some_and(|start| start.eq_ignore_ascii_case(error.as_bytes()))
                    })
                    .context("a spill reference (#) is written as _xlfn.ANCHORARRAY in the file, which needs Excel's array metadata; enter this formula in Excel")?;
                Token::Error(self.take(self.at + error.len()))
            }
            '@' => bail!(
                "the implicit intersection operator @ is written as _xlfn.SINGLE in the file; write the formula without @ or enter it in Excel"
            ),
            '<' | '>' => {
                let two = matches!(
                    self.text.get(self.at..self.at + 2),
                    Some("<=" | ">=" | "<>")
                );
                Token::Operator(self.take(if two { self.at + 2 } else { one }))
            }
            '+' | '-' | '*' | '/' | '^' | '&' | '=' | '%' | ':' => Token::Operator(self.take(one)),
            '0'..='9' => self.number()?,
            '.' if self.text[one..].starts_with(|c: char| c.is_ascii_digit()) => self.number()?,
            c if in_word(c) => self.word(placed)?,
            c if wide_sign(c) || c.is_whitespace() => bail!(
                "{} is no sign of a formula: write the signs and spaces between names in half width, and texts in double quotes",
                if c.is_whitespace() {
                    "a full-width space".to_owned()
                } else {
                    c.to_string()
                }
            ),
            c => bail!(
                "{} is no sign of a formula; a text is written in double quotes",
                c.escape_default()
            ),
        })
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Result<Token<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        let c = self.text[self.at..].chars().next()?;
        let placed = std::mem::take(&mut self.placed);
        let token = self.read(c, placed);
        match &token {
            Ok(token) => self.placed = matches!(token, Token::Place(_)),
            Err(_) => self.at = self.text.len(),
        }
        Some(token)
    }
}

/// What a word names by its letters.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form {
    Cell(u32, u32),
    Column,
    Row,
    /// Written as a cell or a row past the last of a sheet.
    Beyond,
    Name,
}

fn form(word: &str) -> Form {
    let column = word.strip_prefix('$').unwrap_or(word);
    let letters = run(column, 0, |c| c.is_ascii_alphabetic());
    let row = &column[letters..];
    let row = row.strip_prefix('$').unwrap_or(row);
    if letters > 3
        || !row.bytes().all(|byte| byte.is_ascii_digit())
        || row.is_empty() && column.len() > letters
    {
        return Form::Name;
    }
    let number = column[..letters].bytes().fold(0, |number, letter| {
        number * 26 + u32::from(letter.to_ascii_uppercase() - b'A') + 1
    });
    let row_number = row.parse::<u32>().unwrap_or(0);
    let on_sheet = (1..=LAST_CELL.1).contains(&row_number);
    match (letters, row.is_empty()) {
        (0, true) => Form::Name,
        (0, false) if on_sheet => Form::Row,
        (_, true) if number <= LAST_CELL.0 => Form::Column,
        (1.., false) if number <= LAST_CELL.0 && on_sheet => Form::Cell(number, row_number),
        _ => Form::Beyond,
    }
}

/// What an operand is, as far as the signs around it go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Value,
    /// Cells, or what gives cells: a name, or the result of a function.
    Reference,
}

/// Where the reading of a group stands.
#[derive(Clone, Copy, Debug)]
enum State<'a> {
    Start,
    /// After a sign, or after the comma between two references.
    After(&'a str),
    /// After an operand, and spaces.
    Holds(Operand<'a>, bool),
}

#[derive(Clone, Copy, Debug)]
struct Operand<'a> {
    kind: Kind,
    form: Form,
    /// The text of its last part.
    shown: &'a str,
    /// The columns and rows of the cells it names, when it names them.
    extent: Option<(u32, u32)>,
}

/// What stands between a ( and its ).
struct Group<'a> {
    function: bool,
    /// Whether a sign makes a value of what it holds.
    calculated: bool,
    /// The state outside it.
    outside: State<'a>,
    /// The operand before a `:` waiting for the one after.
    from: Option<Operand<'a>>,
}

/// What a formula is made of, for the places that take less than a cell.
#[derive(Default)]
struct Shape {
    /// The columns and rows of the cells the formula names, when it is a
    /// reference to cells alone.
    extent: Option<(u32, u32)>,
    /// Whether the formula is a reference, a name or a function.
    reference: bool,
    /// Whether it holds an array constant, or references joined by , or by
    /// a space.
    arrays: bool,
    joined: bool,
    structured: bool,
}

struct Reader<'a> {
    groups: Vec<Group<'a>>,
    state: State<'a>,
    shape: Shape,
}

impl<'a> Reader<'a> {
    fn group(&mut self) -> &mut Group<'a> {
        self.groups.last_mut().expect("the outermost group stays")
    }

    /// Takes an operand where the text stands.
    fn operand(&mut self, operand: Operand<'a>) -> Result<()> {
        let next = match self.state {
            State::Start => operand,
            State::After(":") => {
                let from = self
                    .group()
                    .from
                    .take()
                    .context("a range without its start")?;
                for (one, other) in [(from, operand), (operand, from)] {
                    ensure!(
                        one.form != Form::Beyond,
                        "{} is no cell of a sheet, whose last is XFD1048576",
                        one.shown
                    );
                    let cells = |form| matches!(form, Form::Cell(..) | Form::Column | Form::Row);
                    ensure!(
                        one.kind == Kind::Reference
                            || other.form == Form::Row && one.form == Form::Row,
                        "{}:{} is no range of cells, which is written A1:B5",
                        from.shown,
                        operand.shown
                    );
                    ensure!(
                        !cells(one.form)
                            || !cells(other.form)
                            || std::mem::discriminant(&one.form)
                                == std::mem::discriminant(&other.form),
                        "{}:{} is no range of cells, which is written A1:B5",
                        from.shown,
                        operand.shown
                    );
                }
                let extent = match (from.form, operand.form) {
                    (Form::Cell(c0, r0), Form::Cell(c1, r1)) => {
                        Some((c0.abs_diff(c1) + 1, r0.abs_diff(r1) + 1))
                    }
                    _ => None,
                };
                Operand {
                    kind: Kind::Reference,
                    form: match operand.form {
                        Form::Cell(..) => operand.form,
                        _ => Form::Name,
                    },
                    extent,
                    ..operand
                }
            }
            State::After(",") => {
                ensure!(
                    operand.kind == Kind::Reference,
                    "a comma stands between the arguments of a function; {} is not one",
                    operand.shown
                );
                Operand {
                    extent: None,
                    ..operand
                }
            }
            State::After(_) => operand,
            State::Holds(before, spaced) => {
                ensure!(
                    spaced && before.kind == Kind::Reference && operand.kind == Kind::Reference,
                    "nothing joins {} and {}: write a sign such as & or a comma between them, and a text in double quotes",
                    before.shown,
                    operand.shown
                );
                self.shape.joined = true;
                Operand {
                    extent: None,
                    ..operand
                }
            }
        };
        self.state = State::Holds(next, false);
        Ok(())
    }

    fn open(&mut self, function: bool) -> Result<()> {
        let outside = std::mem::replace(&mut self.state, State::Start);
        self.groups.push(Group {
            function,
            calculated: false,
            outside,
            from: None,
        });
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        ensure!(self.groups.len() > 1, "a ) has no matching (");
        let group = self.groups.pop().expect("more than one");
        let mut operand = match self.state {
            State::Holds(operand, _) => operand,
            State::After(sign) => bail!("a value is missing after {sign}"),
            State::Start => {
                ensure!(group.function, "( and ) hold nothing between them");
                Operand {
                    kind: Kind::Reference,
                    form: Form::Name,
                    shown: "()",
                    extent: None,
                }
            }
        };
        operand.form = Form::Name;
        operand.shown = "(...)";
        if group.function {
            operand.kind = Kind::Reference;
            operand.extent = None;
        } else if group.calculated {
            operand.kind = Kind::Value;
        }
        self.state = group.outside;
        self.operand(operand)
    }

    fn sign(&mut self, sign: &'a str) -> Result<()> {
        match self.state {
            State::Holds(operand, _) => {
                match sign {
                    ":" => self.group().from = Some(operand),
                    "%" => {
                        self.group().calculated = true;
                        let value = Operand {
                            kind: Kind::Value,
                            form: Form::Name,
                            shown: "%",
                            extent: None,
                        };
                        self.state = State::Holds(value, false);
                        return Ok(());
                    }
                    _ => self.group().calculated = true,
                }
                self.state = State::After(sign);
            }
            State::Start | State::After(_)
                if matches!(sign, "+" | "-") && !matches!(self.state, State::After(":" | ",")) =>
            {
                self.group().calculated = true;
                self.state = State::After(sign);
            }
            State::Start => bail!("a value is missing before {sign}"),
            State::After(before) => bail!("a value is missing between {before} and {sign}"),
        }
        Ok(())
    }

    fn comma(&mut self) -> Result<()> {
        if self.group().function {
            if let State::After(sign) = self.state {
                bail!("a value is missing after {sign}");
            }
            self.state = State::Start;
            return Ok(());
        }
        match self.state {
            State::Holds(operand, _)
                if self.groups.len() > 1 && operand.kind == Kind::Reference =>
            {
                self.shape.joined = true;
                self.state = State::After(",");
                Ok(())
            }
            _ => bail!("a comma stands between the arguments of a function, inside its ( and )"),
        }
    }
}

/// Checks what an array constant holds: numbers, texts, TRUE, FALSE and
/// errors, a comma between columns and a semicolon between rows of one width.
fn check_array(text: &str) -> Result<()> {
    let (mut width, mut count, mut item, mut signed) = (None, 0, false, false);
    for token in Tokens::of(text) {
        match token? {
            Token::Space => {}
            Token::Operator("+" | "-") if !item && !signed => signed = true,
            Token::Number(_) if !item => (item, signed) = (true, false),
            Token::Text(_) | Token::Error(_) if !item && !signed => item = true,
            Token::Word(word)
                if !item
                    && !signed
                    && ["TRUE", "FALSE"]
                        .iter()
                        .any(|b| word.eq_ignore_ascii_case(b)) =>
            {
                item = true;
            }
            Token::Comma if item => (item, count) = (false, count + 1),
            Token::Semicolon if item && width.is_none_or(|width| width == count) => {
                (item, width, count) = (false, Some(count), 0);
            }
            token => bail!(
                "an array constant {{...}} holds numbers and texts alone, rows of one width, such as {{1,2;3,4}}: not {}",
                token.shown()
            ),
        }
    }
    ensure!(
        item && width.is_none_or(|width| width == count),
        "an array constant {{...}} holds rows of one width, such as {{1,2;3,4}}"
    );
    Ok(())
}

/// Reads the formula `text`, written without its leading `=`.
fn read_formula(text: &str) -> Result<Shape> {
    ensure!(!text.trim().is_empty(), "the formula is empty");
    ensure!(
        !text.starts_with('='),
        "write the formula with a single leading ="
    );
    ensure!(
        text.chars().count() <= MAX_FORMULA_CHARACTERS,
        "the formula is longer than Excel's {MAX_FORMULA_CHARACTERS} characters"
    );
    let mut reader = Reader {
        groups: vec![Group {
            function: false,
            calculated: false,
            outside: State::Start,
            from: None,
        }],
        state: State::Start,
        shape: Shape::default(),
    };
    let mut place: Option<&str> = None;
    for token in Tokens::of(text) {
        let token = token?;
        if let Some(place) = place
            && !matches!(
                token,
                Token::Word(_) | Token::Function(..) | Token::Error(_) | Token::Structured(_)
            )
        {
            bail!("the cell is missing after {place}!");
        }
        let operand = |kind, form| Operand {
            kind,
            form,
            shown: token.shown(),
            extent: match form {
                Form::Cell(..) => Some((1, 1)),
                _ => None,
            },
        };
        let mut named = None;
        match token {
            Token::Space => {
                if let State::Holds(_, spaced) = &mut reader.state {
                    *spaced = true;
                }
            }
            Token::Text(text) => {
                ensure!(
                    text[1..text.len() - 1]
                        .replace("\"\"", "\"")
                        .chars()
                        .count()
                        <= MAX_TEXT_CHARACTERS,
                    "a text in a formula is longer than Excel's {MAX_TEXT_CHARACTERS} characters; join shorter ones with &"
                );
                reader.operand(operand(Kind::Value, Form::Name))?;
            }
            Token::Number(number) => reader.operand(operand(Kind::Value, form(number)))?,
            Token::Word(word) => {
                let form = form(word);
                if let Some((from, to)) = word.split_once("..")
                    && let (Form::Cell(..), Form::Cell(..)) =
                        (self::form(from), self::form(to.trim_start_matches('.')))
                {
                    bail!("{word} is no range of cells, which is written {from}:{to}");
                }
                ensure!(
                    !(word.contains('$') || place.is_some() && form == Form::Beyond)
                        || !matches!(form, Form::Name | Form::Beyond),
                    "{word} is no cell of a sheet, which are A1 to XFD1048576"
                );
                let constant = place.is_none()
                    && ["TRUE", "FALSE"]
                        .iter()
                        .any(|b| word.eq_ignore_ascii_case(b));
                let kind = if constant {
                    Kind::Value
                } else {
                    Kind::Reference
                };
                reader.operand(operand(kind, form))?;
            }
            Token::Structured(_) => {
                reader.shape.structured = true;
                reader.operand(operand(Kind::Reference, Form::Name))?;
            }
            Token::Error(_) => reader.operand(operand(Kind::Reference, Form::Name))?,
            Token::Array(items) => {
                check_array(items)?;
                reader.shape.arrays = true;
                reader.operand(operand(Kind::Value, Form::Name))?;
            }
            Token::Function(name, spaced) => {
                check_function(name)?;
                ensure!(
                    !spaced,
                    "a space parts {name} from its (: write {name}( for the function"
                );
                reader.open(true)?;
            }
            Token::Place(text) => named = Some(text),
            Token::Open => reader.open(false)?,
            Token::Close => reader.close()?,
            Token::Comma => reader.comma()?,
            Token::Semicolon => bail!("the arguments of a function are parted by commas, not by ;"),
            Token::Operator(sign) => reader.sign(sign)?,
        }
        place = named;
    }
    ensure!(reader.groups.len() == 1, "a ( is not closed with )");
    if let Some(place) = place {
        bail!("the cell is missing after {place}!");
    }
    let State::Holds(operand, _) = reader.state else {
        match reader.state {
            State::After(sign) => bail!("a value is missing after {sign}"),
            _ => bail!("the formula is empty"),
        }
    };
    ensure!(
        operand.form != Form::Row || operand.kind == Kind::Value,
        "{} is no cell of a sheet; rows are written 5:5",
        operand.shown
    );
    let mut shape = reader.shape;
    shape.reference = operand.kind == Kind::Reference && !reader.groups[0].calculated;
    shape.extent = operand.extent.filter(|_| shape.reference);
    Ok(shape)
}

/// Checks formula text written without its leading `=`: that Excel reads a
/// formula from it, its parts closed and joined by signs, its cells on a
/// sheet, and its functions in the notation the file uses.
pub fn check_formula(formula: &str) -> Result<()> {
    read_formula(formula).map(|_| ())
}

/// Checks the formula of a data validation or a conditional format, written
/// without its `=`: Excel takes there no array constant, no references
/// joined by a comma or a space, and no structured reference. One that
/// gives the items of a `list` is a text of them or names cells in one row
/// or one column.
pub fn check_rule_formula(formula: &str, list: bool) -> Result<()> {
    let shape = read_formula(formula).map_err(|error| {
        if list && !formula.contains('(') && formula.contains([',', '、']) {
            anyhow::anyhow!("{error}; items written out are given with --list")
        } else {
            error
        }
    })?;
    ensure!(
        !shape.arrays,
        "Excel takes no array constant, such as {{1,2}}, in a rule"
    );
    ensure!(
        !shape.joined,
        "Excel takes no references joined by a comma or a space in a rule; the name of a sheet with a space is written in single quotes, such as 'Sheet 2'!$A$1"
    );
    ensure!(
        !shape.structured,
        "Excel takes no reference to a table by its headings in a rule; name its cells, such as $A$2:$A$9"
    );
    if list && !literal(formula.trim()) {
        ensure!(
            shape.reference,
            "the items of a list are in cells, such as $A$2:$A$9, a defined name of cells, or a function giving cells; items written out are given with --list"
        );
        ensure!(
            shape
                .extent
                .is_none_or(|(columns, rows)| columns == 1 || rows == 1),
            "the cells listing the items are in one column or one row"
        );
    }
    Ok(())
}

/// Whether `text` is one text literal of a formula, `"a"`.
pub fn literal(text: &str) -> bool {
    text.starts_with('"') && literal_end(text, 0, '"') == Some(text.len())
}

/// Whether the text `value`, given without a leading `=`, reads as a formula
/// that names cells or calls a function (`$D$7`, `TODAY()`).
pub fn reads_cells(value: &str) -> bool {
    check_formula(value).is_ok()
        && Tokens::of(value).flatten().any(|token| match token {
            Token::Word(word) => matches!(form(word), Form::Cell(..)),
            Token::Function(name, _) => name.is_ascii(),
            Token::Place(_) | Token::Structured(_) => true,
            _ => false,
        })
}

/// The name of a function without the prefixes the file writes before those
/// newer than Excel 2007, in upper case.
fn bare_function(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    let mut bare = upper.as_str();
    while let Some(rest) = ["_XLFN.", "_XLWS.", "_XLUDF."]
        .iter()
        .find_map(|prefix| bare.strip_prefix(prefix))
    {
        bare = rest;
    }
    bare.to_owned()
}

/// What the formula text (without its leading `=`) reaches outside the
/// workbook, if anything: another workbook, a DDE link or a function that
/// fetches, sends or opens. `None` for a formula that stays in the workbook,
/// and for a text no formula is read from, which [`check_formula`] refuses.
pub fn external_reference(formula: &str) -> Option<String> {
    for token in Tokens::of(formula) {
        match token.ok()? {
            Token::Place(place) => {
                if let Some(quoted) = place.strip_prefix('\'').and_then(|p| p.strip_suffix('\''))
                    && !place.contains("'|")
                {
                    // No sheet name holds these; a path or a workbook does.
                    if quoted.contains(['[', ']', '\\', '/']) {
                        return Some(format!("another workbook ({place})"));
                    }
                } else if place.contains('|') {
                    return Some("a DDE link (|)".to_owned());
                } else if let Some(open) = place.find('[') {
                    let end = bracket_end(place, open).unwrap_or(place.len());
                    return Some(format!("another workbook ({})", &place[open..end]));
                } else if place.contains('\\') {
                    return Some(format!("another workbook ({place})"));
                }
            }
            Token::Function(name, _) => {
                let bare = bare_function(name);
                if OUTSIDE_FUNCTIONS.contains(&bare.as_str()) {
                    return Some(format!("the function {bare}"));
                }
            }
            _ => {}
        }
    }
    None
}

/// The sheets a formula or a link can name, looked up by their names as Excel
/// compares them.
pub struct SheetNames {
    /// The names the sheets have once written, in the order of the workbook.
    written: Vec<String>,
    /// The place in `written` of each name, in lower case: those there, and
    /// the ones the sheets renamed had before.
    places: BTreeMap<String, usize>,
}

impl SheetNames {
    /// Of the sheets `names`, each with the name it has once written.
    pub fn new<'a>(names: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let (before, written): (Vec<&str>, Vec<String>) = names
            .map(|(before, written)| (before, written.to_owned()))
            .unzip();
        let mut places = BTreeMap::new();
        for (index, name) in before.into_iter().enumerate() {
            places.insert(name.to_lowercase(), index);
        }
        // A name given to a sheet is that sheet's, whichever had it before.
        for (index, name) in written.iter().enumerate() {
            places.insert(name.to_lowercase(), index);
        }
        Self { written, places }
    }

    /// The name the sheet called `name` has once written.
    fn written(&self, name: &str) -> Option<&str> {
        let place = self.places.get(&name.to_lowercase())?;
        Some(&self.written[*place])
    }

    /// Checks that the sheets `formula` names are among these: Excel asks for
    /// a file in place of one the workbook does not have.
    pub fn check(&self, formula: &str) -> Result<()> {
        for token in Tokens::of(formula) {
            let Token::Place(place) = token? else {
                continue;
            };
            if external_reference(&format!("{place}!A1")).is_some() {
                continue;
            }
            let quoted = place.strip_prefix('\'').and_then(|p| p.strip_suffix('\''));
            let place = quoted.map_or_else(|| place.to_owned(), |name| name.replace("''", "'"));
            for name in place.split(':') {
                if self.written(name).is_some() {
                    continue;
                }
                // A name with a space was written without its quotes.
                let meant = self.written.iter().find(|sheet| {
                    sheet.len() > name.len()
                        && sheet.ends_with(name)
                        && formula.contains(sheet.as_str())
                });
                if let Some(sheet) = meant.filter(|_| quoted.is_none()) {
                    bail!(
                        "the name of the sheet {sheet} is written in single quotes in a formula: {}!A1",
                        quoted_sheet(sheet)
                    );
                }
                let shown = &self.written[..self.written.len().min(MOST_SHEETS_TOLD)];
                bail!(
                    "the workbook has no sheet {name}; its sheets are {}{}",
                    shown.join(", "),
                    if shown.len() < self.written.len() {
                        ", ..."
                    } else {
                        ""
                    }
                );
            }
        }
        Ok(())
    }

    /// The place in the workbook a link goes to: a cell or a range, of the
    /// sheet named before a `!` when it is another, or a defined name. The
    /// sheet is written by the name it has once written, as no rename changes
    /// the place of a link, and in quotes where its name needs them, which
    /// the location given may leave out.
    pub fn link_location(&self, location: &str) -> Result<String> {
        let given = location.trim();
        let given = given.strip_prefix(['#', '=']).unwrap_or(given);
        let mut placed = given.to_owned();
        if let Some((sheet, cell)) = given.rsplit_once('!') {
            let quoted = sheet.strip_prefix('\'').and_then(|p| p.strip_suffix('\''));
            let named = quoted.map_or_else(|| sheet.to_owned(), |name| name.replace("''", "'"));
            if let Some(sheet) = self.written(&named) {
                placed = if quoted.is_some()
                    || sheet.starts_with(|c: char| c.is_ascii_digit())
                    || !sheet.chars().all(in_word)
                {
                    format!("{}!{cell}", quoted_sheet(sheet))
                } else {
                    format!("{sheet}!{cell}")
                };
            }
        }
        let shape = read_formula(&placed).ok().filter(|shape| {
            shape.reference
                && !shape.joined
                && !Tokens::of(&placed)
                    .flatten()
                    .any(|token| matches!(token, Token::Function(..) | Token::Error(_)))
        });
        ensure!(
            shape.is_some() && external_reference(&placed).is_none(),
            "{location} is no place in the workbook: a link goes to a cell or a range, such as 'Sheet 2'!B5, or to a defined name"
        );
        self.check(&placed)?;
        Ok(placed)
    }
}

/// The most sheets a message lists.
const MOST_SHEETS_TOLD: usize = 20;

/// The name of a sheet in the quotes a formula writes it in.
fn quoted_sheet(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

/// Functions that read cells their arguments do not name, or what is not in
/// the cells, such as which rows are hidden.
const READING_OTHERWISE: [&str; 9] = [
    "AGGREGATE",
    "CELL",
    "GETPIVOTDATA",
    "INDIRECT",
    "INFO",
    "OFFSET",
    "SHEET",
    "SHEETS",
    "SUBTOTAL",
];

/// The structured references of `formula` when its text names every cell it
/// reads, by these and by its references. None where it may read others: by
/// a defined name, a function such as `INDIRECT`, or a range between places
/// it computes (`A1:INDEX(…)`).
pub(super) fn reads_only_named(formula: &str) -> Option<Vec<&str>> {
    if formula.is_empty() || defined_names(formula).next().is_some() {
        return None;
    }
    let mut structured = vec![];
    let (mut after_colon, mut joined, mut closed) = (false, false, false);
    for token in Tokens::of(formula) {
        let token = token.ok()?;
        match token {
            Token::Space => continue,
            // The place of the cell after it.
            Token::Place(_) => {
                closed = false;
                continue;
            }
            Token::Function(name, _)
                if after_colon || READING_OTHERWISE.contains(&bare_function(name).as_str()) =>
            {
                return None;
            }
            Token::Open if after_colon => return None,
            Token::Operator(":") if closed || joined => return None,
            Token::Structured(text) => structured.push(text),
            _ => {}
        }
        joined = after_colon;
        after_colon = matches!(token, Token::Operator(":"));
        closed = matches!(token, Token::Close);
    }
    Some(structured)
}

/// The defined names `formula` uses.
pub(super) fn defined_names(formula: &str) -> impl Iterator<Item = &str> {
    Tokens::of(formula)
        .flatten()
        .filter_map(|token| match token {
            Token::Word(word)
                if form(word) == Form::Name
                    && !["TRUE", "FALSE"]
                        .iter()
                        .any(|b| word.eq_ignore_ascii_case(b)) =>
            {
                Some(word)
            }
            _ => None,
        })
}

fn check_function(name: &str) -> Result<()> {
    let prefixed = name.to_ascii_uppercase().starts_with("_XLFN.");
    let bare = bare_function(name);
    ensure!(
        !EXCEL_ONLY_FUNCTIONS.contains(&bare.as_str()),
        "{name} spills its result or binds names, which Excel stores with metadata a formula text lacks; enter this formula in Excel"
    );
    ensure!(
        prefixed || !FUTURE_FUNCTIONS.contains(&bare.as_str()),
        "{name} is newer than Excel 2007, so the file names it _xlfn.{name}; write _xlfn.{name}( so that Excel does not show #NAME?"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_are_read_as_excel_reads_the_file() {
        for formula in [
            "SUM(A1:A3)*2",
            "IF(A1=\"a(\",'My ''Sheet'''!B2,#N/A)",
            "_xlfn.XLOOKUP(A1,Table1[[#This Row],[Key]],C:C)",
            "SUM({1,2;3,4})",
            "SUM({-1,\"}\";TRUE,#N/A})",
            "[1]Other!A1+_xlfn.IFS(A1,1)",
            "-A1:B2%",
            "2^-1*+3%%",
            ".5+1.5E-3",
            "IF(,,)",
            "NOW()",
            "SUM( A1 , B1 )\n",
            "$1:$5",
            "SUM(1:5,A:$C)",
            "SUM((A1:B2,C3) A1:Z9)",
            "A1:INDEX(B:B,3)",
            "A1:Sheet1!B2",
            "SUM(Sheet1:Sheet3!A1)",
            "表 A1",
            "Table1[[#Headers],['[単位']]]&Table1[A]",
            "Table1[A]:S!B2",
            "SUM(#REF!)+Sheet1!#REF!",
            "売上・税込*1.1",
            "A1<>B1&\"x\"",
            "LOG10(TAX2024)",
            "ID20240101",
        ] {
            check_formula(formula).unwrap_or_else(|e| panic!("{formula}: {e}"));
        }
        for (formula, message) in [
            ("", "empty"),
            ("=A1", "single leading"),
            ("SUM(A1", "( is not closed"),
            ("A1)", ") has no matching"),
            ("\"open", "string literal"),
            ("'Sheet!A1", "sheet name"),
            ("'text'", "double quotes"),
            ("Table1[Key", "[ is not closed"),
            ("{1,2", "{ is not closed"),
            ("{1,2;3}", "rows of one width"),
            ("{A1}", "holds numbers and texts alone"),
            ("XLOOKUP(A1,B:B,C:C)", "_xlfn.XLOOKUP"),
            ("XLOOKUP (A1,B:B,C:C)", "_xlfn.XLOOKUP"),
            ("SUM (A1)", "write SUM("),
            ("UNIQUE\n(A1)", "enter this formula in Excel"),
            ("A1+ifs(A1,1)", "_xlfn.ifs"),
            ("_xlfn._xlws.FILTER(A:A,B:B)", "enter this formula in Excel"),
            ("_xlfn.LET(x,1,x)", "enter this formula in Excel"),
            ("SUM(A1#)", "spill reference"),
            ("@A:A", "_xlfn.SINGLE"),
            ("1+", "missing after +"),
            ("B2>", "missing after >"),
            ("B4>(", "( is not closed"),
            ("(1+)", "missing after +"),
            ("SUM(1+,2)", "missing after +"),
            ("*2", "missing before *"),
            ("1+*2", "between + and *"),
            ("()", "hold nothing"),
            ("B2;C2", "commas, not by ;"),
            ("B2,C2", "arguments of a function"),
            ("(\"a\",\"b\")", "arguments of a function"),
            ("1 2", "nothing joins 1 and 2"),
            ("B4 5", "nothing joins B4 and 5"),
            ("(HYPERLINK)(\"x\")", "nothing joins"),
            ("2026年", "starts with a digit"),
            ("B2..B3", "B2:B3"),
            ("$A$4:", "missing after :"),
            ("A1:B", "no range of cells"),
            ("A1:5", "no range of cells"),
            ("SUM(B2:XFE1)", "XFE1"),
            ("SUM(B2:B1048577)", "B1048577"),
            ("$A$0", "$A$0"),
            ("Sheet1!", "missing after Sheet1!"),
            ("SUM（A1）", "half width"),
            ("A1\u{3000}B1", "full-width space"),
            ("A1~B1", "no sign of a formula"),
        ] {
            let error = check_formula(formula).map_or_else(|e| e.to_string(), |()| "taken".into());
            assert!(error.contains(message), "{formula}: {error}");
        }
        let long = |count: usize| format!("A1=\"{}\"", "字".repeat(count));
        assert!(check_formula(&long(255)).is_ok());
        assert!(check_formula(&long(256)).is_err());
    }

    #[test]
    fn a_rule_takes_less_than_a_cell() {
        for (formula, list) in [
            ("$B2>AVERAGE($B$2:$B$9)", false),
            ("\"a,b\"", true),
            ("$A$2:$A$9", true),
            ("'マスタ データ'!$A$1:$F$1", true),
            ("区分表", true),
            ("INDIRECT($A2)", true),
            ("OFFSET($A$1,0,0,COUNTA($A:$A),1)", true),
        ] {
            check_rule_formula(formula, list).unwrap_or_else(|e| panic!("{formula}: {e}"));
        }
        for (formula, list, message) in [
            ("OR(B2={1,2})", false, "array constant"),
            ("SUM((A1,B2))>1", false, "joined by"),
            ("Table1[区分]", true, "by its headings"),
            ("a,b", true, "given with --list"),
            ("1+2", true, "--list"),
            ("$A$1:$B$3", true, "one column or one row"),
        ] {
            let error = check_rule_formula(formula, list).unwrap_err().to_string();
            assert!(error.contains(message), "{formula}: {error}");
        }
    }

    #[test]
    fn formulas_reaching_outside_the_workbook_are_told_from_those_inside() {
        for formula in [
            "SUM(A1:A3)*2",
            "'My Sheet'!B2&\"http://example.com/[x]y!z|w\"",
            "_xlfn.XLOOKUP(A1,Table1[[#This Row],[Key]],C:C)",
            "SUM(Table1[Amount])*[Rate]",
            "IMAGES!A1+RTD_1",
            "SUM('S:T'!A1)+SUM(S:T!A1)",
            "Table1[A]:S!B2",
        ] {
            assert_eq!(external_reference(formula), None, "{formula}");
        }
        for (formula, found) in [
            ("[1]Other!A1+1", "another workbook ([1])"),
            ("[1]!Name", "another workbook ([1])"),
            ("SUM([Book2.xlsx]Sheet1!A:A)", "another workbook"),
            ("SUM([1]S:T!A1)", "another workbook ([1])"),
            ("SUM([b.xlsx]S:T!A1)", "another workbook"),
            ("S:[1]T!A1", "another workbook"),
            ("'[1]S:T'!A1", "another workbook"),
            ("'C:\\share\\[Book2.xlsx]Sheet1'!A1", "another workbook"),
            ("'\\\\host\\share\\book.xlsx'!Total", "another workbook"),
            ("'https://example.com/[b.xlsx]S'!A1", "another workbook"),
            ("cmd|'/c calc'!A1", "DDE"),
            ("'cmd'|'/c calc'!A1", "DDE"),
            ("WEBSERVICE(\"http://example.com/?\"&A1)", "WEBSERVICE"),
            ("_xlfn.webservice(A1)", "WEBSERVICE"),
            ("_xlfn.WEBSERVICE (A1)", "WEBSERVICE"),
            ("_xludf._xlfn.WEBSERVICE(A1)", "WEBSERVICE"),
            ("_xlfn._xlws.WEBSERVICE(A1)", "WEBSERVICE"),
            ("_xlfn.IMAGE(\"http://example.com/\"&A1)", "IMAGE"),
            ("IMAGE\u{a0}(A1)", "IMAGE"),
            ("IF(A1,HYPERLINK(B1,\"x\"),0)", "HYPERLINK"),
            ("HYPERLINK \t(B1,\"x\")", "HYPERLINK"),
            ("HYPERLINK\r\n(B1,\"x\")", "HYPERLINK"),
            ("RTD(\"p\",,A1)", "RTD"),
            ("RTD (\"p\",,A1)", "RTD"),
            ("CALL(\"k\",\"f\",\"J\")", "CALL"),
        ] {
            let reached = external_reference(formula).unwrap_or_else(|| panic!("{formula}"));
            assert!(reached.contains(found), "{formula}: {reached}");
        }
    }

    #[test]
    fn sheets_and_places_are_those_of_the_workbook() {
        let names = SheetNames::new(
            [
                ("一覧", "一覧"),
                ("マスタ データ", "マスタ データ"),
                ("3月", "3月"),
                ("旧", "新 表"),
                ("入替", "予備"),
                ("元", "入替"),
            ]
            .into_iter(),
        );
        for formula in [
            "一覧!A1",
            "'マスタ データ'!A1:B2",
            "SUM('一覧:3月'!A1)",
            "旧!A1+'新 表'!A1",
            "[1]他!A1",
            "A1",
        ] {
            names
                .check(formula)
                .unwrap_or_else(|e| panic!("{formula}: {e}"));
        }
        for (formula, message) in [
            ("無い!A1", "no sheet 無い; its sheets are 一覧"),
            ("SUM(一覧:無い!A1)", "no sheet 無い"),
            ("マスタ データ!$A$1", "'マスタ データ'!A1"),
        ] {
            let error = names.check(formula).unwrap_err().to_string();
            assert!(error.contains(message), "{formula}: {error}");
        }
        for (given, written) in [
            ("一覧!A1", "一覧!A1"),
            ("#一覧!A1:B2", "一覧!A1:B2"),
            ("マスタ データ!A1", "'マスタ データ'!A1"),
            ("3月!A1", "'3月'!A1"),
            ("'3月'!A1", "'3月'!A1"),
            ("旧!A1", "'新 表'!A1"),
            ("'元'!A1", "'入替'!A1"),
            ("入替!A1", "入替!A1"),
            ("B5", "B5"),
            ("区分表", "区分表"),
        ] {
            assert_eq!(names.link_location(given).unwrap(), written);
        }
        for given in [
            "",
            "無い!A1",
            "一覧!A1:B",
            "一覧!",
            "SUM(A1)",
            "[1]S!A1",
            "a b c",
        ] {
            assert!(names.link_location(given).is_err(), "{given}");
        }
    }
}
