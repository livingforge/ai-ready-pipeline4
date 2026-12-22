//! Passages near a query in meaning: the Ruri v3 30m model gives a text a
//! vector, and texts that say alike have vectors that point alike. The
//! model is two files kept beside the executable (`third-party/ruri-v3-30m`
//! in the source); where they are missing there are no such passages.
//!
//! It is run here, by code of this program alone (`tract`): no library is
//! loaded to run it, and nothing is reported to anyone.
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use tract_onnx::prelude::{
    Datum, Framework, InferenceFact, InferenceModelExt, IntoRunnable, Tensor, ToDim,
    TypedRunnableModel, tvec,
};

/// The folder of the model beside the executable.
const FOLDER: &str = "search-model";
/// The files in it.
const MODEL: &str = "ruri-v3-30m.onnx";
const TOKENIZER: &str = "tokenizer.json";
/// What the model was taught to find before a query and before a text to be
/// found.
const QUERY: &str = "検索クエリ: ";
const PASSAGE: &str = "検索文書: ";
/// The values of a vector.
pub const WIDTH: usize = 256;
/// The most tokens of a text the model is shown: the time it takes grows
/// with their square, and the start of a passage tells what it is about.
const LONGEST: usize = 512;
/// What a piece no text can be split into scores below the least piece.
const UNKNOWN: f64 = 10.0;
/// How the tensors of the file name their kinds: floats, and half floats.
const FLOAT: i32 = 1;
const HALF: i32 = 10;

/// Where the model is kept: the folder `ARP4_SEARCH_MODEL_DIR` names, else
/// the folder `search-model` beside the executable.
fn folder() -> Result<PathBuf> {
    if let Some(named) = std::env::var_os("ARP4_SEARCH_MODEL_DIR") {
        return Ok(PathBuf::from(named));
    }
    let executable = std::env::current_exe().context("the executable's path")?;
    Ok(executable
        .parent()
        .context("the executable's folder")?
        .join(FOLDER))
}

/// The model at hand, by its name and the sizes of its files; nothing where
/// a file is missing. An index holds the vectors of one model: it is made
/// anew when this changes.
pub fn identity() -> String {
    let size = |name: &str| {
        let file = folder().ok()?.join(name);
        Some(std::fs::metadata(file).ok().filter(|m| m.is_file())?.len())
    };
    match (size(MODEL), size(TOKENIZER)) {
        (Some(model), Some(tokenizer)) => format!("{MODEL}:{model}:{tokenizer}"),
        _ => String::new(),
    }
}

/// The text of a passage with what stands over it: the name of its file,
/// its sheet and headings, and the values heading its row. A value read
/// alone ("3 か月") says little; with these it says what the passage is
/// about. The headings of a table's columns are left out: written before
/// every value of every row they were a quarter of all the tokens, and the
/// passages found were no nearer for them.
pub fn passage_text(passage: &Value) -> String {
    let document = passage["document_id"].as_str().unwrap_or_default();
    let title = passage["title"].as_str().unwrap_or_default();
    let name = document.rsplit('/').next().unwrap_or_default();
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let rest = title
        .strip_prefix(document)
        .unwrap_or(title)
        .trim_matches([' ', '/']);
    let mut lines = vec![
        [stem, rest]
            .into_iter()
            .filter(|part| !part.is_empty() && *part != "document")
            .collect::<Vec<_>>()
            .join(" / "),
    ];
    let headed = |headers: &Value, text: &str| match headers
        .as_array()
        .and_then(|headers| headers.last())
        .and_then(Value::as_str)
    {
        Some(heading) => format!("{heading}: {text}"),
        None => text.to_owned(),
    };
    for outer in passage["row_context"].as_array().into_iter().flatten() {
        lines.push(headed(
            &outer["headers"],
            outer["text"].as_str().unwrap_or_default(),
        ));
    }
    lines.push(passage["text"].as_str().unwrap_or_default().to_owned());
    lines.join("\n")
}

/// The vector of a query.
pub fn query(text: &str) -> Result<Vec<f32>> {
    engine()?.vector(&format!("{QUERY}{text}"))
}

