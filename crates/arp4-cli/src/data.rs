use anyhow::{Context, Result, bail, ensure};
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fmt, fs,
    io::Write,
    path::{Component, Path, PathBuf},
};

mod form;
pub mod transaction;
mod violation;
mod yaml;
pub use form::read_as;
pub(crate) use form::{fault, formed};
pub(crate) use violation::Violation;
pub use violation::{validate_member, validate_operation};
pub(crate) use yaml::{Node as YamlNode, Reader as YamlReader};

/// Replaces non-overlapping `edits` of `original` in one pass. Replacing each
/// range in place would move the rest of a large part for every edit.
pub fn splice(
    original: &str,
    mut edits: Vec<(std::ops::Range<usize>, String)>,
    what: &str,
) -> Result<String> {
    edits.sort_by_key(|(range, _)| range.start);
    let mut result = String::with_capacity(original.len());
    let mut end = 0;
    for (range, replacement) in edits {
        ensure!(end <= range.start, "overlapping {what} edits");
        result.push_str(&original[end..range.start]);
        result.push_str(&replacement);
        end = range.end;
    }
    result.push_str(&original[end..]);
    Ok(result)
}
pub fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The SHA-256 of the file at `path`, read a part at a time; with `text`, of
/// its text with each CRLF as LF ([`hash_normalized`]). A document's
/// extraction can be over 100 MiB, and read whole and normalized as a copy it
/// took twice that.
pub fn hash_file(path: &Path, text: bool) -> Result<String> {
    let hashed = hash_read(open_original(path)?, text, HASH_PART);
    hashed.map_err(|error| match error.downcast::<std::io::Error>() {
        Ok(error) => not_read(error, path),
        Err(error) => error,
    })
}

/// The bytes of the original at `path`.
pub fn read_original(path: &Path) -> Result<Vec<u8>> {
    let_read(path, || fs::read(path))
}

/// The original at `path`, or another file, opened to be read.
pub fn open_original(path: &Path) -> Result<fs::File> {
    let_read(path, || fs::File::open(path))
}

/// Copies the original at `path` to the new file `to`.
pub fn copy_original(path: &Path, to: &Path) -> Result<()> {
    let_read(path, || fs::copy(path, to).map(drop))
}

/// What `read` gives of the file `path`, tried again while another program
/// holds it open and lets nobody else read it, as [`move_path`] is.
fn let_read<T>(path: &Path, read: impl FnMut() -> std::io::Result<T>) -> Result<T> {
    // A folder is refused in the words of a file held open.
    let read = match path.is_dir() {
        true => Err(std::io::ErrorKind::IsADirectory.into()),
        false => patiently(read),
    };
    read.map_err(|error| not_read(error, path))
}

/// The refusal of reading the file `path`, which failed with `error`.
fn not_read(error: std::io::Error, path: &Path) -> anyhow::Error {
    held(&error, path, "cannot read the file").unwrap_or_else(|| unread(error, path))
}

/// The bytes [`hash_file`] reads at a time.
const HASH_PART: usize = 1 << 16;

/// The SHA-256 of `bytes`; with `text`, of their text with each CRLF as LF,
/// replaced from the start as [`str::replace`] does, failing as
/// [`String::from_utf8`] fails if they are not UTF-8.
pub fn hash_normalized(bytes: &[u8], text: bool) -> Result<String> {
    let mut digest = Normalized::new(text);
    let held = digest.feed(bytes)?;
    digest.finish(held)
}

/// [`hash_file`] of what `reader` reads, `part` bytes at a time.
fn hash_read(mut reader: impl std::io::Read, text: bool, part: usize) -> Result<String> {
    let mut digest = Normalized::new(text);
    // A character a part ends within is held at the start of the next.
    let mut buffer = vec![0; part + 3];
    let mut held = 0;
    loop {
        let read = match reader.read(&mut buffer[held..held + part]) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        let filled = held + read;
        held = digest.feed(&buffer[..filled])?;
        buffer.copy_within(filled - held..filled, 0);
    }
    digest.finish(held)
}

/// A SHA-256 being taken of bytes given a part at a time, of their text with
/// each CRLF as LF when they are a text.
struct Normalized {
    digest: Sha256,
    text: bool,
    /// Whether the last byte given was a CR not yet written.
    carriage: bool,
    /// The bytes given before the part being given.
    offset: usize,
}

impl Normalized {
    fn new(text: bool) -> Self {
        Self {
            digest: Sha256::new(),
            text,
            carriage: false,
            offset: 0,
        }
    }

    /// Takes in `bytes` but a character they end within, if any, whose bytes
    /// it gives the count of: they are given again before the next.
    fn feed(&mut self, bytes: &[u8]) -> Result<usize> {
        if !self.text {
            self.digest.update(bytes);
            self.offset += bytes.len();
            return Ok(0);
        }
        let valid = match std::str::from_utf8(bytes) {
            Ok(_) => bytes.len(),
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            Err(error) => bail!(
                "invalid utf-8 sequence of {} bytes from index {}",
                error.error_len().unwrap_or(0),
                self.offset + error.valid_up_to()
            ),
        };
        self.normalize(&bytes[..valid]);
        self.offset += valid;
        Ok(bytes.len() - valid)
    }

    /// Writes `bytes` with each CRLF as LF, a CR they end with held until the
    /// byte after it is known.
    fn normalize(&mut self, mut bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if std::mem::take(&mut self.carriage) && bytes[0] != b'\n' {
            self.digest.update(b"\r");
        }
        while let Some(at) = bytes.iter().position(|&byte| byte == b'\r') {
            self.digest.update(&bytes[..at]);
            match bytes.get(at + 1) {
                Some(b'\n') => {}
                Some(_) => self.digest.update(b"\r"),
                None => {
                    self.carriage = true;
                    return;
                }
            }
            bytes = &bytes[at + 1..];
        }
        self.digest.update(bytes);
    }

    /// The hash, `held` the count of the bytes of a character the bytes ended
    /// within.
    fn finish(mut self, held: usize) -> Result<String> {
        ensure!(
            held == 0,
            "incomplete utf-8 byte sequence from index {}",
            self.offset
        );
        if self.carriage {
            self.digest.update(b"\r");
        }
        Ok(format!("{:x}", self.digest.finalize()))
    }
}
pub fn string(value: &Value) -> Result<&str> {
    value.as_str().context("expected string")
}
pub fn array(value: &Value) -> Result<&Vec<Value>> {
    value.as_array().context("expected array")
}
pub fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        _ => "object",
    }
}

/// Where the canonical encoding is written: a buffer, or a hash fed as it goes.
trait Sink {
    fn put(&mut self, text: &str);
}

impl Sink for String {
    fn put(&mut self, text: &str) {
        self.push_str(text);
    }
}

/// A SHA-256 fed in blocks, so that hashing an encoding does not hold it.
struct HashSink {
    hasher: Sha256,
    buffer: Vec<u8>,
}

impl HashSink {
    const BLOCK: usize = 1 << 16;

    fn new() -> Self {
        Self {
            hasher: Sha256::new(),
            buffer: Vec::with_capacity(Self::BLOCK),
        }
    }

    fn finish(mut self) -> String {
        self.hasher.update(&self.buffer);
        format!("{:x}", self.hasher.finalize())
    }
}

impl Sink for HashSink {
    fn put(&mut self, text: &str) {
        self.buffer.extend_from_slice(text.as_bytes());
        if self.buffer.len() >= Self::BLOCK {
            self.hasher.update(&self.buffer);
            self.buffer.clear();
        }
    }
}

/// A writer the encoding goes to as it is made, keeping the first error.
struct WriteSink<W: Write> {
    out: W,
    error: Option<std::io::Error>,
}

impl<W: Write> Sink for WriteSink<W> {
    fn put(&mut self, text: &str) {
        if self.error.is_none()
            && let Err(error) = self.out.write_all(text.as_bytes())
        {
            self.error = Some(error);
        }
    }
}

fn indent(out: &mut impl Sink, depth: usize) {
    for _ in 0..depth {
        out.put("  ");
    }
}

/// The members of an object, which an empty one has none of. The items of an
/// array held by a member named in `inline` are written one per line.
fn render_fields<'a>(
    fields: impl Iterator<Item = (&'a String, &'a Value)>,
    depth: usize,
    inline: &[&str],
    out: &mut impl Sink,
) {
    let mut fields = fields.peekable();
    if fields.peek().is_none() {
        out.put("{}");
        return;
    }
    out.put(
        "{
",
    );
    for (index, (k, v)) in fields.enumerate() {
        if index > 0 {
            out.put(
                ",
",
            );
        }
        indent(out, depth + 1);
        put_string(k, out);
        out.put(": ");
        match v {
            Value::Array(items) if !items.is_empty() && inline.contains(&k.as_str()) => {
                out.put(
                    "[
",
                );
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.put(
                            ",
",
                        );
                    }
                    indent(out, depth + 2);
                    render_line(item, out);
                }
                out.put(
                    "
",
                );
                indent(out, depth + 1);
                out.put("]");
            }
            _ => render(v, depth + 1, inline, out),
        }
    }
    out.put(
        "
",
    );
    indent(out, depth);
    out.put("}");
}

// Canonical JSON encoding preserves exponent signs and float representation for stable hashes.
fn render(v: &Value, depth: usize, inline: &[&str], out: &mut impl Sink) {
    match v {
        Value::Object(map) => render_fields(map.iter(), depth, inline, out),
        Value::Array(items) if !items.is_empty() => {
            out.put(
                "[
",
            );
            for (index, v) in items.iter().enumerate() {
                if index > 0 {
                    out.put(
                        ",
",
                    );
                }
                indent(out, depth + 1);
                render(v, depth + 1, inline, out);
            }
            out.put(
                "
",
            );
            indent(out, depth);
            out.put("]");
        }
        _ => render_scalar(v, out),
    }
}

/// `v` on one line, its members and items separated by `, `.
fn render_line(v: &Value, out: &mut impl Sink) {
    match v {
        Value::Object(map) => {
            out.put("{");
            for (index, (k, v)) in map.iter().enumerate() {
                if index > 0 {
                    out.put(", ");
                }
                put_string(k, out);
                out.put(": ");
                render_line(v, out);
            }
            out.put("}");
        }
        Value::Array(items) => {
            out.put("[");
            for (index, v) in items.iter().enumerate() {
                if index > 0 {
                    out.put(", ");
                }
                render_line(v, out);
            }
            out.put("]");
        }
        _ => render_scalar(v, out),
    }
}

fn render_scalar(v: &Value, out: &mut impl Sink) {
    match v {
        Value::Number(n) if n.is_f64() => {
            let f = n.as_f64().unwrap();
            if f != 0.0 && (f.abs() >= 1e16 || f.abs() < 1e-4) {
                let repr = format!("{f:e}");
                let (mantissa, exponent) = repr.split_once('e').unwrap();
                let exp: i32 = exponent.parse().unwrap();
                out.put(&format!("{mantissa}e{exp:+03}"));
            } else {
                let s = f.to_string();
                out.put(&s);
                if !s.contains('.') {
                    out.put(".0");
                }
            }
        }
        Value::String(text) => put_string(text, out),
        _ => out.put(&serde_json::to_string(v).unwrap()),
    }
}

/// `text` as a JSON string, as `serde_json` writes it: written as it is when
/// nothing in it is escaped, which most text is, rather than encoded apart
/// first.
fn put_string(text: &str, out: &mut impl Sink) {
    if text
        .bytes()
        .all(|byte| byte >= 0x20 && byte != b'"' && byte != b'\\')
    {
        out.put("\"");
        out.put(text);
        out.put("\"");
    } else {
        out.put(&serde_json::to_string(text).unwrap());
    }
}

/// `value` on one line, as the line encodings write an item of a list they
/// write a line to an item.
pub fn line(value: &Value) -> String {
    let mut out = String::new();
    render_line(value, &mut out);
    out
}

/// Written into one buffer: rendering each nested value to its own string would
/// copy every byte once per enclosing level of large inputs and extractions.
pub fn encoded(value: &Value) -> Vec<u8> {
    encoded_lines(value, &[])
}

/// [`encoded`], with each item of an array held by a member named in `inline` on
/// one line of its own, as an extraction keeps its cells: a changed item is
/// one changed line of a diff.
pub fn encoded_lines(value: &Value, inline: &[&str]) -> Vec<u8> {
    let mut out = String::new();
    render(value, 0, inline, &mut out);
    out.push('\n');
    out.into_bytes()
}

/// `hash(&encoded(value))`, without holding the encoding.
pub fn hash_encoded(value: &Value) -> String {
    hash_encoded_lines(value, &[])
}