/// The vectors of passages, each by its text ([`passage_text`]) as stored:
/// signed bytes, the largest value of each at the end of their range. The
/// same text is read once.
pub fn passages(texts: &[String]) -> Result<Vec<Vec<u8>>> {
    let engine = engine()?;
    let mut distinct: Vec<&str> = Vec::new();
    let mut places = HashMap::new();
    let of: Vec<usize> = texts
        .iter()
        .map(|text| {
            *places.entry(text.as_str()).or_insert_with(|| {
                distinct.push(text);
                distinct.len() - 1
            })
        })
        .collect();
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(distinct.len().max(1));
    let mut made: Vec<(usize, Result<Vec<u8>>)> = std::thread::scope(|scope| {
        let running: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(text) = distinct.get(index) else {
                            break;
                        };
                        let vector = engine
                            .vector(&format!("{PASSAGE}{text}"))
                            .map(|vector| stored(&vector));
                        mine.push((index, vector));
                    }
                    mine
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|worker| worker.join().expect("a vector's worker"))
            .collect()
    });
    made.sort_by_key(|(index, _)| *index);
    let made = made
        .into_iter()
        .map(|(_, vector)| vector)
        .collect::<Result<Vec<_>>>()?;
    Ok(of.into_iter().map(|index| made[index].clone()).collect())
}

/// A vector as the index keeps it.
fn stored(vector: &[f32]) -> Vec<u8> {
    let largest = vector
        .iter()
        .fold(0f32, |most, value| most.max(value.abs()));
    let scale = if largest > 0.0 { 127.0 / largest } else { 0.0 };
    vector
        .iter()
        .map(|value| (value * scale).round().clamp(-127.0, 127.0) as i8 as u8)
        .collect()
}

/// How alike a query's vector and a stored one point: 1 the same way, 0
/// unrelated.
pub fn similarity(query: &[f32], stored: &[u8]) -> f32 {
    let (mut dot, mut length) = (0f32, 0f32);
    for (a, b) in query.iter().zip(stored) {
        let b = f32::from(*b as i8);
        dot += a * b;
        length += b * b;
    }
    if length > 0.0 {
        dot / length.sqrt()
    } else {
        0.0
    }
}

/// The model, loaded on first use.
fn engine() -> Result<&'static Engine> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    ENGINE
        .get_or_init(|| Engine::load().map_err(|error| format!("{error:#}")))
        .as_ref()
        .map_err(|error| anyhow!("the search model could not be loaded: {error}"))
}

struct Engine {
    tokenizer: Tokenizer,
    model: std::sync::Arc<TypedRunnableModel>,
}

impl Engine {
    fn load() -> Result<Self> {
        let folder = folder()?;
        let tokenizer = Tokenizer::read(&folder.join(TOKENIZER))?;
        let path = folder.join(MODEL);
        let mut proto = tract_onnx::onnx()
            .proto_model_for_path(&path)
            .map_err(|error| anyhow!("{} could not be read: {error:#}", path.display()))?;
        // The file keeps its weights as half floats, each cast to a float
        // where the model uses it. Left so, the casts are done again for
        // every text; the weights are made floats here, once, and the casts
        // of them left out.
        let graph = proto.graph.as_mut().context("the model holds no graph")?;
        let mut widened = Vec::new();
        // Every half float there is, widened once: the weights are some
        // tens of millions.
        let floats: Vec<[u8; 4]> = (0..=u16::MAX)
            .map(|bits| half_to_float(bits).to_le_bytes())
            .collect();
        for weight in &mut graph.initializer {
            if weight.data_type == HALF {
                // Written into a buffer of the size it will have: gathered
                // value by value, this took several times as long.
                let mut wide = vec![0u8; weight.raw_data.len() * 2];
                for (pair, float) in weight
                    .raw_data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(wide.as_chunks_mut::<4>().0)
                {
                    *float = floats[usize::from(u16::from_le_bytes(*pair))];
                }
                weight.raw_data = wide;
                weight.data_type = FLOAT;
                widened.push(weight.name.clone());
            }
        }
        for node in &mut graph.node {
            if node.op_type == "Cast"
                && let [input] = &node.input[..]
                && widened.contains(input)
                && let [output] = &node.output[..]
            {
                let output = output.clone();
                let weight = graph
                    .initializer
                    .iter_mut()
                    .find(|weight| &weight.name == input)
                    .expect("a weight widened above");
                weight.name = output;
                node.op_type.clear();
            }
        }
        graph.node.retain(|node| !node.op_type.is_empty());
        let model = tract_onnx::onnx()
            .with_ignore_output_shapes(true)
            .with_ignore_value_info(true)
            .model_for_proto_model(&proto)
            .and_then(|model| {
                // Texts of every length, one at a time.
                let long = model.symbols.sym("S").to_dim();
                let fact =
                    || InferenceFact::dt_shape(i64::datum_type(), tvec!(1.to_dim(), long.clone()));
                model.with_input_fact(0, fact())?.with_input_fact(1, fact())
            })
            .and_then(|model| model.into_optimized())
            .and_then(|model| model.into_runnable())
            .map_err(|error| anyhow!("{} could not be made ready: {error:#}", path.display()))?;
        Ok(Self { tokenizer, model })
    }