/// `hash(&encoded_lines(value, inline))`, without holding the encoding.
pub fn hash_encoded_lines(value: &Value, inline: &[&str]) -> String {
    let mut digest = HashSink::new();
    render(value, 0, inline, &mut digest);
    digest.put(
        "
",
    );
    digest.finish()
}

/// [`hash_encoded`] of an object without its member `skip`, without copying it.
pub fn hash_encoded_without(value: &Value, skip: &str) -> String {
    let mut digest = HashSink::new();
    match value.as_object() {
        Some(map) => render_fields(map.iter().filter(|(k, _)| *k != skip), 0, &[], &mut digest),
        None => render(value, 0, &[], &mut digest),
    }
    digest.put(
        "
",
    );
    digest.finish()
}

/// [`hash_encoded`] of an array given an item at a time, without holding the
/// array: a reader takes the items of a large array apart as it reads them.
pub struct ArrayDigest {
    digest: HashSink,
    items: usize,
}

impl ArrayDigest {
    pub fn new() -> Self {
        Self {
            digest: HashSink::new(),
            items: 0,
        }
    }

    /// Hashes the next item.
    pub fn push(&mut self, item: &Value) {
        self.digest.put(if self.items == 0 { "[\n" } else { ",\n" });
        indent(&mut self.digest, 1);
        render(item, 1, &[], &mut self.digest);
        self.items += 1;
    }

    /// [`hash_encoded`] of the array of the items pushed.
    pub fn finish(mut self) -> String {
        self.digest
            .put(if self.items == 0 { "[]\n" } else { "\n]\n" });
        self.digest.finish()
    }
}

impl Default for ArrayDigest {
    fn default() -> Self {
        Self::new()
    }
}

/// A value [`hash_encoded_lazy`] hashes as [`hash_encoded`] hashes it, with
/// the items of its arrays made only as they are hashed: a large array is not
/// held whole.
pub enum Lazy<'a> {
    Value(Value),
    Borrowed(&'a Value),
    /// An object, its members in any order.
    Object(Vec<(&'a str, Lazy<'a>)>),
    Items(Box<dyn Iterator<Item = Result<Lazy<'a>>> + 'a>),
    /// A value the line encodings write whole on one line, as a list short
    /// enough to read at a glance.
    Line(Value),
    /// A [`Lazy::Line`] written already, as [`line`] writes it: the items of
    /// a large list are written on several threads.
    Rendered(String),
}

impl<'a> Lazy<'a> {
    /// The members of the object `fields` without those in `skip`, borrowed.
    pub fn members(fields: &'a Value, skip: &[&str]) -> Vec<(&'a str, Lazy<'a>)> {
        fields
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, _)| !skip.contains(&key.as_str()))
            .map(|(key, value)| (key.as_str(), Lazy::Borrowed(value)))
            .collect()
    }

    /// The value `self` stands for, made whole.
    pub fn into_value(self) -> Result<Value> {
        Ok(match self {
            Lazy::Value(value) | Lazy::Line(value) => value,
            Lazy::Borrowed(value) => value.clone(),
            Lazy::Rendered(line) => serde_json::from_str(&line)?,
            Lazy::Object(members) => Value::Object(
                members
                    .into_iter()
                    .map(|(key, member)| Ok((key.to_owned(), member.into_value()?)))
                    .collect::<Result<_>>()?,
            ),
            Lazy::Items(items) => Value::Array(
                items
                    .map(|item| item?.into_value())
                    .collect::<Result<_>>()?,
            ),
        })
    }
}

/// A [`Lazy`] serialized once, as the value it stands for is: an object's
/// members in order and an array's items as they are made.
struct Once<'a>(std::cell::RefCell<Option<Lazy<'a>>>);

impl serde::Serialize for Once<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::{Error, SerializeMap, SerializeSeq};
        let lazy = self
            .0
            .borrow_mut()
            .take()
            .ok_or_else(|| S::Error::custom("a lazy value is written once"))?;
        match lazy {
            Lazy::Value(value) | Lazy::Line(value) => value.serialize(serializer),
            Lazy::Borrowed(value) => value.serialize(serializer),
            Lazy::Rendered(line) => serde_json::from_str::<Value>(&line)
                .map_err(S::Error::custom)?
                .serialize(serializer),
            Lazy::Object(mut members) => {
                members.sort_by(|a, b| a.0.cmp(b.0));
                let mut map = serializer.serialize_map(Some(members.len()))?;
                for (key, member) in members {
                    map.serialize_entry(key, &Once(std::cell::RefCell::new(Some(member))))?;
                }
                map.end()
            }
            Lazy::Items(items) => {
                let mut seq = serializer.serialize_seq(None)?;
                for item in items {
                    let item = item.map_err(|error| S::Error::custom(format!("{error:#}")))?;
                    seq.serialize_element(&Once(std::cell::RefCell::new(Some(item))))?;
                }
                seq.end()
            }
        }
    }
}

/// [`render`] of `value`, the items of an array held by a member named in
/// `inline` on one line of their own, as [`encoded_lines`] writes them, and a
/// [`Lazy::Line`] whole on one line.
fn render_lazy(value: Lazy<'_>, depth: usize, inline: &[&str], out: &mut impl Sink) -> Result<()> {
    match value {
        Lazy::Value(value) => render(&value, depth, inline, out),
        Lazy::Borrowed(value) => render(value, depth, inline, out),
        Lazy::Line(value) => render_line(&value, out),
        Lazy::Rendered(line) => out.put(&line),
        Lazy::Object(mut members) => {
            if members.is_empty() {
                out.put("{}");
                return Ok(());
            }
            members.sort_by(|a, b| a.0.cmp(b.0));
            out.put("{\n");
            for (index, (key, member)) in members.into_iter().enumerate() {
                if index > 0 {
                    out.put(",\n");
                }
                indent(out, depth + 1);
                put_string(key, out);
                out.put(": ");
                if inline.contains(&key) {
                    render_lines(member, depth + 1, inline, out)?;
                } else {
                    render_lazy(member, depth + 1, inline, out)?;
                }
            }
            out.put("\n");
            indent(out, depth);
            out.put("}");
        }
        Lazy::Items(items) => {
            let mut empty = true;
            for item in items {
                let item = item?;
                out.put(if empty { "[\n" } else { ",\n" });
                empty = false;
                indent(out, depth + 1);
                render_lazy(item, depth + 1, inline, out)?;
            }
            if empty {
                out.put("[]");
            } else {
                out.put("\n");
                indent(out, depth);
                out.put("]");
            }
        }
    }
    Ok(())
}

/// The member `value` of a member named in the `inline` of [`render_lazy`]:
/// a non-empty array with each item on one line, anything else as
/// [`render`] writes it.
fn render_lines(value: Lazy<'_>, depth: usize, inline: &[&str], out: &mut impl Sink) -> Result<()> {
    let items: Box<dyn Iterator<Item = Result<Lazy<'_>>> + '_> = match value {
        Lazy::Items(items) => items,
        Lazy::Borrowed(Value::Array(items)) => {
            Box::new(items.iter().map(|item| Ok(Lazy::Borrowed(item))))
        }
        Lazy::Value(Value::Array(items)) => {
            Box::new(items.into_iter().map(|item| Ok(Lazy::Value(item))))
        }
        other => return render_lazy(other, depth, inline, out),
    };
    let mut empty = true;
    for item in items {
        let item = item?;
        out.put(if empty { "[\n" } else { ",\n" });
        empty = false;
        indent(out, depth + 1);
        match item {
            Lazy::Rendered(line) => out.put(&line),
            Lazy::Borrowed(value) => render_line(value, out),
            other => render_line(&other.into_value()?, out),
        }
    }
    if empty {
        out.put("[]");
    } else {
        out.put("\n");
        indent(out, depth);
        out.put("]");
    }
    Ok(())
}

/// `hash(&encoded(value))` of the value `value` stands for, made only as it is
/// hashed.
pub fn hash_encoded_lazy(value: Lazy<'_>) -> Result<String> {
    hash_encoded_lazy_lines(value, &[])
}

/// `hash(&encoded_lines(value, inline))` of the value `value` stands for,
/// made only as it is hashed.
pub fn hash_encoded_lazy_lines(value: Lazy<'_>, inline: &[&str]) -> Result<String> {
    let mut digest = HashSink::new();
    render_lazy(value, 0, inline, &mut digest)?;
    digest.put("\n");
    Ok(digest.finish())
}

/// Whether `expected`, each `\r\n` read as `\n`, is `encoded_lines(value,
/// inline)` of the value `value` stands for: compared as it is made rather
/// than held, as the encoding of a large extraction is.
pub fn is_encoded_lazy_lines(value: Lazy<'_>, inline: &[&str], expected: &[u8]) -> Result<bool> {
    let mut compared = CompareSink {
        rest: expected,
        crlf: expected.contains(&b'\r'),
        same: true,
    };
    render_lazy(value, 0, inline, &mut compared)?;
    compared.put("\n");
    Ok(compared.same && compared.rest.is_empty())
}

/// What an encoding is compared with as it is made: the bytes not yet
/// matched, and whether they all matched so far.
struct CompareSink<'a> {
    rest: &'a [u8],
    /// Whether `rest` holds a `\r`, each before `\n` read as nothing.
    crlf: bool,
    same: bool,
}

impl Sink for CompareSink<'_> {
    fn put(&mut self, text: &str) {
        if !self.same {
            return;
        }
        if !self.crlf {
            match self.rest.strip_prefix(text.as_bytes()) {
                Some(rest) => self.rest = rest,
                None => self.same = false,
            }
            return;
        }
        for &byte in text.as_bytes() {
            if self.rest.starts_with(b"\r\n") {
                self.rest = &self.rest[1..];
            }
            match self.rest.split_first() {
                Some((&next, rest)) if next == byte => self.rest = rest,
                _ => {
                    self.same = false;
                    return;
                }
            }
        }
    }
}

/// `encoded_lines(value, inline)` of the value `value` stands for, made as it
/// is written into the buffer.
pub fn encoded_lazy_lines(value: Lazy<'_>, inline: &[&str]) -> Result<Vec<u8>> {
    let mut out = String::new();
    render_lazy(value, 0, inline, &mut out)?;
    out.push('\n');
    Ok(out.into_bytes())
}