    /// The vector of a text: the mean of what the model gives for each of
    /// its tokens, of length 1.
    fn vector(&self, text: &str) -> Result<Vec<f32>> {
        let mut tokens = self.tokenizer.encode(text);
        if tokens.len() > LONGEST {
            tokens.truncate(LONGEST - 1);
            tokens.push(self.tokenizer.last);
        }
        let count = tokens.len();
        let tokens: Vec<i64> = tokens.into_iter().map(i64::from).collect();
        let tensor = |values: &[i64]| {
            Tensor::from_shape(&[1, count], values).map_err(|error| anyhow!("{error:#}"))
        };
        let given = self
            .model
            .run(tvec!(
                tensor(&tokens)?.into(),
                tensor(&vec![1; count])?.into()
            ))
            .map_err(|error| anyhow!("the search model failed: {error:#}"))?;
        let values = given[0]
            .to_plain_array_view::<f32>()
            .map_err(|error| anyhow!("{error:#}"))?;
        ensure!(
            values.shape() == [1, count, WIDTH],
            "the search model gives vectors of another size"
        );
        let mut vector = vec![0f32; WIDTH];
        for (index, value) in values.iter().enumerate() {
            vector[index % WIDTH] += value;
        }
        let length = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
        ensure!(length > 0.0, "the search model gives an empty vector");
        vector.iter_mut().for_each(|value| *value /= length);
        Ok(vector)
    }
}

/// A half float (the bits of an IEEE 754 binary16) as a float.
fn half_to_float(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => fraction * 2f32.powi(-24),
        0x1f if fraction == 0.0 => f32::INFINITY,
        0x1f => f32::NAN,
        _ => (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    }
}

/// The model's tokenizer as its `tokenizer.json` defines it: the text is
/// split into the pieces of its vocabulary whose scores sum highest, a
/// space written `▁`, and what no piece writes is given byte by byte. The
/// tokens it adds to the vocabulary are cut out of the text as they stand.
struct Tokenizer {
    /// A trie over the bytes of the pieces: from a node by a byte to a node.
    edges: HashMap<(u32, u8), u32>,
    /// The piece that ends at a node, and its score.
    ends: Vec<Option<(u32, f64)>>,
    unknown: u32,
    unknown_score: f64,
    bytes: [u32; 256],
    added: Vec<(String, u32)>,
    first: u32,
    last: u32,
}