// JSON with unique keys and finite numbers. Each node is moved into its parent:
/// `json!` on a built array would copy it again at every enclosing level.
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Strict;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("finite JSON-compatible value with unique string keys")
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_none<E: de::Error>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Bool(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Number(v.into())))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Number(v.into())))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Strict, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| Strict(Value::Number(n)))
                    .ok_or_else(|| E::custom("non-finite number"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::String(v.to_owned())))
            }
            fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::String(v)))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut list = vec![];
                while let Some(Strict(v)) = seq.next_element()? {
                    list.push(v)
                }
                Ok(Strict(Value::Array(list)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some(Strict(key)) = map.next_key()? {
                    let Value::String(key) = key else {
                        return Err(de::Error::custom("keys must be strings"));
                    };
                    let Strict(v) = map.next_value()?;
                    if values.insert(key, v).is_some() {
                        return Err(de::Error::custom("duplicate key"));
                    }
                }
                Ok(Strict(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// The members of a mapping besides a list, and the key and value of each
/// item of the list ([`parse_listing`]).
pub type Listing = (serde_json::Map<String, Value>, Vec<(String, Value)>);

/// The YAML document `text`, a mapping whose member `list` is a list of
/// mappings of one member each, as its other members and the key and value of
/// each item of `list`; none for any other document or one [`parse`] refuses.
pub fn parse_listing(text: &str, list: &str) -> Option<Listing> {
    yaml::parse_listing(text, list)
}
pub fn parse(text: &str, is_json: bool) -> Result<Value> {
    if is_json {
        Ok(serde_json::from_str::<Strict>(text)?.0)
    } else {
        yaml::parse(text)
    }
}
/// [`parse`] of values keyed by row numbers or headings, where a key YAML
/// reads as a number (`8: 備考`) is its text.
pub fn parse_keyed(text: &str, is_json: bool) -> Result<Value> {
    if is_json {
        parse(text, is_json)
    } else {
        yaml::parse_keyed(text)
    }
}
/// [`parse`] with each number the text it is written as, but below the
/// members named `values`: `1.10`, `0012` and `2026.10` are those texts, which
/// the numbers they read as are not.
pub fn parse_written(text: &str, is_json: bool, values: &'static str) -> Result<Value> {
    if !is_json {
        return yaml::parse_written(text, values);
    }
    let read = parse(text, is_json)?;
    let mut quoted = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let length = match c {
            '"' => {
                let mut escaped = false;
                rest.char_indices()
                    .skip(1)
                    .find(|&(_, c)| {
                        let ends = c == '"' && !escaped;
                        escaped = c == '\\' && !escaped;
                        ends
                    })
                    .map_or(rest.len(), |(at, _)| at + 1)
            }
            '-' | '0'..='9' => {
                let end =
                    rest.find(|c: char| !matches!(c, '-' | '+' | '.' | 'e' | 'E' | '0'..='9'));
                let length = end.unwrap_or(rest.len());
                quoted.push('"');
                quoted.push_str(&rest[..length]);
                quoted.push('"');
                rest = &rest[length..];
                continue;
            }
            c => c.len_utf8(),
        };
        quoted.push_str(&rest[..length]);
        rest = &rest[length..];
    }
    let mut written = parse(&quoted, true)?;
    keep_values(&mut written, read, values);
    Ok(written)
}
/// Gives the members named `values` of `written` what they are in `read`.
fn keep_values(written: &mut Value, read: Value, values: &str) {
    match (written, read) {
        (Value::Object(written), Value::Object(read)) => {
            for (key, read) in read {
                if key == values {
                    written.insert(key, read);
                } else if let Some(written) = written.get_mut(&key) {
                    keep_values(written, read, values);
                }
            }
        }
        (Value::Array(written), Value::Array(read)) => {
            for (written, read) in written.iter_mut().zip(read) {
                keep_values(written, read, values);
            }
        }
        _ => {}
    }
}
/// The compiled validator of document schema `name`. Inspection validates every
/// content page, so each schema is parsed and compiled once.
fn validator(name: &str) -> Result<std::sync::Arc<jsonschema::Validator>> {
    validator_at(name, "")
}
/// The compiled validator of the part at the JSON pointer `pointer` of
/// document schema `name`, the whole schema for an empty pointer.
fn validator_at(name: &str, pointer: &str) -> Result<std::sync::Arc<jsonschema::Validator>> {
    type Validators = BTreeMap<(String, String), std::sync::Arc<jsonschema::Validator>>;
    static VALIDATORS: std::sync::LazyLock<std::sync::Mutex<Validators>> =
        std::sync::LazyLock::new(Default::default);
    let mut validators = VALIDATORS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = (name.to_owned(), pointer.to_owned());
    if let Some(validator) = validators.get(&key) {
        return Ok(validator.clone());
    }
    let schema = crate::schema(name).unwrap_or(Value::Null);
    let part = schema
        .pointer(pointer)
        .with_context(|| format!("{name} has no part {pointer}"))?;
    let validator = std::sync::Arc::new(jsonschema::validator_for(part)?);
    validators.insert(key, validator.clone());
    Ok(validator)
}
/// Checks `value`, the item `at` of a document of schema `name`, against the
/// part at the JSON pointer `pointer` of the schema, which holds no
/// reference: a reader checks the items of a large list as it reads them
/// rather than the document whole.
pub fn validate_part(name: &str, pointer: &str, at: &str, value: &Value) -> Result<()> {
    if let Err(error) = validator_at(name, pointer)?.validate(value) {
        let told = Violation::of(&error, true, &|error| fixed_value(name, pointer, error));
        bail!("{name}: {} at {at}{}", told.message, told.path)
    };
    Ok(())
}
/// The value to write when the schema fixes it, for a fixed value given wrong
/// or left out: agents wrote `"schema_version": 1` or `"7"`, or omitted it,
/// and the bare messages (`"1" was expected`) do not tell the string from the
/// number. `pointer` is where the validated part sits in schema `name`.
fn fixed_value(name: &str, pointer: &str, error: &jsonschema::ValidationError<'_>) -> String {
    use jsonschema::error::ValidationErrorKind;
    match error.kind() {
        ValidationErrorKind::Constant { expected_value } => format!(
            ": write exactly {expected_value} (a JSON {}), not {}",
            json_type(expected_value),
            error.instance()
        ),
        ValidationErrorKind::Required { property } => {
            let path = error.schema_path().to_string();
            let object = path.strip_suffix("/required").unwrap_or(&path);
            let schema = crate::schema(name).unwrap_or(Value::Null);
            let fixed = property.as_str().and_then(|key| {
                schema.pointer(&format!("{pointer}{object}/properties/{key}/const"))
            });
            fixed.map_or_else(String::new, |value| format!(": add {property}: {value}"))
        }
        // The members of which each form takes one.
        ValidationErrorKind::OneOfMultipleValid { .. } => {
            let schema = crate::schema(name).unwrap_or(Value::Null);
            let forms = schema.pointer(&format!("{pointer}{}", error.schema_path()));
            let names: Vec<&str> = forms
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|form| form["required"][0].as_str())
                .collect();
            if names.is_empty() {
                String::new()
            } else {
                format!(": give only one of {}", names.join(", "))
            }
        }
        // A request written as an older contract took it, or as a stored
        // file is.
        ValidationErrorKind::AdditionalProperties { unexpected } => format!(
            ": remove {}; the contract does not take {}",
            unexpected.join(", "),
            if unexpected.len() == 1 { "it" } else { "them" }
        ),
        _ => String::new(),
    }
}
fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
pub fn validate(name: &str, value: &Value) -> Result<()> {
    if let Err(error) = validator(name)?.validate(value) {
        let told = Violation::of(&error, true, &|error| fixed_value(name, "", error));
        if told.path.is_empty() {
            bail!("{name}: {}", told.message)
        }
        bail!("{name}: {} at {}", told.message, told.path)
    };
    // A journal recording nothing is left out.
    if name == "mappings"
        && let Some(journal) = value.get("interpretation")
    {
        crate::document_structure::validate_corrections(journal)?;
    }
    Ok(())
}
pub fn read(path: &Path, schema: Option<&str>) -> Result<Value> {
    let text = fs::read_to_string(path).map_err(|error| unread(error, path))?;
    // A request written by Windows PowerShell as UTF-8 starts with a byte
    // order mark, which is no part of its JSON or YAML.
    let json = path.extension().is_some_and(|s| s == "json");
    let value = parse(text.strip_prefix('\u{feff}').unwrap_or(&text), json)
        .with_context(|| not_parsed(&path.display().to_string(), json))?;
    if let Some(name) = schema {
        validate(name, &value)?
    }
    Ok(value)
}
/// `error` of reading the file `path`, which it does not name.
pub fn unread(error: std::io::Error, path: &Path) -> anyhow::Error {
    let what = if path.is_dir() {
        "a folder is there, not a file"
    } else {
        "cannot be read"
    };
    anyhow::Error::new(error).context(format!("{}: {what}", path.display()))
}
/// What is wrong with the text of `name`, which [`parse`] refused, read as
/// JSON alone when `json`.
pub fn not_parsed(name: &str, json: bool) -> String {
    if json {
        format!(
            "{name} is read as JSON by its extension, and is not valid JSON (YAML goes in a .yml file)"
        )
    } else {
        format!("{name} is not valid YAML or JSON")
    }
}
/// The result `compute` gives, kept in the file `key` of `directory`, one of
/// `.arp/cache/`, with the newest `kept` others. The file names its key, so
/// that one of any other content is made again.
pub fn kept_result(
    directory: &Path,
    key: &str,
    kept: usize,
    compute: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    let path = directory.join(format!("{key}.json"));
    if let Some(mut saved) = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        && saved["key"] == key
        && let Some(result) = saved.get_mut("result")
    {
        return Ok(result.take());
    }
    let result = compute()?;
    // A command that cannot keep its result still answers; the next computes
    // it again.
    let saved = json!({"key":key,"result":result});
    if replace_cache(&path, &serde_json::to_vec(&saved)?).is_ok() {
        keep_newest(directory, kept);
    }
    let Value::Object(mut saved) = saved else {
        unreachable!("an object")
    };
    Ok(saved.remove("result").unwrap_or_default())
}
/// What a panic told, in `panic`, the payload it left.
pub fn panic_message(panic: &(dyn std::any::Any + Send)) -> &str {
    panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("no message")
}
/// Stores [`serialized`] of `value` at `path` as [`replace`] does, encoding
/// it straight into the file: a large output encoded whole first was held
/// twice, as the value and as its bytes.
pub fn write(path: &Path, value: &Value) -> Result<()> {
    write_lazy(path, Lazy::Borrowed(value))
}
/// [`write`] of the value `lazy` stands for, made only as it is written: a
/// large output is not held whole.
pub fn write_lazy(path: &Path, lazy: Lazy<'_>) -> Result<()> {
    write_lazy_lines(path, lazy, &[])
}

/// [`write_lazy`], a JSON file with each item of an array held by a member
/// named in `inline` on one line of its own, as [`encoded_lazy_lines`] writes
/// it.
pub fn write_lazy_lines(path: &Path, lazy: Lazy<'_>, inline: &[&str]) -> Result<()> {
    replace_streamed(path, |out| {
        if path.extension().is_some_and(|s| s == "json") {
            let mut sink = WriteSink { out, error: None };
            render_lazy(lazy, 0, inline, &mut sink)?;
            sink.put("\n");
            if let Some(error) = sink.error {
                return Err(error.into());
            }
        } else {
            serde_saphyr::to_io_writer(out, &Once(std::cell::RefCell::new(Some(lazy))))?;
        }
        Ok(())
    })
}
/// [`write_lazy_lines`] of a JSON file, returning the hash of the bytes it
/// writes, `hash(&encoded_lazy_lines(lazy, inline))`: the encoding of a
/// large record is as large as the record, and is hashed as it is written
/// rather than held.
pub fn write_hashed_lazy_lines(path: &Path, lazy: Lazy<'_>, inline: &[&str]) -> Result<String> {
    struct Both<W: Write> {
        write: WriteSink<W>,
        hash: HashSink,
    }
    impl<W: Write> Sink for Both<W> {
        fn put(&mut self, text: &str) {
            self.write.put(text);
            self.hash.put(text);
        }
    }
    let mut digest = None;
    replace_streamed(path, |out| {
        let mut sink = Both {
            write: WriteSink { out, error: None },
            hash: HashSink::new(),
        };
        render_lazy(lazy, 0, inline, &mut sink)?;
        sink.put(
            "
",
        );
        if let Some(error) = sink.write.error {
            return Err(error.into());
        }
        digest = Some(sink.hash.finish());
        Ok(())
    })?;
    digest.context("record not written")
}
/// `items` in as much room as they take, for a list held long after it is
/// made. `Vec::shrink_to_fit` leaves a list in its room when the list takes
/// half of it or more, as the allocator keeps a block shrunk by no more than
/// half where it is: the items are moved to room of their own instead.
pub fn exact<T>(mut items: Vec<T>) -> Vec<T> {
    if items.capacity() == items.len() {
        return items;
    }
    let mut exact = Vec::with_capacity(items.len());
    exact.append(&mut items);
    exact
}
/// [`exact`] of a text.
pub fn exact_text(text: String) -> String {
    if text.capacity() == text.len() {
        return text;
    }
    let mut exact = String::with_capacity(text.len());
    exact.push_str(&text);
    exact
}
/// [`replace`] with the bytes `fill` writes, buffered, rather than bytes
/// held whole first.
pub fn replace_streamed(
    path: &Path,
    fill: impl FnOnce(&mut std::io::BufWriter<&mut fs::File>) -> Result<()>,
) -> Result<()> {
    replace_buffered(path, true, fill)
}
/// [`replace_cache`] with the bytes `fill` writes, buffered, as
/// [`replace_streamed`] writes them.
pub fn replace_cache_streamed(
    path: &Path,
    fill: impl FnOnce(&mut std::io::BufWriter<&mut fs::File>) -> Result<()>,
) -> Result<()> {
    replace_buffered(path, false, fill)
}
fn replace_buffered(
    path: &Path,
    durable: bool,
    fill: impl FnOnce(&mut std::io::BufWriter<&mut fs::File>) -> Result<()>,
) -> Result<()> {
    replace_with(path, durable, |file| {
        let mut out = std::io::BufWriter::with_capacity(1 << 16, file);
        fill(&mut out)?;
        out.flush()?;
        Ok(())
    })
}
/// [`replace_streamed`], returning the hash [`hash_file`] takes of the file,
/// as a text when `text`, taken of the bytes as they are written: a file
/// opened again just after it is written is slow to read on Windows.
pub fn replace_streamed_hashed(
    path: &Path,
    text: bool,
    fill: impl FnOnce(&mut std::io::BufWriter<HashingWriter<&mut fs::File>>) -> Result<()>,
) -> Result<String> {
    let mut digest = None;
    replace_with(path, true, |file| {
        let mut out = std::io::BufWriter::with_capacity(1 << 16, HashingWriter::new(file, text));
        fill(&mut out)?;
        let hashing = out.into_inner().map_err(|error| error.into_error())?;
        digest = Some(hashing.finish()?);
        Ok(())
    })?;
    digest.context("file not written")
}

/// A writer passing what it is given on to another, taking the hash
/// [`hash_file`] takes of it as it goes, [`HASH_PART`] bytes at a time as
/// [`hash_read`] takes them.
pub struct HashingWriter<W: Write> {
    inner: W,
    digest: Normalized,
    /// What is given but not yet hashed, a character a part ended within
    /// first.
    pending: Vec<u8>,
}

impl<W: Write> HashingWriter<W> {
    fn new(inner: W, text: bool) -> Self {
        Self {
            inner,
            digest: Normalized::new(text),
            pending: Vec::with_capacity(HASH_PART + 3),
        }
    }

    fn take(&mut self, mut bytes: &[u8]) -> Result<()> {
        while !bytes.is_empty() {
            let room = HASH_PART.saturating_sub(self.pending.len()).max(1);
            let (part, rest) = bytes.split_at(bytes.len().min(room));
            self.pending.extend_from_slice(part);
            bytes = rest;
            if self.pending.len() >= HASH_PART {
                self.hash_pending()?;
            }
        }
        Ok(())
    }

    /// Hashes what is pending but a character it ends within.
    fn hash_pending(&mut self) -> Result<()> {
        let held = self.digest.feed(&self.pending)?;
        let len = self.pending.len();
        self.pending.copy_within(len - held..len, 0);
        self.pending.truncate(held);
        Ok(())
    }

    fn finish(mut self) -> Result<String> {
        self.hash_pending()?;
        let held = self.pending.len();
        self.digest.finish(held)
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.take(&bytes[..written])
            .map_err(std::io::Error::other)?;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
/// The bytes [`write`] stores for `value` at `path`: canonical JSON or YAML.
pub fn serialized(path: &Path, value: &Value) -> Result<Vec<u8>> {
    Ok(if path.extension().is_some_and(|s| s == "json") {
        encoded(value)
    } else {
        serde_saphyr::to_string(value)?.into_bytes()
    })
}
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_with(path, true, |file| Ok(file.write_all(bytes)?))
}
/// [`replace`] for a file of `.arp/cache/` or of a workflow's status cache,
/// which is made again when it is lost or does not read back. It still takes
/// the place of the old file whole, but is not flushed to the disk first,
/// which took longer than writing it.
pub fn replace_cache(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_with(path, false, |file| Ok(file.write_all(bytes)?))
}
/// A new file that `fill` writes takes the place of `path` whole, flushed to
/// the disk first when `durable`. A failure to put it there names `path`, and
/// tells when another program holds it open ([`in_use`]), once it is tried
/// again for a while ([`patiently`]).
fn replace_with(
    path: &Path,
    durable: bool,
    fill: impl FnOnce(&mut fs::File) -> Result<()>,
) -> Result<()> {
    let (mut tmp, place) = beside(path)?;
    fill(tmp.as_file_mut())?;
    if durable {
        tmp.as_file().sync_all()?;
    }
    let mut written = Some(tmp);
    let mut put = || match written
        .take()
        .expect("a failure gives it back")
        .persist(&place)
    {
        Ok(_) => Ok(()),
        Err(failed) => {
            written = Some(failed.file);
            Err(failed.error)
        }
    };
    // Windows denies access to a folder and a read-only file in the words of
    // one held open, and no wait mends that.
    let waits = |file: fs::Metadata| file.is_file() && !file.permissions().readonly();
    let put = match fs::metadata(path).is_ok_and(waits) {
        true => patiently(put),
        false => put(),
    };
    put.map_err(|error| in_use(error, path, "cannot write the file"))
}
/// A new temporary file in the folder of `path`, made first, and `path`, both
/// [`verbatim`]: tempfile's persist gives Windows the paths as they are.
pub fn beside(path: &Path) -> Result<(tempfile::NamedTempFile, PathBuf)> {
    let path = verbatim(path)?;
    let parent = path.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    Ok((tempfile::NamedTempFile::new_in(parent)?, path))
}
/// `path` as Windows takes a path of any length: absolute, without `.` or
/// `..`, as `\\?\C:\…` or `\\?\UNC\server\share\…`. Rust's file functions do
/// this themselves, but tempfile's persist and SQLite give Windows a path as
/// it is, and Windows refuses one of 260 characters or more unless every
/// program is set up for long paths. Other systems take `path` as it is.
pub fn verbatim(path: &Path) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use std::path::Prefix;
        let absolute = std::path::absolute(path)?;
        let wide: Vec<u16> = absolute.as_os_str().encode_wide().collect();
        let (prefix, rest) = match absolute.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(_) => (r"\\?\", &wide[..]),
                // \\server\share\… is \\?\UNC\server\share\…
                Prefix::UNC(..) => (r"\\?\UNC", &wide[1..]),
                _ => return Ok(absolute),
            },
            _ => return Ok(absolute),
        };
        let mut long: Vec<u16> = prefix.encode_utf16().collect();
        long.extend_from_slice(rest);
        Ok(PathBuf::from(std::ffi::OsString::from_wide(&long)))
    }
    #[cfg(not(windows))]
    Ok(path.to_owned())
}
/// `path` absolute with its links resolved, as `fs::canonicalize` gives it,
/// but [`plain`] at any length: dunce keeps the `\\?\` prefix from 260
/// characters, and a long path would then not start with the root it lies in.
pub fn canonicalize(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    Ok(plain(&fs::canonicalize(path)?))
}
/// The project folder `root` as [`canonicalize`] gives it: one that is not
/// there is refused by its name.
pub fn project_folder(root: &Path) -> Result<PathBuf> {
    canonicalize(root).with_context(|| {
        format!(
            "the project root {} cannot be opened: --root names an existing folder",
            root.display()
        )
    })
}
/// The path of `path` below the folder `root`, both as [`canonicalize`] gives
/// them, when it lies there: either may have kept the prefix [`plain`] takes
/// off, for a name Windows reads otherwise without it.
pub fn below(path: &Path, root: &Path) -> Result<Option<PathBuf>> {
    if let Ok(below) = path.strip_prefix(root) {
        return Ok(Some(below.to_owned()));
    }
    let (path, root) = (verbatim(path)?, verbatim(root)?);
    Ok(path.strip_prefix(root).ok().map(Path::to_owned))
}
/// `path` without the `\\?\` prefix of a Windows path given as `\\?\C:\…` or
/// `\\?\UNC\server\share\…`, as a root is resolved by [`canonicalize`], so
/// that the two compare. A path with a name Windows reads otherwise without
/// the prefix (`CON`, `..`, a trailing dot or space) keeps it.
pub fn plain(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return path.to_owned();
        };
        let mut plain = match prefix.kind() {
            Prefix::VerbatimDisk(drive) => PathBuf::from(format!(r"{}:\", char::from(drive))),
            Prefix::VerbatimUNC(server, share) => {
                let mut plain = std::ffi::OsString::from(r"\\");
                plain.push(server);
                plain.push(r"\");
                plain.push(share);
                plain.push(r"\");
                PathBuf::from(plain)
            }
            _ => return path.to_owned(),
        };
        for component in components {
            match component {
                Component::RootDir => {}
                Component::Normal(name) if plain_name(name) => plain.push(name),
                _ => return path.to_owned(),
            }
        }
        plain
    }
    #[cfg(not(windows))]
    path.to_owned()
}
/// Whether Windows reads the file name `name` as it is without the `\\?\` prefix.
#[cfg(windows)]
fn plain_name(name: &std::ffi::OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    !name.is_empty()
        && !RESERVED_NAME.is_match(name)
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c))
}
/// Writes the new file `path`; one there is left as it is, and refused
/// unless it holds the same `bytes`.
pub fn immutable(path: &Path, bytes: &[u8]) -> Result<()> {
    if path.exists() {
        ensure!(
            fs::read(path).map_err(|error| unread(error, path))? == bytes,
            "{} exists with other content, and is not overwritten: name a new file",
            path.display()
        );
        return Ok(());
    }
    let (mut tmp, path) = beside(path)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}
/// Remove `directory`, then each parent, while it is empty, stopping below `boundary`.
/// Best effort: the caller's operation is already complete, so a directory that is
/// not empty or is held open elsewhere ends the walk instead of failing it.
pub fn remove_empty_directories(directory: &Path, boundary: &Path) {
    let mut current = Some(directory);
    while let Some(directory) = current.filter(|d| d.starts_with(boundary) && *d != boundary) {
        match fs::remove_dir(directory) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => break,
        }
        current = directory.parent();
    }
}
/// Moves the folder or file `from` to `to`, as `what` (the step it takes,
/// named in the error with both paths). Windows refuses to move a folder
/// while another program has a file in it open, as a virus scanner or file
/// sync does for a moment with files just written: the move is tried again
/// for a while before it fails (see [`patiently`]).
pub fn move_path(from: &Path, to: &Path, what: &str) -> Result<()> {
    let step = || format!("{what}: move {} to {}", from.display(), to.display());
    patiently(|| fs::rename(from, to)).map_err(|error| match to.exists() {
        true => anyhow::Error::new(error).context(step()),
        false => {
            held(&error, from, &step()).unwrap_or_else(|| anyhow::Error::new(error).context(step()))
        }
    })
}
/// Removes the folder `path` and all it holds, as `what`, tried again while
/// another program holds a file of it open, as [`move_path`] is.
pub fn remove_folder(path: &Path, what: &str) -> Result<()> {
    let step = || format!("{what}: remove {}", path.display());
    patiently(|| fs::remove_dir_all(path)).map_err(|error| {
        held(&error, path, &step()).unwrap_or_else(|| anyhow::Error::new(error).context(step()))
    })
}
/// Removes the file `path`, to do `what`, tried again while another program
/// holds it open, as [`move_path`] is.
pub fn remove_held_file(path: &Path, what: &str) -> Result<()> {
    patiently(|| fs::remove_file(path)).map_err(|error| in_use(error, path, what))
}
/// Refuses the file `path`, to do `what`, while another program holds it open
/// and lets nobody else read it: tried again first, as [`move_path`] is. A
/// file that is not there is held by nobody.
pub fn ensure_not_held(path: &Path, what: &str) -> Result<()> {
    patiently(|| fs::File::open(path).map(drop))
        .or_else(|error| match error.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(error),
        })
        .map_err(|error| in_use(error, path, what))
}
/// The refusal of `what` for `error` on the file `path`: of one another
/// program holds open, with the way out.
fn in_use(error: std::io::Error, path: &Path, what: &str) -> anyhow::Error {
    if let Some(refusal) = held(&error, path, what) {
        return refusal;
    }
    let what = if read_only(path) {
        format!(
            "{what}: {} is read-only; have the user clear its read-only attribute, then run the command again",
            path.display()
        )
    } else {
        format!("{what}: {}", path.display())
    };
    anyhow::Error::new(error).context(what)
}
/// Whether the file `path` is marked read-only, to which Windows denies access
/// in the words of one held open.
fn read_only(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().readonly())
}
/// The refusal of `what` for `error` where another program holds the file
/// `path`, or one in the folder `path`, open.
fn held(error: &std::io::Error, path: &Path, what: &str) -> Option<anyhow::Error> {
    if !held_open(error) || read_only(path) {
        return None;
    }
    let inside = if path.is_dir() { "a file in " } else { "" };
    let refusal = json!({"code":"file_in_use","message":format!(
        "{what}: another program has {inside}{} open and lets no other use it. Close that program, then run the command again ({error})",
        path.display()
    )});
    Some(Rejection(refusal).into())
}
/// Whether Windows failed a step with `error` as another program holds a file
/// open: access denied, sharing violation, a part of the file locked, or a
/// folder whose deleted file is still open.
fn held_open(error: &std::io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33 | 145))
}
/// How long [`patiently`] waits in all for a file another program holds open.
const HELD_OPEN_WAIT: std::time::Duration =
    std::time::Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// `step` done again, waiting longer each time, while it fails as Windows