impl Tokenizer {
    fn read(path: &std::path::Path) -> Result<Self> {
        let file: Value = serde_json::from_slice(
            &std::fs::read(path).with_context(|| format!("{} is missing", path.display()))?,
        )
        .with_context(|| format!("{} is not JSON", path.display()))?;
        let model = &file["model"];
        // What this reads as written; a tokenizer of another make would be
        // read wrongly without a word.
        ensure!(
            model["type"] == "Unigram"
                && model["byte_fallback"] == true
                && file["normalizer"].is_null()
                && file["pre_tokenizer"]["type"] == "Metaspace"
                && file["pre_tokenizer"]["prepend_scheme"] == "never",
            "{} is not the tokenizer of the search model",
            path.display()
        );
        let unknown = model["unk_id"].as_u64().context("unk_id")? as u32;
        let mut edges = HashMap::new();
        let mut ends = vec![None];
        let mut ids = HashMap::new();
        let mut least = f64::MAX;
        for (id, entry) in model["vocab"]
            .as_array()
            .context("vocab")?
            .iter()
            .enumerate()
        {
            let piece = entry[0].as_str().context("a piece")?;
            let score = entry[1].as_f64().context("a piece's score")?;
            let id = u32::try_from(id)?;
            least = least.min(score);
            ids.insert(piece, id);
            let mut node = 0u32;
            for byte in piece.bytes() {
                let next = u32::try_from(ends.len())?;
                node = *edges.entry((node, byte)).or_insert_with(|| {
                    ends.push(None);
                    next
                });
            }
            ends[node as usize] = Some((id, score));
        }
        let mut bytes = [0u32; 256];
        for (byte, id) in bytes.iter_mut().enumerate() {
            *id = *ids
                .get(format!("<0x{byte:02X}>").as_str())
                .context("a byte has no piece")?;
        }
        let added = file["added_tokens"]
            .as_array()
            .context("added_tokens")?
            .iter()
            .map(|token| {
                Ok((
                    token["content"].as_str().context("content")?.to_owned(),
                    token["id"].as_u64().context("id")? as u32,
                ))
            })
            .collect::<Result<_>>()?;
        let named = |piece: &str| {
            ids.get(piece)
                .copied()
                .with_context(|| format!("no {piece}"))
        };
        Ok(Self {
            unknown,
            unknown_score: least - UNKNOWN,
            bytes,
            added,
            first: named("<s>")?,
            last: named("</s>")?,
            edges,
            ends,
        })
    }

    fn encode(&self, text: &str) -> Vec<u32> {
        let mut out = vec![self.first];
        let mut rest = text;
        // Of the added tokens the leftmost is cut out, and of those that
        // start there the longest.
        while !rest.is_empty() {
            let found = self
                .added
                .iter()
                .filter_map(|(token, id)| {
                    rest.find(token.as_str()).map(|at| (at, token.len(), *id))
                })
                .min_by_key(|(at, length, _)| (*at, std::cmp::Reverse(*length)));
            match found {
                Some((at, length, id)) => {
                    self.pieces(&rest[..at], &mut out);
                    out.push(id);
                    rest = &rest[at + length..];
                }
                None => {
                    self.pieces(rest, &mut out);
                    break;
                }
            }
        }
        out.push(self.last);
        out
    }

    /// The best split of a stretch of text into pieces.
    fn pieces(&self, text: &str, out: &mut Vec<u32>) {
        if text.is_empty() {
            return;
        }
        let text = text.replace(' ', "\u{2581}");
        let bytes = text.as_bytes();
        // Per byte offset: the score of the best split that ends there, where
        // its last piece starts, and that piece.
        let mut best: Vec<Option<(f64, usize, u32)>> = vec![None; bytes.len() + 1];
        let mut start = 0;
        while start < bytes.len() {
            let so_far = best[start].map_or(0.0, |held| held.0);
            let letter = text[start..].chars().next().map_or(1, char::len_utf8);
            let mut single = false;
            let mut node = 0u32;
            for (offset, byte) in bytes[start..].iter().enumerate() {
                let Some(&next) = self.edges.get(&(node, *byte)) else {
                    break;
                };
                node = next;
                if let Some((id, score)) = self.ends[node as usize] {
                    let end = start + offset + 1;
                    let candidate = so_far + score;
                    if best[end].is_none_or(|held| candidate > held.0) {
                        best[end] = Some((candidate, start, id));
                    }
                    single |= offset + 1 == letter;
                }
            }
            if !single {
                let end = start + letter;
                let candidate = so_far + self.unknown_score;
                if best[end].is_none_or(|held| candidate > held.0) {
                    best[end] = Some((candidate, start, self.unknown));
                }
            }
            start += letter;
        }
        // Walked back from the end; unknown stretches that touch are one,
        // given as its bytes.
        let mut spans = Vec::new();
        let mut end = bytes.len();
        while end > 0 {
            let Some((_, start, id)) = best[end] else {
                break;
            };
            spans.push((start, end, id));
            end = start;
        }
        let mut index = spans.len();
        while index > 0 {
            index -= 1;
            let (start, mut end, id) = spans[index];
            if id == self.unknown {
                while index > 0 && spans[index - 1].2 == self.unknown {
                    index -= 1;
                    end = spans[index].1;
                }
                out.extend(
                    bytes[start..end]
                        .iter()
                        .map(|byte| self.bytes[*byte as usize]),
                );
            } else {
                out.push(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kept() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../third-party/ruri-v3-30m")
    }

    /// The tokens Python's tokenizer gives the same texts (transformers
    /// 4.57.6 with tokenizers 0.22.2 reading this tokenizer.json): words of
    /// the vocabulary, a space, a line break and letters it has no piece
    /// for, and a token it adds, in the text.
    #[test]
    fn texts_are_split_as_the_models_tokenizer_splits_them() -> Result<()> {
        let tokenizer = Tokenizer::read(&kept().join(TOKENIZER))?;
        let cases: Value = serde_json::from_str(include_str!("embedding_tokens.json"))?;
        let cases = cases.as_array().context("cases")?;
        assert!(cases.len() >= 20);
        for case in cases {
            let want: Vec<u32> = case["ids"]
                .as_array()
                .context("ids")?
                .iter()
                .map(|id| id.as_u64().unwrap() as u32)
                .collect();
            let text = case["text"].as_str().context("text")?;
            assert_eq!(tokenizer.encode(text), want, "{text:?}");
        }
        Ok(())
    }

    #[test]
    fn a_half_float_is_widened_to_the_float_it_writes() {
        for (bits, value) in [
            (0x0000u16, 0.0f32),
            (0x3c00, 1.0),
            (0xc000, -2.0),
            (0x3555, 0.333_251_95),
            (0x0001, 5.960_464_5e-8),
            (0x7bff, 65504.0),
        ] {
            assert_eq!(half_to_float(bits), value, "{bits:#06x}");
        }
        assert!(half_to_float(0x7c00).is_infinite());
        assert!(half_to_float(0x7e00).is_nan());
    }

    #[test]
    fn a_stored_vector_is_as_like_a_query_as_the_vector_it_was() {
        let vector: Vec<f32> = (0..WIDTH)
            .map(|i| ((i * 37 % 101) as f32 - 50.0) / 400.0)
            .collect();
        let length = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
        let vector: Vec<f32> = vector.iter().map(|v| v / length).collect();
        let kept = stored(&vector);
        assert_eq!(kept.len(), WIDTH);
        assert!((similarity(&vector, &kept) - 1.0).abs() < 1e-3);
        let other: Vec<f32> = vector.iter().rev().copied().collect();
        let exact: f32 = other.iter().zip(&vector).map(|(a, b)| a * b).sum();
        assert!((similarity(&other, &kept) - exact).abs() < 5e-3);
        assert_eq!(similarity(&vector, &[0; WIDTH]), 0.0);
    }

    #[test]
    fn a_passage_is_read_with_what_stands_over_it() {
        let row = json!({
            "document_id": "設計/課題管理表.xlsx",
            "title": "設計/課題管理表.xlsx / 一覧",
            "text": "3 | 保持期間 | 13 か月",
            "values": ["3", "保持期間", "13 か月"],
            "row_context": [{"headers": ["区分"], "text": "運用"}],
            "table": {"columns": [
                {"column": "A", "headers": ["No"]},
                {"column": "B", "headers": ["項目", "名称"]},
                {"column": "C", "headers": []},
            ]},
        });
        assert_eq!(
            passage_text(&row),
            "課題管理表 / 一覧\n区分: 運用\n3 | 保持期間 | 13 か月"
        );
        let paragraph = json!({
            "document_id": "方針.md",
            "title": "方針.md / document",
            "text": "復旧手順は毎月試験する。",
        });
        assert_eq!(passage_text(&paragraph), "方針\n復旧手順は毎月試験する。");
        let unheaded = json!({
            "document_id": "a.xlsx", "title": "a.xlsx / 表紙", "text": "版数 | 第 1.0 版",
            "values": ["版数", "第 1.0 版"],
            "table": {"columns": [{"column": "C", "headers": []}, {"column": "D", "headers": []}]},
        });
        assert_eq!(passage_text(&unheaded), "a / 表紙\n版数 | 第 1.0 版");
    }
}