/// fails a step on a file another program holds open ([`held_open`]), until
/// [`HELD_OPEN_WAIT`] has passed.
fn patiently<T>(mut step: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut wait = std::time::Duration::from_millis(20);
    let mut waited = std::time::Duration::ZERO;
    loop {
        match step() {
            Err(error) if held_open(&error) && waited < HELD_OPEN_WAIT => {
                std::thread::sleep(wait);
                waited += wait;
                wait = (wait * 2).min(std::time::Duration::from_millis(500));
            }
            result => return result,
        }
    }
}
/// A temporary directory inside ARP-managed storage. Dropping it also removes the
/// parents it leaves empty, up to `boundary`.
pub struct Stage {
    directory: Option<tempfile::TempDir>,
    boundary: PathBuf,
}
impl Stage {
    pub fn new_in(parent: &Path, boundary: &Path) -> Result<Self> {
        fs::create_dir_all(parent)?;
        Ok(Self {
            directory: Some(tempfile::tempdir_in(parent)?),
            boundary: boundary.to_owned(),
        })
    }
    pub fn path(&self) -> &Path {
        self.directory.as_ref().unwrap().path()
    }
    /// Keep the directory, for example as recovery data after a failed rollback.
    pub fn keep(mut self) -> PathBuf {
        self.directory.take().unwrap().keep()
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if let Some(directory) = self.directory.take() {
            let parent = directory.path().parent().map(Path::to_owned);
            drop(directory);
            if let Some(parent) = parent {
                remove_empty_directories(&parent, &self.boundary);
            }
        }
    }
}
pub fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
pub fn under(root: &Path, relative: &str) -> Result<PathBuf> {
    ensure!(
        !relative.is_empty() && !relative.contains('\\') && !relative.contains(':'),
        "invalid relative path: {relative}"
    );
    let mut path = root.to_path_buf();
    for component in Path::new(relative).components() {
        let Component::Normal(name) = component else {
            bail!("path must stay inside project: {relative}")
        };
        // Windows opens a device for these names and drops a trailing dot or
        // space, so the file reached would not be the one named.
        ensure!(
            name.to_str().is_some_and(|name| {
                !RESERVED_NAME.is_match(name) && !name.ends_with('.') && !name.ends_with(' ')
            }),
            "path names a Windows device or ends a name with a dot or space: {relative}"
        );
        path.push(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) => ensure!(!is_link(&meta), "links are not allowed: {}", path.display()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}
pub fn files(root: &Path) -> Result<BTreeMap<String, PathBuf>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, PathBuf>) -> Result<()> {
        if !dir.exists() {
            return Ok(());
        }
        for e in fs::read_dir(dir)? {
            let e = e?;
            let p = e.path();
            // Does not follow links. On Windows directory enumeration already
            // carries this metadata, avoiding an extra filesystem call per entry.
            let meta = e.metadata()?;
            ensure!(!is_link(&meta), "links are not allowed: {}", p.display());
            if meta.is_dir() {
                walk(base, &p, out)?
            } else if meta.is_file() {
                out.insert(
                    p.strip_prefix(base)?.to_string_lossy().replace('\\', "/"),
                    p,
                );
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out)?;
    Ok(out)
}
/// An ID that names no file, as that of a row or a column: the columns AUX,
/// CON, NUL and PRN of a sheet are columns like any other.
pub fn member_identifier(id: &str) -> Result<()> {
    static VALID: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9_-]*$").unwrap());
    ensure!(VALID.is_match(id), "invalid ID: {id}");
    Ok(())
}
/// An ID that may name a file, so no name Windows opens a device for.
pub fn identifier(id: &str) -> Result<()> {
    static RESERVED: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$").unwrap()
    });
    member_identifier(id)?;
    ensure!(
        !RESERVED.is_match(id),
        "reserved ID: {id} is the name of a Windows device; give another ID"
    );
    Ok(())
}

/// A document ID is the original's path below the sources directory, so that the
/// adopted records mirror the folders of the originals. Each segment must also be a
/// file name that Windows and Git can check out.
/// The names Windows takes for devices, whatever follows a dot, and with
/// spaces before it.
static RESERVED_NAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    regex::Regex::new(r"(?i)^(CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|(COM|LPT)[1-9¹²³]) *(\..*)?$")
        .unwrap()
});

pub fn document_id(id: &str) -> Result<()> {
    ensure!(!id.is_empty(), "empty document ID");
    for segment in id.split('/') {
        ensure!(
            !segment.is_empty() && segment != "." && segment != "..",
            "invalid document ID: {id}"
        );
        ensure!(
            !segment
                .chars()
                .any(|c| c.is_control() || "\\:*?\"<>|".contains(c)),
            "document ID contains a character Windows does not allow in file names: {id}"
        );
        // Windows drops a trailing dot or space, so the checkout would name another file.
        ensure!(
            !segment.ends_with('.') && !segment.ends_with(' '),
            "document ID segment ends with a dot or space: {id}"
        );
        ensure!(
            !RESERVED_NAME.is_match(segment),
            "document ID uses a reserved Windows device name: {id}"
        );
    }
    Ok(())
}

/// A failure whose diagnostics reach the agent as JSON, never as an escaped string.
/// The payload carries `code` and `diagnostics`; Display keeps the persisted evidence
/// format (compact JSON) so history and failure classification are unchanged.
#[derive(Debug)]
pub struct Rejection(pub Value);
impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0.to_string())
    }
}
impl std::error::Error for Rejection {}
pub fn rejection(error: &anyhow::Error) -> Option<&Value> {
    error
        .chain()
        .find_map(|e| e.downcast_ref::<Rejection>())
        .map(|r| &r.0)
}
/// `error` told after `told`: of a refusal in its message, which alone is
/// shown of it, a context of it being left out.
pub fn told_first(error: anyhow::Error, told: &str) -> anyhow::Error {
    let Some(mut payload) = rejection(&error).cloned() else {
        return error.context(told.to_owned());
    };
    payload["message"] = json!(match payload["message"].as_str() {
        Some(message) => format!("{told}: {message}"),
        None => told.to_owned(),
    });
    Rejection(payload).into()
}
/// The first character of `text` no XML file holds, and so no Office file,
/// with its place counted from 1: a control character other than a tab and a
/// line break, or U+FFFE or U+FFFF.
pub fn control_character(text: &str) -> Option<(char, usize)> {
    let refused = |c: char| {
        (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
    };
    let (at, found) = text.chars().enumerate().find(|&(_, c)| refused(c))?;
    Some((found, at + 1))
}
/// Refuses `text` when it has such a character, naming it and its place.
pub fn ensure_no_control(text: &str) -> Result<()> {
    if let Some((found, at)) = control_character(text) {
        bail!(
            "the text holds the control character U+{:04X} (character {at} of it), which an Office file cannot hold: leave it out",
            u32::from(found)
        );
    }
    Ok(())
}
/// Whether `text` shows nothing: it is empty, or holds white space and
/// characters without a shape alone, as a zero-width space. It names nobody
/// and gives no reason.
pub fn blank(text: &str) -> bool {
    static SHAPELESS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^[\s\p{Cc}\p{Cf}\p{Default_Ignorable_Code_Point}\u{2800}]*$").unwrap()
    });
    SHAPELESS.is_match(text)
}
/// What `error` says in words: of a refusal its message, without the rest of
/// its payload.
pub fn reason(error: &anyhow::Error) -> String {
    let message = rejection(error).and_then(|payload| payload["message"].as_str());
    message.map_or_else(|| format!("{error:#}"), str::to_owned)
}

/// A text that JSON values equal by `==` share and no unequal value has, so
/// that a set or map can look values up instead of comparing with each one.
/// Object keys are written sorted, and both zeros of a float as one.
pub fn value_key(value: &Value) -> String {
    fn write(value: &Value, key: &mut String) {
        match value {
            Value::Null => key.push('n'),
            Value::Bool(true) => key.push('t'),
            Value::Bool(false) => key.push('f'),
            Value::Number(number) => {
                if let Some(n) = number.as_u64() {
                    key.push_str(&format!("u{n};"));
                } else if let Some(n) = number.as_i64() {
                    key.push_str(&format!("i{n};"));
                } else {
                    // `-0.0 == 0.0`; any other floats are equal only when the same.
                    let n = number.as_f64().unwrap_or(f64::NAN);
                    let n = if n == 0.0 { 0.0 } else { n };
                    key.push_str(&format!("d{n:?};"));
                }
            }
            Value::String(text) => {
                key.push('s');
                key.push_str(&Value::String(text.clone()).to_string());
            }
            Value::Array(values) => {
                key.push('[');
                for value in values {
                    write(value, key);
                }
                key.push(']');
            }
            Value::Object(fields) => {
                let mut names: Vec<&String> = fields.keys().collect();
                names.sort_unstable();
                key.push('{');
                for name in names {
                    key.push_str(&Value::String(name.clone()).to_string());
                    write(&fields[name], key);
                }
                key.push('}');
            }
        }
    }
    let mut key = String::new();
    write(value, &mut key);
    key
}

/// Group `"<document>: {finding JSON}"` warnings so a finding repeated across
/// documents is shown once with its document list. Unparseable entries keep their text.
/// [`grouped_warnings`] as the commands that plan and track work tell them:
/// what each note says of its documents, without the text the format of an
/// original fixes, which begins the note of every original of the format. A
/// note that says nothing more is left out. The task a worker reads keeps
/// the whole note.
pub fn specific_warnings<'a>(warnings: impl IntoIterator<Item = &'a str>) -> Value {
    let formats = crate::document_source::input_formats();
    let mut groups = match grouped_warnings(warnings) {
        Value::Array(groups) => groups,
        _ => vec![],
    };
    groups.retain_mut(|group| {
        let Some(message) = group["message"].as_str() else {
            return true;
        };
        let base = formats
            .iter()
            .map(|format| crate::document_source::base_note(format))
            .find(|base| !base.is_empty() && message.starts_with(base));
        match base {
            Some(base) if message.len() == base.len() => false,
            Some(base) => {
                group["message"] = json!(message[base.len()..]);
                true
            }
            None => true,
        }
    });
    json!(groups)
}

pub fn grouped_warnings<'a>(warnings: impl IntoIterator<Item = &'a str>) -> Value {
    let mut groups: Vec<Value> = Vec::new();
    // The group of each finding by its fields other than `documents`, and the
    // documents each group lists, looked up rather than compared with every group.
    let mut by_finding: foldhash::HashMap<String, usize> = Default::default();
    let mut listed: Vec<foldhash::HashSet<&str>> = Vec::new();
    for warning in warnings {
        let parsed = warning.split_once(": ").and_then(|(document, rest)| {
            serde_json::from_str::<Value>(rest)
                .ok()
                .filter(Value::is_object)
                .map(|finding| (document, finding))
        });
        let Some((document, finding)) = parsed else {
            groups.push(json!({"message":warning}));
            listed.push(Default::default());
            continue;
        };
        // A group matches a finding with the same fields besides `documents`.
        let mut fields = finding.clone();
        fields.as_object_mut().unwrap().remove("documents");
        match by_finding.entry(value_key(&fields)) {
            std::collections::hash_map::Entry::Occupied(group) => {
                let index = *group.get();
                if listed[index].insert(document) {
                    groups[index]["documents"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(document));
                }
            }
            std::collections::hash_map::Entry::Vacant(group) => {
                group.insert(groups.len());
                let mut group = finding;
                group["documents"] = json!([document]);
                groups.push(group);
                listed.push(foldhash::HashSet::from_iter([document]));
            }
        }
    }
    json!(groups)
}

/// The program as built: its version, path, size and modification time, so
/// that what a build of other code saved in a cache is not reused.
pub fn program() -> Result<String> {
    let path = std::env::current_exe()?;
    let metadata = fs::metadata(&path)?;
    let modified = metadata
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    Ok(format!(
        "{}\n{}\n{}\n{modified}",
        env!("CARGO_PKG_VERSION"),
        path.display(),
        metadata.len()
    ))
}

/// The results of `work` on each of `items`, in their order, done on up to
/// four threads. A panic in `work` panics here.
pub fn in_order<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    in_order_with(items, || (), |(), item| work(item))
}

/// [`in_order`] with what each thread makes once with `state` and lends
/// `work` for each of its items, as a buffer the items are made in.
pub fn in_order_with<T: Sync, S, R: Send>(
    items: &[T],
    state: impl Fn() -> S + Sync,
    work: impl Fn(&mut S, &T) -> R + Sync,
) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
        .min(items.len());
    if workers < 2 {
        let mut state = state();
        return items.iter().map(|item| work(&mut state, item)).collect();
    }
    let (state, work) = (&state, &work);
    std::thread::scope(|scope| {
        let handles: Vec<_> = items
            .chunks(items.len().div_ceil(workers))
            .map(|chunk| {
                scope.spawn(move || {
                    let mut state = state();
                    chunk
                        .iter()
                        .map(|item| work(&mut state, item))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

/// The results of `work` on each of `items`, in their order, done on up to
/// four threads, each taking the next item once done with one: for items that
/// take unlike times, as documents do. Those `large` tells hold much memory
/// are worked on one at a time, beside others that do not. A panic in `work`
/// panics here.
pub fn in_turn<T: Sync, R: Send>(
    items: &[T],
    large: impl Fn(&T) -> bool + Sync,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let alone = std::sync::Mutex::new(());
    let take = || {
        let mut done = vec![];
        loop {
            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(item) = items.get(at) else {
                return done;
            };
            let _alone = large(item).then(|| {
                alone
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
            });
            done.push((at, work(item)));
        }
    };
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4)
        .min(items.len());
    let mut done = if workers < 2 {
        take()
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers).map(|_| scope.spawn(take)).collect();
            handles
                .into_iter()
                .flat_map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        })
    };
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

/// The threads [`shared_out`] has beside those that call it, of all the calls
/// of the process together: documents imported beside one another, each of
/// many sheets, would otherwise have four each.
static HELPERS: Helpers = Helpers(std::sync::atomic::AtomicUsize::new(0));

/// How many of the threads that help are at work.
struct Helpers(std::sync::atomic::AtomicUsize);

/// One of the threads of some [`Helpers`], free again once dropped.
struct Helper<'a>(&'a Helpers);

impl Helpers {
    /// The most at work at once.
    const MOST: usize = 3;

    /// One that is free, of `most`.
    fn free(&self, most: usize) -> Option<Helper<'_>> {
        use std::sync::atomic::Ordering::Relaxed;
        self.0
            .fetch_update(Relaxed, Relaxed, |working| {
                (working < most).then_some(working + 1)
            })
            .ok()
            // Made only when one is free: dropped, it counts as done.
            .map(|_| Helper(self))
    }
}

impl Drop for Helper<'_> {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The results of `work` on each of `items`, in their order, done on this
/// thread and on as many of the [`Helpers`] as are free: for the parts of one
/// document, as the sheets of a workbook. The largest by `size` is begun
/// first, so that it is not left for the end, when the others are done. A
/// panic in `work` panics here.
pub fn shared_out<T: Send, R: Send>(
    items: Vec<T>,
    size: impl Fn(&T) -> usize,
    work: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    // As large as that of the thread a command runs on, which else does it.
    const STACK: usize = 64 << 20;
    let most = std::thread::available_parallelism()
        .map_or(0, |all| all.get() - 1)
        .min(Helpers::MOST);
    let helpers: Vec<Helper<'_>> = (1..items.len()).map_while(|_| HELPERS.free(most)).collect();
    if helpers.is_empty() {
        return items.into_iter().map(work).collect();
    }
    let mut left: Vec<(usize, T)> = items.into_iter().enumerate().collect();
    // Taken from the end.
    left.sort_by_key(|(_, item)| size(item));
    let left = std::sync::Mutex::new(left);
    let take = || {
        let mut done = vec![];
        loop {
            let next = left
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop();
            let Some((at, item)) = next else {
                return done;
            };
            done.push((at, work(item)));
        }
    };
    let take = &take;
    let mut done = std::thread::scope(|scope| {
        // One that cannot be started leaves its items to the others.
        let started: Vec<_> = helpers
            .into_iter()
            .filter_map(|helper| {
                std::thread::Builder::new()
                    .stack_size(STACK)
                    .spawn_scoped(scope, move || {
                        let _helper = helper;
                        take()
                    })
                    .ok()
            })
            .collect();
        let mut done = take();
        for helper in started {
            done.extend(
                helper
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            );
        }
        done
    });
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

/// Removes the files in `directory` beyond the `kept` most recently written,
/// as a cache keeps its newest entries. Best effort: a file that cannot be
/// read or removed stays.
pub fn keep_newest(directory: &Path, kept: usize) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut saved: Vec<_> = entries
        .flatten()
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .collect();
    if saved.len() > kept {
        saved.sort();
        for (_, path) in &saved[..saved.len() - kept] {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_byte_order_mark_is_no_part_of_a_file_read() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [("a.json", "\u{feff}{\"a\":1}"), ("a.yml", "\u{feff}a: 1\n")] {
            let path = dir.path().join(name);
            fs::write(&path, text).unwrap();
            assert_eq!(read(&path, None).unwrap(), json!({"a":1}), "{name}");
        }
    }

    /// A file that cannot be used is refused by its name and by what is wrong
    /// with it, not in the words of the system or a parser alone.
    #[test]
    fn a_file_that_cannot_be_used_is_refused_by_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let place = |name: &str| dir.path().join(name);
        let refused = |result: Result<()>, told: &[&str]| {
            let found = format!("{:#}", result.unwrap_err());
            for told in told {
                assert!(found.contains(told), "{told}: {found}");
            }
        };
        let read = |name: &str| super::read(&place(name), None).map(|_| ());
        refused(read("none.json"), &["none.json: cannot be read"]);
        fs::create_dir(place("folder")).unwrap();
        refused(read("folder"), &["folder: a folder is there, not a file"]);
        fs::write(place("a.json"), "a: [1, 2]\n").unwrap();
        refused(
            read("a.json"),
            &[
                "a.json is read as JSON by its extension",
                "YAML goes in a .yml file",
            ],
        );
        fs::write(place("a.yml"), "a: [1, 2\n").unwrap();
        refused(read("a.yml"), &["a.yml is not valid YAML or JSON"]);
        fs::write(place("b.yml"), "a: 1\n").unwrap();
        refused(
            read_as::<Vec<u32>>(&place("b.yml")).map(|_| ()),
            &["b.yml: invalid type: map, expected a sequence"],
        );
        refused(
            immutable(&place("b.yml"), b"other"),
            &["b.yml exists with other content", "name a new file"],
        );
        refused(
            project_folder(&place("none")).map(|_| ()),
            &["the project root", "none cannot be opened"],
        );
    }

    /// A refused member is told as what to write instead: the value the
    /// contract fixes, the member it requires, or the members it does not take.
    #[test]
    fn a_refused_member_is_told_as_what_to_write() {
        let plan = |value: Value| validate("batch-plan", &value).unwrap_err().to_string();
        let found = plan(json!({"schema_version":1,"action":"record","documents":[]}));
        assert!(
            found.contains(r#"write exactly "1" (a JSON string), not 1"#),
            "{found}"
        );
        let found = plan(json!({"action":"record","documents":[]}));
        assert!(found.contains(r#"add "schema_version": "1""#), "{found}");
        let found = plan(json!({"schema_version":"1","action":"record","documents":[],"extra":1}));
        assert!(
            found.contains("remove extra; the contract does not take it"),
            "{found}"
        );
    }

    /// A file is hashed a part at a time as it is whole: a text with each
    /// CRLF as LF, whichever part a CR, an LF or a character falls in, and
    /// one that is not UTF-8 refused as reading it whole refuses it.
    #[test]
    fn a_file_hashed_a_part_at_a_time_is_hashed_as_it_is_whole() {
        let whole = |bytes: &[u8], text: bool| -> Result<String> {
            if !text {
                return Ok(hash(bytes));
            }
            let text = String::from_utf8(bytes.to_vec())?;
            Ok(hash(text.replace("\r\n", "\n").as_bytes()))
        };
        let texts: [&[u8]; 10] = [
            b"",
            b"a\r\nb\r\n",
            b"\r\r\n\r",
            b"\r",
            b"\n\r\n\n\r\r",
            "\u{3042}\r\n\u{3044}\u{1F600}x\r".as_bytes(),
            b"\xe3\x81",
            b"a\xff\r\n",
            b"\xe3\x81\x82\xe3",
            b"ok\r\n\xc3(",
        ];
        for bytes in texts {
            for text in [true, false] {
                let expected = whole(bytes, text).map_err(|e| e.to_string());
                assert_eq!(
                    hash_normalized(bytes, text).map_err(|e| e.to_string()),
                    expected
                );
                for part in 1..=5 {
                    assert_eq!(
                        hash_read(bytes, text, part).map_err(|e| e.to_string()),
                        expected,
                        "{bytes:?} {text} {part}"
                    );
                }
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("page.yml");
        let large: Vec<u8> = (0..HASH_PART * 2 + 7).map(|at| b"\r\na"[at % 3]).collect();
        fs::write(&path, &large).unwrap();
        assert_eq!(
            hash_file(&path, true).unwrap(),
            whole(&large, true).unwrap()
        );
    }

    /// The hash a file is written with is the one it is read back with,
    /// however the writes split its characters and CRLFs, and a text that is
    /// not UTF-8 is refused as reading it back refuses it.
    #[test]
    fn a_file_is_hashed_as_written_as_it_is_read_back() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("page.yml");
        // A unit of 5 bytes puts the ends of the parts hashed within a
        // character and between a CR and its LF.
        let large = "\u{3042}\r\n".repeat(HASH_PART * 2 / 5 + 3).into_bytes();
        let texts: [&[u8]; 5] = [b"", b"a\r\nb\r", &large, b"a\xff\r\n", b"\xe3\x81"];
        for bytes in texts {
            for text in [true, false] {
                for piece in [1, 4, 7, HASH_PART + 1] {
                    let written = replace_streamed_hashed(&path, text, |out| {
                        for part in bytes.chunks(piece) {
                            out.write_all(part)?;
                        }
                        Ok(())
                    });
                    match written {
                        Ok(hash) => {
                            assert_eq!(fs::read(&path).unwrap(), bytes);
                            assert_eq!(hash, hash_file(&path, text).unwrap(), "{text} {piece}");
                        }
                        // The file is not written.
                        Err(_) => assert!(
                            text && hash_normalized(bytes, text).is_err(),
                            "{text} {piece}"
                        ),
                    }
                }
            }
        }
    }

    #[test]
    fn paths_naming_windows_devices_or_ending_names_with_dots_are_refused() {
        let temp = tempfile::tempdir().unwrap();
        for relative in [
            "assets/CON",
            "nul.md",
            "archive/con.json",
            "a/COM1.txt/b",
            "assets/name.",
            "assets/name /b",
        ] {
            assert!(under(temp.path(), relative).is_err(), "{relative}");
        }
        for relative in ["assets/console.png", "nullable.md", "com10.txt", "a.b/c"] {
            assert!(under(temp.path(), relative).is_ok(), "{relative}");
        }
    }

    #[test]
    fn an_array_hashed_an_item_at_a_time_is_hashed_as_it_is_whole() {
        for items in [
            json!([]),
            json!([1]),
            json!([{"a":[1, {"b":[]}],"c":"x"}, [], "y", null, {"d":{}}]),
        ] {
            let mut digest = ArrayDigest::new();
            for item in items.as_array().unwrap() {
                digest.push(item);
            }
            assert_eq!(digest.finish(), hash_encoded(&items), "{items}");
        }
    }

    #[test]
    fn a_part_of_a_schema_checks_an_item_at_its_place() {
        let item = "/properties/sheets/additionalProperties/properties/element_metadata/items";
        validate_part(
            "document-layout",
            item,
            "/x",
            &json!({"type":"text","id":"cell_r1_A"}),
        )
        .unwrap();
        let error = validate_part("document-layout", item, "/x/0", &json!({"type":"table"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("at /x/0"), "{error}");
        assert!(validate_part("document-layout", "/no/such/part", "/x", &json!(1)).is_err());
    }

    #[test]
    fn an_encoding_is_compared_as_it_is_made() {
        let value = json!({"a":[{"b":1,"c":"x"},{"b":2,"c":"y\r\nz"}],"d":{"e":[]}});
        let lazy = || Lazy::Borrowed(&value);
        let encoded = encoded_lazy_lines(lazy(), &["a"]).unwrap();
        assert!(is_encoded_lazy_lines(lazy(), &["a"], &encoded).unwrap());
        // As text.replace("\r\n", "\n") compared it: line breaks written as
        // CRLF read as LF, and a CR the encoding escapes stays apart.
        let crlf = String::from_utf8(encoded.clone())
            .unwrap()
            .replace('\n', "\r\n");
        assert!(is_encoded_lazy_lines(lazy(), &["a"], crlf.as_bytes()).unwrap());
        for other in [
            &encoded[..encoded.len() - 1],
            &[encoded.as_slice(), b" "].concat(),
        ] {
            assert!(!is_encoded_lazy_lines(lazy(), &["a"], other).unwrap());
        }
        let mut changed = encoded.clone();
        changed[3] = b'#';
        assert!(!is_encoded_lazy_lines(lazy(), &["a"], &changed).unwrap());
        assert!(!is_encoded_lazy_lines(lazy(), &[], &encoded).unwrap());
    }

    #[test]
    fn files_are_replaced_in_folders_of_any_length() {
        let temp = tempfile::tempdir().unwrap();
        let root = canonicalize(temp.path()).unwrap();
        // Beyond the 260 characters Windows takes by default.
        let folder = root.join("a".repeat(150)).join("b".repeat(150));
        let file = folder.join("c.json");
        replace(&file, b"1").unwrap();
        replace(&file, b"2").unwrap();
        immutable(&folder.join("d.json"), b"3").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"2");
        assert_eq!(fs::read(folder.join("d.json")).unwrap(), b"3");
        // A long path resolves in the form of its root.
        assert_eq!(canonicalize(&file).unwrap(), file);
        assert!(canonicalize(&file).unwrap().starts_with(&root));
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_take_and_lose_the_long_path_prefix() {
        let path = |text: &str| PathBuf::from(text);
        assert_eq!(verbatim(&path(r"C:\a\..\b")).unwrap(), path(r"\\?\C:\b"));
        assert_eq!(
            verbatim(&path(r"\\server\share\a")).unwrap(),
            path(r"\\?\UNC\server\share\a")
        );
        assert_eq!(verbatim(&path(r"\\?\C:\a")).unwrap(), path(r"\\?\C:\a"));
        assert_eq!(plain(&path(r"\\?\C:\a\b")), path(r"C:\a\b"));
        assert_eq!(
            plain(&path(r"\\?\UNC\server\share\a")),
            path(r"\\server\share\a")
        );
        assert_eq!(plain(&path(r"C:\a")), path(r"C:\a"));
        for kept in [
            r"\\?\C:\CON",
            r"\\?\C:\con.txt",
            r"\\?\C:\COM¹.txt",
            r"\\?\C:\a.",
            r"\\?\C:\a ",
            r"\\?\C:\a\..\b",
        ] {
            assert_eq!(plain(&path(kept)), path(kept), "{kept}");
        }
    }

    #[test]
    fn written_files_hold_the_serialized_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let big: Vec<_> = (0..20_000)
            .map(|i| json!({"id":format!("c-{i}"),"value":i as f64 / 3.0,"text":"在庫 引当"}))
            .collect();
        for value in [
            json!(null),
            json!({}),
            json!({"a":[1, 2.5, 1e20, -0.00001],"b":{},"c":[],"d":"x: #y","e":"010"}),
            json!({"elements":big}),
        ] {
            for name in ["out.json", "out.yml"] {
                let path = dir.path().join(name);
                write(&path, &value).unwrap();
                assert_eq!(fs::read(&path).unwrap(), serialized(&path, &value).unwrap());
            }
        }
    }

    #[test]
    fn lazy_values_write_as_the_values_they_stand_for() {
        let dir = tempfile::tempdir().unwrap();
        let fields = json!({"z":{"a":[1, 2.5, 1e20]},"b":{},"c":[],"d":"x: #y","e":"010"});
        let items = |values: Vec<Value>| {
            Lazy::Items(Box::new(values.into_iter().map(|v| Ok(Lazy::Value(v)))))
        };
        let lazy = || {
            let mut members = Lazy::members(&fields, &["e"]);
            members.push((
                "rows",
                items(vec![json!({"cells":[]}), json!([1, {"k":null}])]),
            ));
            members.push(("empty", items(vec![])));
            members.push((
                "nested",
                Lazy::Object(vec![("inner", items(vec![json!("v")]))]),
            ));
            members.push(("none", Lazy::Object(vec![])));
            Lazy::Object(members)
        };
        let value = lazy().into_value().unwrap();
        assert_eq!(value["rows"][1][1]["k"], Value::Null);
        assert!(value.get("e").is_none());
        for name in ["out.json", "out.yml"] {
            let path = dir.path().join(name);
            write_lazy(&path, lazy()).unwrap();
            assert_eq!(fs::read(&path).unwrap(), serialized(&path, &value).unwrap());
        }
    }

    #[test]
    fn streamed_hashes_equal_hashes_of_the_encoding() {
        let big: Vec<_> = (0..20_000)
            .map(|i| {
                json!({"id":format!("c-{i}"),"value":i as f64 / 3.0,"text":"在庫
引当"})
            })
            .collect();
        for value in [
            json!(null),
            json!({}),
            json!([]),
            json!({"review":{"status":"pending"}}),
            json!({"a":[1, 2.5, 1e20, -0.00001],"b":{},"c":[],"review":1,"d":"x"}),
            json!({"elements":big,"review":{"status":"accepted"}}),
        ] {
            assert_eq!(hash_encoded(&value), hash(&encoded(&value)));
            let mut without = value.clone();
            if let Some(map) = without.as_object_mut() {
                map.remove("review");
            }
            assert_eq!(
                hash_encoded_without(&value, "review"),
                hash(&encoded(&without))
            );
        }
        for items in [
            vec![],
            vec![json!({})],
            vec![json!({"a":[1]}), json!("x"), json!([])],
        ] {
            let lazy = |items: Vec<Value>| {
                Lazy::Items(Box::new(
                    items.into_iter().map(|item| Ok(Lazy::Value(item))),
                ))
            };
            assert_eq!(
                hash_encoded_lazy(lazy(items.clone())).unwrap(),
                hash(&encoded(&Value::Array(items.clone())))
            );
            // Members in any order, an empty object and a nested lazy array.
            let object = Lazy::Object(vec![
                ("z", lazy(items.clone())),
                ("a", Lazy::Value(json!(1))),
                ("m", Lazy::Object(vec![])),
            ]);
            assert_eq!(
                hash_encoded_lazy(object).unwrap(),
                hash(&encoded(&json!({"z":items,"a":1,"m":{}})))
            );
        }
    }

    #[test]
    fn rejection_payload_is_recoverable_through_context_and_displays_compact_json() {
        let payload = json!({"code":"reply_validation_failed","diagnostics":[{"path":"/items/0"}]});
        let error = anyhow::Error::new(Rejection(payload.clone())).context("submit failed");
        assert_eq!(rejection(&error), Some(&payload));
        assert_eq!(
            format!("{:#}", error),
            format!("submit failed: {}", payload)
        );
        assert!(rejection(&anyhow::anyhow!("plain")).is_none());
    }

    #[test]
    fn warnings_group_identical_findings_and_keep_unparseable_text() {
        let r001 = r#"{"code":"R001","level":"warning","message":"未抽出"}"#;
        let grouped = grouped_warnings([
            &format!("a: {r001}"),
            &format!("b: {r001}"),
            &format!("a: {r001}"),
            "a: {\"code\":\"R002\",\"level\":\"warning\",\"message\":\"別\"}",
            "free text warning",
            "c: not json",
        ]);
        assert_eq!(
            grouped,
            json!([
                {"code":"R001","level":"warning","message":"未抽出","documents":["a","b"]},
                {"code":"R002","level":"warning","message":"別","documents":["a"]},
                {"message":"free text warning"},
                {"message":"c: not json"}
            ])
        );
        assert_eq!(grouped_warnings([]), json!([]));
    }

    #[test]
    fn value_keys_are_shared_exactly_by_equal_values() {
        let values = [
            json!(null),
            json!(true),
            json!(false),
            json!(0),
            json!(0.0),
            json!(-0.0),
            json!(-1),
            json!(1),
            json!(1.0),
            json!(u64::MAX),
            json!(""),
            json!("0"),
            json!("u0;"),
            json!([]),
            json!([[]]),
            json!(["a", "b"]),
            json!(["ab"]),
            json!({}),
            json!({"a":1,"b":[2]}),
            json!({"b":[2],"a":1}),
            json!({"a":"1"}),
            json!({"ab":null}),
            json!({"a":{"b":null}}),
        ];
        for a in &values {
            for b in &values {
                assert_eq!(a == b, value_key(a) == value_key(b), "{a} {b}");
            }
        }
    }

    #[test]
    fn grouped_warnings_match_comparing_each_group() {
        // The grouping as it was made before findings were looked up by their
        // fields: each finding compared with every group. Kept as the reference.
        fn scanned(warnings: &[&str]) -> Value {
            let mut groups: Vec<Value> = Vec::new();
            for warning in warnings {
                let parsed = warning.split_once(": ").and_then(|(document, rest)| {
                    serde_json::from_str::<Value>(rest)
                        .ok()
                        .filter(Value::is_object)
                        .map(|finding| (document, finding))
                });
                let Some((document, finding)) = parsed else {
                    groups.push(json!({"message":warning}));
                    continue;
                };
                let existing = groups.iter_mut().find(|g| {
                    g["documents"].is_array()
                        && g.as_object().unwrap().iter().all(|(k, v)| {
                            k == "documents" || finding.get(k).is_some_and(|other| other == v)
                        })
                        && finding
                            .as_object()
                            .unwrap()
                            .keys()
                            .all(|k| g.get(k).is_some())
                });
                match existing {
                    Some(group) => {
                        let documents = group["documents"].as_array_mut().unwrap();
                        if !documents.iter().any(|d| d == document) {
                            documents.push(json!(document));
                        }
                    }
                    None => {
                        let mut group = finding;
                        group["documents"] = json!([document]);
                        groups.push(group);
                    }
                }
            }
            json!(groups)
        }
        let findings = [
            r#"{"code":"R1","level":"warning"}"#,
            r#"{"level":"warning","code":"R1"}"#,
            r#"{"code":"R1"}"#,
            r#"{"code":"R1","level":"warning","documents":["x"]}"#,
            r#"{"code":"R1","level":"warning","documents":"y"}"#,
            r#"{"code":"R2","value":0.0}"#,
            r#"{"code":"R2","value":-0.0}"#,
            r#"{"code":"R2","value":0}"#,
            r#"{"message":"m"}"#,
            r#"["not","an","object"]"#,
            "not json",
        ];
        let mut warnings = Vec::new();
        for (i, finding) in findings.iter().enumerate() {
            for document in ["a", "b", "a: c"] {
                warnings.push(format!("{document}: {finding}"));
                if i % 3 == 0 {
                    warnings.push(format!(
                        "{document}: {}",
                        findings[(i * 7 + 3) % findings.len()]
                    ));
                }
            }
        }
        warnings.push("plain".into());
        let warnings: Vec<&str> = warnings.iter().map(String::as_str).collect();
        for start in 0..warnings.len() {
            let rotated: Vec<&str> = warnings[start..]
                .iter()
                .chain(&warnings[..start])
                .copied()
                .collect();
            assert_eq!(grouped_warnings(rotated.iter().copied()), scanned(&rotated));
        }
    }

    #[test]
    fn empty_directories_are_removed_up_to_the_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let boundary = temp.path().join(".arp");
        let kept = boundary.join("changes/kept");
        let emptied = boundary.join("changes/doc/proposal");
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("proposal.json"), "{}").unwrap();
        fs::create_dir_all(&emptied).unwrap();

        remove_empty_directories(&emptied, &boundary);
        assert!(!boundary.join("changes/doc").exists());
        assert!(kept.exists());

        fs::remove_dir_all(&kept).unwrap();
        remove_empty_directories(&kept, &boundary);
        assert!(!boundary.join("changes").exists());
        assert!(boundary.exists());

        let outside = temp.path().join("sources");
        fs::create_dir(&outside).unwrap();
        remove_empty_directories(&outside, &boundary);
        assert!(outside.exists());
    }

    #[test]
    fn stage_removes_the_parents_it_leaves_empty_unless_kept() {
        let temp = tempfile::tempdir().unwrap();
        let boundary = temp.path().join(".arp");
        let parent = boundary.join("cache/export");
        let stage = Stage::new_in(&parent, &boundary).unwrap();
        fs::write(stage.path().join("result.xlsx"), "x").unwrap();
        drop(stage);
        assert!(!boundary.join("cache").exists());
        assert!(boundary.exists());

        let kept = Stage::new_in(&parent, &boundary).unwrap().keep();
        assert!(kept.exists());
        fs::remove_dir(&kept).unwrap();
    }

    /// A folder whose file another program reads for a moment, as a virus
    /// scanner reads a file just written, is moved once the file is let go;
    /// a step that fails names itself and its paths.
    #[test]
    fn folders_are_moved_once_another_program_lets_their_files_go() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("ready");
        fs::create_dir(&from).unwrap();
        fs::write(from.join("image.png"), "x").unwrap();
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            // Shared for reading only, as a scanner opens a file: Windows
            // refuses to move the folder holding it while it is open.
            let file = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(from.join("image.png"))
                .unwrap();
            // Access denied (os error 5), as the move of a proposal just
            // written failed on a computer whose scanner read it.
            let blocked = fs::rename(&from, temp.path().join("tried"));
            assert_eq!(blocked.unwrap_err().raw_os_error(), Some(5));
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                drop(file);
            })
        };
        let to = temp.path().join("document");
        move_path(&from, &to, "put the proposal in place").unwrap();
        #[cfg(windows)]
        held.join().unwrap();
        assert!(to.join("image.png").is_file());

        let error = move_path(&from, &to, "put the proposal in place").unwrap_err();
        let message = format!("{error:#}");
        assert!(
            message.starts_with("put the proposal in place: move ")
                && message.contains(&from.display().to_string())
                && message.contains(&to.display().to_string()),
            "{message}"
        );
        remove_folder(&to, "discard the proposal").unwrap();
        assert!(!to.exists());
    }

    /// A file held for a moment is written once it is let go, and one held on
    /// is refused as the file in use, as the folder it is moved in is.
    #[cfg(windows)]
    #[test]
    fn a_file_held_open_is_waited_for_and_then_told_as_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("a");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("book.xlsx");
        fs::write(&path, "x").unwrap();
        let hold = || {
            let mut options = fs::OpenOptions::new();
            options.read(true).share_mode(1).open(&path).unwrap()
        };
        let held = hold();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(held);
        });
        replace(&path, b"written").unwrap();
        release.join().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"written");
        let _held = hold();
        let other = temp.path().join("other.xlsx");
        fs::write(&other, "x").unwrap();
        let to = temp.path().join("b");
        for refused in [
            replace(&path, b"again"),
            move_path(&folder, &to, "move the document"),
            // Held so that nobody else reads it.
            {
                let mut options = fs::OpenOptions::new();
                let alone = options.read(true).share_mode(0).open(&other).unwrap();
                let refused = hash_file(&other, false).map(drop);
                for read in [
                    read_original(&other).map(drop),
                    copy_original(&other, &temp.path().join("copy.xlsx")),
                    crate::document_source::Source::open(&other).map(drop),
                ] {
                    let error = read.unwrap_err();
                    assert_eq!(rejection(&error).unwrap()["code"], "file_in_use");
                    assert!(reason(&error).contains("other.xlsx"), "{error}");
                }
                drop(alone);
                refused
            },
            // Held open to all, its content locked.
            {
                let locked = fs::File::open(&other).unwrap();
                locked.lock().unwrap();
                assert!(read_original(&other).is_err());
                hash_file(&other, false).map(drop)
            },
            remove_folder(&folder, "discard the proposal"),
        ] {
            let error = refused.unwrap_err();
            let refusal = rejection(&error).unwrap();
            assert_eq!(refusal["code"], "file_in_use", "{refusal}");
            let message = refusal["message"].as_str().unwrap();
            assert!(message.contains("Close that program"), "{message}");
        }
        assert_eq!(fs::read(&path).unwrap(), b"written");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        // One not read for another reason is named too.
        let gone = read_original(&folder.join("gone.xlsx")).unwrap_err();
        assert!(format!("{gone:#}").contains("gone.xlsx"), "{gone:#}");
    }

    #[test]
    fn yaml_written_by_arp_reads_back_beyond_parser_default_budgets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.yml");
        let value = json!({"cells":(0..=1_000_000).collect::<Vec<_>>(),"text":"x".repeat(65 * 1024 * 1024)});
        write(&path, &value).unwrap();
        assert!(read(&path, None).unwrap() == value);
    }

    #[test]
    fn a_file_that_does_not_parse_is_named() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [("a.yml", "a: 1\na: 2\n"), ("a.json", "{\"a\":1,\"a\":2}")] {
            let path = dir.path().join(name);
            fs::write(&path, text).unwrap();
            let error = format!("{:#}", read(&path, None).unwrap_err());
            assert!(
                error.starts_with(&format!("{} is ", path.display()))
                    && error.contains("duplicate key"),
                "{error}"
            );
        }
    }

    #[test]
    fn yaml_rejects_anchors_and_aliases() {
        assert!(parse("a: &x 1\nb: *x\n", false).is_err());
    }

    #[test]
    fn yaml_rejects_tags_merge_keys_and_deep_nesting() {
        for text in [
            "a: !!binary aGk=\n",
            "a: !!str 1\n",
            "<<: {a: 1}\n",
            "a: 1\n---\nb: 2\n",
        ] {
            assert!(parse(text, false).is_err(), "{text:?}");
        }
        assert_eq!(parse("'<<': 1\n", false).unwrap(), json!({"<<":1}));
        let nested = |depth: usize| format!("{}1{}\n", "[".repeat(depth), "]".repeat(depth));
        assert!(parse(&nested(64), false).is_ok());
        assert!(parse(&nested(65), false).is_err());
    }

    #[test]
    fn hand_typed_yaml_numbers_follow_yaml_1_2() {
        assert_eq!(
            parse(
                "a: 0x1F\nb: -1_000\nc: 1e3\nd: '1e3'\ne: 1.2.3\nf: inf\ng: TRUE\nh: 18446744073709551616\n",
                false
            )
            .unwrap(),
            json!({"a":31,"b":-1000,"c":1000.0,"d":"1e3","e":"1.2.3","f":"inf","g":true,"h":18446744073709551616.0})
        );
        assert!(parse("a: .inf\n", false).is_err());
    }

    #[test]
    fn hand_typed_yaml_keeps_decimal_numbers_and_yaml_1_2_booleans() {
        assert_eq!(
            parse("a: 010\nb: yes\nN: x\nc: true\nd: 12\n", false).unwrap(),
            json!({"a":10.0,"b":"yes","N":"x","c":true,"d":12})
        );
    }

    #[test]
    fn hand_typed_yaml_refuses_values_that_differ_from_their_text() {
        for text in [
            "A: Issue #12 対応\n",
            "A: 1 # note\n",
            "A: 行1\n  行2\n",
            "A:\n",
            "A: ~\n",
            "A: NULL\n",
            "A: Null\n",
        ] {
            assert!(parse(text, false).is_err(), "{text:?}");
        }
        assert_eq!(
            parse(
                "# header\nA: null\nB: \"Issue #12\"\nC: 'NULL'\nD: |-\n  行1\n  行2\n",
                false
            )
            .unwrap(),
            json!({"A":null,"B":"Issue #12","C":"NULL","D":"行1\n行2"})
        );
    }

    #[test]
    fn yaml_written_by_arp_passes_the_hand_edit_checks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("values.yml");
        let value = json!({"null":null,"empty":"","tilde":"~","upper":"NULL","hash":"a #b",
            "lines":"a\nb ","long":"x ".repeat(80),"octal":"010","bool":"yes","N":"N","n":1.5,
            "ideographic":"\u{3000}1","trailing":"1\u{3000}","nbsp":"\u{a0}1","em":"1\u{2003}",
            "spaced_bool":"\u{3000}true","spaced_null":"null\u{3000}"});
        write(&path, &value).unwrap();
        assert_eq!(read(&path, None).unwrap(), value);
    }

    #[test]
    fn hand_typed_yaml_keeps_unicode_spaces_around_numbers_as_text() {
        assert_eq!(
            parse("a: \u{3000}1\nb: 2\u{a0}\nc: true\u{3000}\n", false).unwrap(),
            json!({"a":"\u{3000}1","b":"2\u{a0}","c":"true\u{3000}"})
        );
    }

    #[test]
    fn splice_applies_edits_in_order_and_rejects_overlaps() {
        let edits = vec![
            (6..11, "there".to_owned()),
            (0..0, "[".to_owned()),
            (5..5, ",".to_owned()),
            (11..11, "]".to_owned()),
            (0..0, "<".to_owned()),
        ];
        assert_eq!(
            splice("hello world", edits, "test").unwrap(),
            "[<hello, there]"
        );
        let overlapping = vec![(0..3, String::new()), (2..4, String::new())];
        assert!(splice("abcd", overlapping, "test").is_err());
    }

    /// Renders each nested value to its own string, as the canonical form was defined.
    fn nested_render(v: &Value, depth: usize) -> String {
        let indent = "  ".repeat(depth + 1);
        match v {
            Value::Object(map) if !map.is_empty() => format!(
                "{{\n{}\n{}}}",
                map.iter()
                    .map(|(k, v)| format!(
                        "{indent}{}: {}",
                        serde_json::to_string(k).unwrap(),
                        nested_render(v, depth + 1)
                    ))
                    .collect::<Vec<_>>()
                    .join(",\n"),
                "  ".repeat(depth)
            ),
            Value::Array(items) if !items.is_empty() => format!(
                "[\n{}\n{}]",
                items
                    .iter()
                    .map(|v| format!("{indent}{}", nested_render(v, depth + 1)))
                    .collect::<Vec<_>>()
                    .join(",\n"),
                "  ".repeat(depth)
            ),
            Value::Number(n) if n.is_f64() => {
                let f = n.as_f64().unwrap();
                if f != 0.0 && (f.abs() >= 1e16 || f.abs() < 1e-4) {
                    let repr = format!("{f:e}");
                    let (mantissa, exponent) = repr.split_once('e').unwrap();
                    let exp: i32 = exponent.parse().unwrap();
                    format!("{mantissa}e{exp:+03}")
                } else {
                    let s = f.to_string();
                    if s.contains('.') { s } else { format!("{s}.0") }
                }
            }
            _ => serde_json::to_string(v).unwrap(),
        }
    }

    #[test]
    fn encoded_matches_the_nested_canonical_form() {
        let value = json!({
            "empty": {"object": {}, "array": []},
            "numbers": [0, -3, 1.5, 2.0, 1e-7, 3.2e20, -0.0001, 12345678901234567890u64],
            "text": ["", "語\n\"quoted\"", "\u{1f600}", null, true],
            "nested": [[{"a": [1, {"b": []}]}], {"c": {"d": {"e": [null]}}}],
        });
        for sample in [
            value.clone(),
            json!([]),
            json!({}),
            json!(1.0),
            json!("x"),
            json!([value]),
        ] {
            assert_eq!(
                String::from_utf8(encoded(&sample)).unwrap(),
                format!("{}\n", nested_render(&sample, 0))
            );
        }
    }

    #[test]
    fn items_done_in_turn_keep_their_order_and_large_ones_are_done_alone() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let large = AtomicUsize::new(0);
        let items: Vec<u64> = (0..40).collect();
        let done = in_turn(
            &items,
            |item| item % 3 == 0,
            |item| {
                if item % 3 == 0 {
                    assert_eq!(large.fetch_add(1, Ordering::SeqCst), 0);
                }
                // Later items end before earlier ones.
                std::thread::sleep(std::time::Duration::from_millis(4 - item % 4));
                if item % 3 == 0 {
                    large.fetch_sub(1, Ordering::SeqCst);
                }
                item * 2
            },
        );
        assert_eq!(done, items.iter().map(|item| item * 2).collect::<Vec<_>>());
        assert!(in_turn(&[0u8; 0], |_| true, |_| ()).is_empty());
    }

    #[test]
    fn helpers_are_so_many_and_free_again_once_dropped() {
        let helpers = Helpers(std::sync::atomic::AtomicUsize::new(0));
        for _ in 0..3 {
            let working: Vec<_> = (0..9).map_while(|_| helpers.free(3)).collect();
            assert_eq!(working.len(), 3);
            assert!(helpers.free(3).is_none());
            drop(working);
        }
        assert!(helpers.free(0).is_none());
    }

    #[test]
    fn items_shared_out_keep_their_order_and_have_so_many_helpers_in_all() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (working, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let work = |item: u64| {
            most.fetch_max(working.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(item % 4));
            working.fetch_sub(1, Ordering::SeqCst);
            item * 2
        };
        let items: Vec<u64> = (0..40).collect();
        let doubled: Vec<u64> = items.iter().map(|item| item * 2).collect();
        // Two calls beside each other: each works on its own thread too.
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    let done = shared_out(items.clone(), |item| *item as usize, work);
                    assert_eq!(done, doubled);
                });
            }
        });
        assert!(most.load(Ordering::SeqCst) <= Helpers::MOST + 2);
        assert!(shared_out(vec![0u8; 0], |_| 0, |_| ()).is_empty());
    }

    #[test]
    fn a_panic_on_an_item_shared_out_panics_and_frees_its_helper() {
        for _ in 0..=Helpers::MOST {
            let panic = std::panic::catch_unwind(|| {
                shared_out(
                    (0..8).collect(),
                    |_| 0,
                    |item: u8| {
                        assert!(item != 5, "item five");
                    },
                )
            });
            let told = panic.unwrap_err();
            assert_eq!(told.downcast_ref::<&str>(), Some(&"item five"));
        }
        assert_eq!(
            shared_out(vec![1, 2], |_| 0, |item: u8| item + 1),
            vec![2, 3]
        );
    }

    #[test]
    fn encoded_lines_keeps_each_item_of_the_named_member_on_one_line() {
        let value = json!({
            "sheets": [{
                "cells": [
                    {"address": "A1", "value": 1.0, "runs": [{"text": "a"}, {"text": "b"}]},
                    {"address": "B1", "value": "語\n\"x\"", "style": {}, "tags": []},
                ],
                "merges": ["A1:B1"],
            }],
            "cells": [],
        });
        let text = String::from_utf8(encoded_lines(&value, &["cells"])).unwrap();
        let expected = r#"{
  "cells": [],
  "sheets": [
    {
      "cells": [
        {"address": "A1", "runs": [{"text": "a"}, {"text": "b"}], "value": 1.0},
        {"address": "B1", "style": {}, "tags": [], "value": "語\n\"x\""}
      ],
      "merges": [
        "A1:B1"
      ]
    }
  ]
}
"#;
        assert_eq!(text, expected);
        assert_eq!(parse(&text, true).unwrap(), value);
        assert_eq!(
            hash_encoded_lines(&value, &["cells"]),
            hash(text.as_bytes())
        );
        assert_eq!(encoded_lines(&value, &[]), encoded(&value));
    }
}
