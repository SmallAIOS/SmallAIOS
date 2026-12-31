// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Byte-pair-encoding tokenizer that loads HuggingFace `tokenizer.json`.
//!
//! Written from scratch, `no_std` + `alloc`, no dependencies.
//!
//! ## What is implemented
//!
//! - `model.type == "BPE"` with `vocab` and `merges` (both the
//!   `"a b"` string form and the `["a", "b"]` array form).
//! - **Byte-level pre-tokenization** (GPT-2 family, which includes IBM
//!   Granite): the GPT-2 split rule and the 256-entry byte↔character
//!   table are implemented exactly, so every input byte round-trips.
//! - **Metaspace pre-tokenization** (SentencePiece-style BPE such as
//!   Gemma) with optional `byte_fallback` to `<0xNN>` tokens.
//! - `added_tokens`: matched verbatim, longest first, before any other
//!   processing, and never split by BPE. [`Tokenizer::encode_guarded`]
//!   switches that matching off for chosen byte ranges, so text that
//!   came from an untrusted source cannot produce control-token ids.
//! - `model.ignore_merges` (Llama 3): a pre-tokenized piece that is
//!   itself a vocabulary entry is emitted as that one token.
//!
//! ## Known deviations from the reference implementation
//!
//! - Normalizers (NFC/NFKC, lower-casing, …) are not applied.
//! - Added-token flags `lstrip`, `rstrip`, `single_word` and
//!   `normalized` are ignored; only `content`, `id` and `special` are
//!   used.
//! - A `Sequence` pre-tokenizer with a custom `Split` regex is
//!   supported for one pattern: the tiktoken `cl100k_base` pattern
//!   (IBM Granite 4, Llama 3), matched by a hand-written equivalent of
//!   the regular expression. Any other `Split` pattern is approximated
//!   by the GPT-2 split rule.
//! - In the `cl100k_base` pattern the case-insensitive contraction
//!   suffixes match ASCII letters only (the reference also matches
//!   `ſ` for `s`).
//! - Metaspace splitting is by leading `▁` only.
//!
//! Token-ID parity with the reference is therefore claimed only for
//! byte-level BPE tokenizers without a normalizer.

use alloc::collections::{BTreeMap, BinaryHeap};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cmp::Reverse;
use core::ops::Range;

use super::json::{Json, CANCELLED, WATCH_EVERY};
use super::unicode_letters::LETTER_RANGES;

/// The SentencePiece word-boundary marker, U+2581.
const METASPACE: char = '\u{2581}';

/// Errors from loading or using a tokenizer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenizerError {
    /// The input is not valid JSON.
    InvalidJson(String),
    /// A required field is missing or has the wrong type.
    InvalidFormat(String),
    /// The tokenizer model type is not BPE.
    UnsupportedModel(String),
    /// The caller of [`Tokenizer::from_json_watched`] ended it.
    Cancelled,
}

impl core::fmt::Display for TokenizerError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            TokenizerError::InvalidJson(m) => write!(f, "tokenizer.json is not valid JSON: {m}"),
            TokenizerError::InvalidFormat(m) => write!(f, "tokenizer.json: {m}"),
            TokenizerError::UnsupportedModel(m) => {
                write!(
                    f,
                    "unsupported tokenizer model type '{m}' (only BPE is supported)"
                )
            }
            TokenizerError::Cancelled => f.write_str("loading the tokenizer was cancelled"),
        }
    }
}

/// The rule that cuts text into pieces before byte-level BPE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SplitRule {
    /// Each chunk is one piece.
    None,
    /// The GPT-2 pattern ([`gpt2_split`]).
    Gpt2,
    /// The tiktoken `cl100k_base` pattern ([`cl100k_split`]).
    Cl100k,
}

/// The `cl100k_base` pre-tokenization pattern as it appears in a
/// `tokenizer.json` `Split` pre-tokenizer.
const CL100K_PATTERN: &str = "(?i:'s|'t|'re|'ve|'m|'ll|'d)|[^\\r\\n\\p{L}\\p{N}]?\\p{L}+|\\p{N}{1,3}| ?[^\\s\\p{L}\\p{N}]+[\\r\\n]*|\\s*[\\r\\n]+|\\s+(?!\\S)|\\s+";

/// How text is cut into pieces before BPE merging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreTokenizer {
    /// Byte-level: split by `split`, then map bytes to the 256
    /// byte-characters.
    ByteLevel {
        /// Prepend a space to the input if it does not start with one.
        add_prefix_space: bool,
        /// How each chunk is cut into pieces.
        split: SplitRule,
    },
    /// SentencePiece-style: spaces become `▁`.
    Metaspace {
        /// Prepend `▁` to the first chunk when it does not start with one.
        prepend_first: bool,
    },
    /// No pre-tokenizer declared: split on whitespace, keep characters.
    Whitespace,
}

#[derive(Debug, Clone)]
struct AddedToken {
    content: String,
    id: u32,
    special: bool,
}

/// A loaded BPE tokenizer.
#[derive(Debug, Clone)]
pub struct Tokenizer {
    vocab: BTreeMap<String, u32>,
    id_to_token: Vec<Option<String>>,
    /// `(left, right)` → `(rank, merged id)`; lower rank merges first.
    merges: BTreeMap<(u32, u32), (u32, u32)>,
    /// Sorted by content length, longest first.
    added: Vec<AddedToken>,
    special_ids: Vec<u32>,
    pre: PreTokenizer,
    byte_fallback: bool,
    /// `model.ignore_merges`: a piece that is a vocabulary entry is
    /// emitted directly, without running the merges.
    ignore_merges: bool,
    unk_id: Option<u32>,
    /// Vocabulary id of each of the 256 byte-characters, if present.
    byte_char_ids: Vec<Option<u32>>,
}

/// The character GPT-2's byte-level scheme uses for byte `b`.
///
/// Printable Latin-1 bytes map to themselves; the remaining 68 bytes
/// map, in ascending order, to U+0100 onwards.
fn byte_to_char(b: u8) -> char {
    const fn is_direct(b: u8) -> bool {
        matches!(b, 0x21..=0x7E | 0xA1..=0xAC | 0xAE..=0xFF)
    }
    if is_direct(b) {
        return b as char;
    }
    let mut n = 0u32;
    let mut i = 0u16;
    while i < b as u16 {
        if !is_direct(i as u8) {
            n += 1;
        }
        i += 1;
    }
    // 256 + n is always a valid scalar value (max 0x143).
    char::from_u32(256 + n).unwrap_or('\u{FFFD}')
}

/// Inverse of [`byte_to_char`]. `None` if `c` is not a byte-character.
fn char_to_byte(c: char) -> Option<u8> {
    let code = c as u32;
    if code < 256 {
        let b = code as u8;
        return if byte_to_char(b) == c { Some(b) } else { None };
    }
    if code > 0x143 {
        return None;
    }
    (0..=255u8).find(|&b| byte_to_char(b) == c)
}

/// Whether `c` is in Unicode general category L (`\p{L}`).
fn is_letter(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    let cp = c as u32;
    LETTER_RANGES
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                core::cmp::Ordering::Greater
            } else if cp > hi {
                core::cmp::Ordering::Less
            } else {
                core::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// The character classes the pre-tokenization patterns distinguish.
#[derive(PartialEq, Clone, Copy)]
enum Class {
    /// `\p{L}`
    Letter,
    /// `\p{N}`
    Number,
    /// `\s`
    Space,
    /// `[^\s\p{L}\p{N}]`
    Other,
}

fn class(c: char) -> Class {
    if is_letter(c) {
        Class::Letter
    } else if c.is_numeric() {
        Class::Number
    } else if c.is_whitespace() {
        Class::Space
    } else {
        Class::Other
    }
}

/// End of the run of `want`-class characters starting at `from`.
fn run_end(text: &str, from: usize, want: Class) -> usize {
    let mut end = from;
    for (off, c) in text[from..].char_indices() {
        if class(c) != want {
            break;
        }
        end = from + off + c.len_utf8();
    }
    end
}

/// Split `text` by the tiktoken `cl100k_base` pattern
/// ([`CL100K_PATTERN`]). Every character lands in exactly one piece.
///
/// The pattern is an ordered alternation; at each position the first
/// alternative that matches wins, as in the reference's backtracking
/// regular-expression engine:
///
/// 1. `(?i:'s|'t|'re|'ve|'m|'ll|'d)` — a contraction suffix;
/// 2. `[^\r\n\p{L}\p{N}]?\p{L}+` — letters, with at most one leading
///    character that is not a letter, digit or line break;
/// 3. `\p{N}{1,3}` — up to three digits;
/// 4. ` ?[^\s\p{L}\p{N}]+[\r\n]*` — punctuation, with an optional
///    leading space and any trailing line breaks;
/// 5. `\s*[\r\n]+` — whitespace up to its last line break;
/// 6. `\s+(?!\S)` — whitespace, leaving its last character for the
///    next piece when something follows;
/// 7. `\s+`.
fn cl100k_split(text: &str) -> Vec<&str> {
    const SUFFIXES: [&[u8]; 7] = [b"s", b"t", b"re", b"ve", b"m", b"ll", b"d"];

    /// End of the piece that starts at `i` (`i < text.len()`).
    fn piece_end(text: &str, i: usize) -> usize {
        let rest = &text[i..];
        let mut chars = rest.chars();
        let Some(first) = chars.next() else {
            return text.len();
        };
        let second = chars.next();
        let after_first = i + first.len_utf8();
        let first_class = class(first);

        // 1.
        if first == '\'' {
            let tail = &rest.as_bytes()[1..];
            let hit = SUFFIXES
                .iter()
                .find(|s| tail.len() >= s.len() && tail[..s.len()].eq_ignore_ascii_case(s));
            if let Some(s) = hit {
                return after_first + s.len();
            }
        }
        // 2.
        if first_class == Class::Letter {
            return run_end(text, i, Class::Letter);
        }
        if first_class != Class::Number
            && first != '\r'
            && first != '\n'
            && second.map(class) == Some(Class::Letter)
        {
            return run_end(text, after_first, Class::Letter);
        }
        // 3.
        if first_class == Class::Number {
            return rest
                .char_indices()
                .take(3)
                .take_while(|&(_, c)| class(c) == Class::Number)
                .last()
                .map_or(after_first, |(off, c)| i + off + c.len_utf8());
        }
        // 4.
        let body = if first == ' ' && second.map(class) == Some(Class::Other) {
            after_first
        } else {
            i
        };
        if text[body..].chars().next().map(class) == Some(Class::Other) {
            let mut end = run_end(text, body, Class::Other);
            while matches!(text.as_bytes().get(end), Some(b'\r' | b'\n')) {
                end += 1;
            }
            return end;
        }
        // 5–7: `first` is whitespace.
        let run = run_end(text, i, Class::Space);
        if let Some(pos) = text[i..run].rfind(['\r', '\n']) {
            return i + pos + 1;
        }
        if run < text.len() {
            let last_len = text[i..run].chars().next_back().map_or(0, char::len_utf8);
            if run - last_len > i {
                return run - last_len;
            }
        }
        run
    }

    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let end = piece_end(text, i).max(i + 1);
        out.push(&text[i..end]);
        i = end;
    }
    out
}

/// Split `text` by the GPT-2 pre-tokenization rule:
/// `'s|'t|'re|'ve|'m|'ll|'d| ?\p{L}+| ?\p{N}+| ?[^\s\p{L}\p{N}]+|\s+(?!\S)|\s+`
fn gpt2_split(text: &str) -> Vec<&str> {
    const CONTRACTIONS: [&str; 7] = ["'s", "'t", "'re", "'ve", "'m", "'ll", "'d"];

    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(c) = CONTRACTIONS.iter().find(|c| rest.starts_with(**c)) {
            out.push(&text[i..i + c.len()]);
            i += c.len();
            continue;
        }
        let first = match rest.chars().next() {
            Some(c) => c,
            None => break,
        };
        // Alternatives 2–4: an optional single ASCII space, then a run.
        let (body_start, lead) = if first == ' ' {
            match rest[1..].chars().next() {
                Some(next) if class(next) != Class::Space => (i + 1, next),
                _ => (i, first),
            }
        } else {
            (i, first)
        };
        let lead_class = class(lead);
        if lead_class != Class::Space {
            let end = run_end(text, body_start, lead_class);
            out.push(&text[i..end]);
            i = end;
            continue;
        }
        // Alternatives 5–6: a whitespace run. If something follows it,
        // the last whitespace character is left for the next piece
        // (unless the run is a single character).
        let end = run_end(text, i, Class::Space);
        let cut = if end == text.len() {
            end
        } else {
            let last_len = text[i..end].chars().next_back().map_or(0, char::len_utf8);
            if end - last_len > i {
                end - last_len
            } else {
                end
            }
        };
        out.push(&text[i..cut]);
        i = cut;
    }
    out
}

impl Tokenizer {
    /// Load a tokenizer from the contents of a `tokenizer.json` file.
    pub fn from_json(data: &str) -> Result<Self, TokenizerError> {
        Self::from_json_watched(data, &mut || true)
    }

    /// As [`Tokenizer::from_json`], for a caller with something to look after
    /// meanwhile: calls `go_on` every few thousand entries, and ends with
    /// [`TokenizerError::Cancelled`] when it returns `false`.
    pub fn from_json_watched(
        data: &str,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Self, TokenizerError> {
        let root = Json::parse_watched(data, go_on).map_err(|e| match e.message {
            CANCELLED => TokenizerError::Cancelled,
            message => TokenizerError::InvalidJson(format!("{message} at byte {}", e.offset)),
        })?;
        let mut entries = 0usize;
        let mut watch = || {
            entries += 1;
            if entries.is_multiple_of(WATCH_EVERY) && !go_on() {
                return Err(TokenizerError::Cancelled);
            }
            Ok(())
        };
        let model = root
            .get("model")
            .ok_or_else(|| TokenizerError::InvalidFormat("missing 'model'".to_string()))?;
        match model.get("type").and_then(Json::as_str) {
            Some("BPE") | None => {}
            Some(other) => return Err(TokenizerError::UnsupportedModel(other.to_string())),
        }

        let vocab_json = model
            .get("vocab")
            .and_then(Json::as_object)
            .ok_or_else(|| {
                TokenizerError::InvalidFormat("missing 'model.vocab' object".to_string())
            })?;
        let mut vocab = BTreeMap::new();
        let mut max_id = 0u32;
        for (token, id) in vocab_json {
            watch()?;
            let id = id.as_u32().ok_or_else(|| {
                TokenizerError::InvalidFormat(format!("vocab id for '{token}' is not a u32"))
            })?;
            max_id = max_id.max(id);
            vocab.insert(token.clone(), id);
        }

        let mut added = Vec::new();
        if let Some(list) = root.get("added_tokens").and_then(Json::as_array) {
            for entry in list {
                watch()?;
                let content = entry.get("content").and_then(Json::as_str).ok_or_else(|| {
                    TokenizerError::InvalidFormat("added token without 'content'".to_string())
                })?;
                let id = entry.get("id").and_then(Json::as_u32).ok_or_else(|| {
                    TokenizerError::InvalidFormat(format!("added token '{content}' without 'id'"))
                })?;
                if content.is_empty() {
                    continue;
                }
                max_id = max_id.max(id);
                added.push(AddedToken {
                    content: content.to_string(),
                    id,
                    special: entry
                        .get("special")
                        .and_then(Json::as_bool)
                        .unwrap_or(false),
                });
            }
        }
        // Longest first so that overlapping added tokens match greedily.
        added.sort_by(|a, b| b.content.len().cmp(&a.content.len()).then(a.id.cmp(&b.id)));

        // Bound the id table: a hostile file could declare one huge id.
        let table_len = (max_id as usize).saturating_add(1);
        if table_len > vocab.len() + added.len() + (1 << 20) {
            return Err(TokenizerError::InvalidFormat(
                "token ids are implausibly sparse".to_string(),
            ));
        }
        let mut id_to_token: Vec<Option<String>> = alloc::vec![None; table_len];
        for (token, &id) in &vocab {
            watch()?;
            id_to_token[id as usize] = Some(token.clone());
        }
        for a in &added {
            id_to_token[a.id as usize] = Some(a.content.clone());
        }
        let mut special_ids: Vec<u32> = added.iter().filter(|a| a.special).map(|a| a.id).collect();
        special_ids.sort_unstable();
        special_ids.dedup();

        let mut merges = BTreeMap::new();
        if let Some(list) = model.get("merges").and_then(Json::as_array) {
            for (rank, entry) in list.iter().enumerate() {
                watch()?;
                let (left, right) = match entry {
                    Json::String(s) => s.split_once(' ').ok_or_else(|| {
                        TokenizerError::InvalidFormat(format!("merge '{s}' is not a pair"))
                    })?,
                    Json::Array(pair) if pair.len() == 2 => {
                        match (pair[0].as_str(), pair[1].as_str()) {
                            (Some(l), Some(r)) => (l, r),
                            _ => {
                                return Err(TokenizerError::InvalidFormat(
                                    "merge pair is not two strings".to_string(),
                                ))
                            }
                        }
                    }
                    _ => {
                        return Err(TokenizerError::InvalidFormat(
                            "merge entry has an unknown form".to_string(),
                        ))
                    }
                };
                let merged = format!("{left}{right}");
                // A merge whose parts or result are not in the vocabulary
                // can never fire; skip it rather than fail the load.
                if let (Some(&l), Some(&r), Some(&m)) =
                    (vocab.get(left), vocab.get(right), vocab.get(&merged))
                {
                    merges.entry((l, r)).or_insert((rank as u32, m));
                }
            }
        }

        let pre = Self::detect_pre_tokenizer(root.get("pre_tokenizer"));
        let byte_fallback = model
            .get("byte_fallback")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let ignore_merges = model
            .get("ignore_merges")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let unk_id = model
            .get("unk_token")
            .and_then(Json::as_str)
            .and_then(|t| vocab.get(t).copied());

        let mut buf = [0u8; 4];
        let byte_char_ids = (0..=255u8)
            .map(|b| vocab.get(&*byte_to_char(b).encode_utf8(&mut buf)).copied())
            .collect();

        Ok(Tokenizer {
            vocab,
            id_to_token,
            merges,
            added,
            special_ids,
            pre,
            byte_fallback,
            ignore_merges,
            unk_id,
            byte_char_ids,
        })
    }

    fn detect_pre_tokenizer(pre: Option<&Json>) -> PreTokenizer {
        fn find<'a>(node: &'a Json, kind: &str) -> Option<&'a Json> {
            if node.get("type").and_then(Json::as_str) == Some(kind) {
                return Some(node);
            }
            node.get("pretokenizers")
                .and_then(Json::as_array)
                .and_then(|list| list.iter().find_map(|n| find(n, kind)))
        }
        let Some(pre) = pre else {
            return PreTokenizer::Whitespace;
        };
        if let Some(bl) = find(pre, "ByteLevel") {
            let split = match find(pre, "Split") {
                Some(split) => {
                    let pattern = split
                        .get("pattern")
                        .and_then(|p| p.get("Regex"))
                        .and_then(Json::as_str);
                    if pattern == Some(CL100K_PATTERN) {
                        SplitRule::Cl100k
                    } else {
                        // Any other pattern is approximated (module docs).
                        SplitRule::Gpt2
                    }
                }
                None if bl.get("use_regex").and_then(Json::as_bool).unwrap_or(true) => {
                    SplitRule::Gpt2
                }
                None => SplitRule::None,
            };
            return PreTokenizer::ByteLevel {
                add_prefix_space: bl
                    .get("add_prefix_space")
                    .and_then(Json::as_bool)
                    .unwrap_or(false),
                split,
            };
        }
        if let Some(ms) = find(pre, "Metaspace") {
            let scheme = ms.get("prepend_scheme").and_then(Json::as_str);
            let legacy = ms
                .get("add_prefix_space")
                .and_then(Json::as_bool)
                .unwrap_or(true);
            return PreTokenizer::Metaspace {
                prepend_first: match scheme {
                    Some("never") => false,
                    Some(_) => true,
                    None => legacy,
                },
            };
        }
        PreTokenizer::Whitespace
    }

    /// Number of distinct token ids (vocabulary plus added tokens).
    pub fn vocab_size(&self) -> usize {
        self.id_to_token.iter().filter(|t| t.is_some()).count()
    }

    /// The id of an exact token string (vocabulary or added token).
    pub fn token_to_id(&self, token: &str) -> Option<u32> {
        self.added
            .iter()
            .find(|a| a.content == token)
            .map(|a| a.id)
            .or_else(|| self.vocab.get(token).copied())
    }

    /// The token string for an id, if the id is defined.
    pub fn id_to_token(&self, id: u32) -> Option<&str> {
        self.id_to_token.get(id as usize).and_then(|t| t.as_deref())
    }

    /// Whether `id` is an added token flagged `special`.
    pub fn is_special(&self, id: u32) -> bool {
        self.special_ids.binary_search(&id).is_ok()
    }

    /// Encode text to token ids. Added tokens appearing verbatim in the
    /// text are emitted as their own ids. No BOS/EOS is inserted; the
    /// prompt template is responsible for those.
    pub fn encode(&self, text: &str) -> Vec<u32> {
        self.encode_guarded(text, &[])
    }

    /// Encode text to token ids like [`Tokenizer::encode`], except that
    /// no added token is matched where any byte of the match would lie
    /// inside one of the `plain` byte ranges of `text`; those bytes are
    /// tokenized as ordinary text instead.
    ///
    /// This is how untrusted text (chat message content) is kept from
    /// producing control tokens: a role marker or end-of-turn token
    /// typed by a client stays text, while the same marker written by
    /// the prompt template outside the ranges still becomes its id.
    /// The guard covers every added token, special or not. With an
    /// empty `plain` the result is exactly that of [`Tokenizer::encode`].
    pub fn encode_guarded(&self, text: &str, plain: &[Range<usize>]) -> Vec<u32> {
        let mut out = Vec::new();
        let mut chunk_start = 0;
        let mut i = 0;
        let mut first_chunk = true;
        while i < text.len() {
            if let Some(tok) = self.match_added(&text[i..], i, plain) {
                self.encode_chunk(&text[chunk_start..i], first_chunk, &mut out);
                first_chunk = false;
                out.push(tok.id);
                i += tok.content.len();
                chunk_start = i;
            } else {
                // Advance one character.
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
        self.encode_chunk(&text[chunk_start..], first_chunk, &mut out);
        out
    }

    /// The longest added token that `rest` (the text from byte `at`
    /// on) starts with and that does not overlap a `plain` range.
    fn match_added(&self, rest: &str, at: usize, plain: &[Range<usize>]) -> Option<&AddedToken> {
        // `added` is sorted longest first, so the first hit is the longest.
        self.added.iter().find(|a| {
            rest.starts_with(a.content.as_str())
                && !plain
                    .iter()
                    .any(|r| r.start < r.end && r.start < at + a.content.len() && at < r.end)
        })
    }

    fn encode_chunk(&self, chunk: &str, first_chunk: bool, out: &mut Vec<u32>) {
        if chunk.is_empty() {
            return;
        }
        match self.pre {
            PreTokenizer::ByteLevel {
                add_prefix_space,
                split,
            } => {
                let owned;
                let text = if add_prefix_space && first_chunk && !chunk.starts_with(' ') {
                    owned = format!(" {chunk}");
                    owned.as_str()
                } else {
                    chunk
                };
                let pieces = match split {
                    SplitRule::None => alloc::vec![text],
                    SplitRule::Gpt2 => gpt2_split(text),
                    SplitRule::Cl100k => cl100k_split(text),
                };
                for piece in pieces {
                    self.encode_bytes(piece.as_bytes(), out);
                }
            }
            PreTokenizer::Metaspace { prepend_first } => {
                let mut text = String::with_capacity(chunk.len() + 3);
                if prepend_first && first_chunk && !chunk.starts_with(' ') {
                    text.push(METASPACE);
                }
                for c in chunk.chars() {
                    text.push(if c == ' ' { METASPACE } else { c });
                }
                // Cut before each marker so every piece starts with one.
                let mut start = 0;
                for (idx, c) in text.char_indices() {
                    if c == METASPACE && idx > start {
                        self.encode_chars(&text[start..idx], out);
                        start = idx;
                    }
                }
                self.encode_chars(&text[start..], out);
            }
            PreTokenizer::Whitespace => {
                for piece in chunk.split_whitespace() {
                    self.encode_chars(piece, out);
                }
            }
        }
    }

    /// Byte-level: one initial symbol per byte, then merge.
    fn encode_bytes(&self, bytes: &[u8], out: &mut Vec<u32>) {
        if self.ignore_merges {
            let piece: String = bytes.iter().map(|&b| byte_to_char(b)).collect();
            if let Some(&id) = self.vocab.get(&piece) {
                out.push(id);
                return;
            }
        }
        let mut symbols = Vec::with_capacity(bytes.len());
        for &b in bytes {
            // A byte absent from the vocabulary, with no unknown token, is dropped.
            if let Some(id) = self.byte_char_ids[b as usize].or(self.unk_id) {
                symbols.push(id);
            }
        }
        self.merge(&mut symbols);
        out.extend_from_slice(&symbols);
    }

    /// Character-level: one initial symbol per character, with byte
    /// fallback or the unknown token for characters not in the vocabulary.
    fn encode_chars(&self, piece: &str, out: &mut Vec<u32>) {
        if self.ignore_merges {
            if let Some(&id) = self.vocab.get(piece) {
                out.push(id);
                return;
            }
        }
        let mut symbols = Vec::with_capacity(piece.len());
        let mut buf = [0u8; 4];
        for c in piece.chars() {
            let s = c.encode_utf8(&mut buf);
            if let Some(&id) = self.vocab.get(&*s) {
                symbols.push(id);
            } else if self.byte_fallback {
                for &b in s.as_bytes() {
                    let fallback = self.vocab.get(format!("<0x{b:02X}>").as_str()).copied();
                    if let Some(id) = fallback.or(self.unk_id) {
                        symbols.push(id);
                    }
                }
            } else if let Some(unk) = self.unk_id {
                symbols.push(unk);
            }
        }
        self.merge(&mut symbols);
        out.extend_from_slice(&symbols);
    }

    /// Apply BPE merges in rank order until none applies.
    ///
    /// The result is that of the textbook procedure — find the
    /// lowest-ranked pair present, merge every occurrence of it from
    /// left to right, repeat — but the cost is `O(n log n)` in the
    /// piece length rather than one full scan per merge: the symbols
    /// form a linked list and the candidate pairs wait in a heap
    /// ordered by `(rank, position)`. Only the two pairs next to a
    /// merge are looked up again.
    fn merge(&self, symbols: &mut Vec<u32>) {
        const NONE: usize = usize::MAX;
        let n = symbols.len();
        if self.merges.is_empty() || n < 2 {
            return;
        }
        // Links between live symbols; a merge keeps the left slot.
        let mut next: Vec<usize> = (1..=n).collect();
        next[n - 1] = NONE;
        let mut prev: Vec<usize> = (0..n).map(|i| i.wrapping_sub(1)).collect();
        let mut live = alloc::vec![true; n];

        // Every live adjacent pair that has a merge has a heap entry.
        // Entries are not removed when a neighbour changes; a stale one
        // is recognised when popped, by looking the pair up again.
        let mut heap: BinaryHeap<Reverse<(u32, usize)>> = symbols
            .windows(2)
            .enumerate()
            .filter_map(|(i, w)| {
                self.merges
                    .get(&(w[0], w[1]))
                    .map(|&(rank, _)| Reverse((rank, i)))
            })
            .collect();

        while let Some(&Reverse((rank, _))) = heap.peek() {
            // One round: every entry of the lowest rank, left to right.
            // A pair created by this round waits for a later one, as in
            // a left-to-right pass over the symbols.
            let mut round = Vec::new();
            while let Some(&Reverse((r, pos))) = heap.peek() {
                if r != rank {
                    break;
                }
                heap.pop();
                if round.last() != Some(&pos) {
                    round.push(pos);
                }
            }
            for pos in round {
                if !live[pos] || next[pos] == NONE {
                    continue;
                }
                let right = next[pos];
                let merged = match self.merges.get(&(symbols[pos], symbols[right])) {
                    Some(&(r, merged)) if r == rank => merged,
                    _ => continue,
                };
                symbols[pos] = merged;
                live[right] = false;
                let after = next[right];
                next[pos] = after;
                if after != NONE {
                    prev[after] = pos;
                    if let Some(&(r, _)) = self.merges.get(&(merged, symbols[after])) {
                        heap.push(Reverse((r, pos)));
                    }
                }
                let before = prev[pos];
                if before != NONE {
                    if let Some(&(r, _)) = self.merges.get(&(symbols[before], merged)) {
                        heap.push(Reverse((r, before)));
                    }
                }
            }
        }

        let mut write = 0;
        for read in 0..n {
            if live[read] {
                symbols[write] = symbols[read];
                write += 1;
            }
        }
        symbols.truncate(write);
    }

    /// Decode token ids to text. Unknown ids are skipped. Byte sequences
    /// that are not valid UTF-8 become U+FFFD.
    pub fn decode(&self, ids: &[u32], skip_special: bool) -> String {
        String::from_utf8_lossy(&self.decode_bytes(ids, skip_special)).into_owned()
    }

    /// Decode a whole token sequence to raw bytes (before UTF-8
    /// validation), so that a caller can see a multi-byte character
    /// that is still incomplete.
    ///
    /// `ids` is taken to be the start of a text: a Metaspace tokenizer
    /// that prepends a word-boundary marker drops the one leading space
    /// that marker decodes to. To decode a sequence piece by piece (one
    /// token at a time while streaming), use
    /// [`Tokenizer::decode_bytes_at`], which drops that space only at
    /// the start.
    pub fn decode_bytes(&self, ids: &[u32], skip_special: bool) -> Vec<u8> {
        self.decode_bytes_at(ids, skip_special, true)
    }

    /// Decode token ids to raw bytes like [`Tokenizer::decode_bytes`],
    /// for a piece of a longer sequence.
    ///
    /// `at_start` says whether no byte of the sequence has been
    /// produced yet. Only then is the leading space of a Metaspace
    /// tokenizer's first word dropped; everywhere else a token's
    /// leading space is the gap between two words and is kept. Decoding
    /// a sequence in pieces, passing `at_start` until a piece comes
    /// back non-empty, yields the same bytes as decoding it in one call.
    pub fn decode_bytes_at(&self, ids: &[u32], skip_special: bool, at_start: bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        for &id in ids {
            let Some(token) = self.id_to_token(id) else {
                continue;
            };
            if self.added.iter().any(|a| a.id == id) {
                if !(skip_special && self.is_special(id)) {
                    bytes.extend_from_slice(token.as_bytes());
                }
                continue;
            }
            match self.pre {
                PreTokenizer::ByteLevel { .. } => {
                    let mut buf = [0u8; 4];
                    for c in token.chars() {
                        match char_to_byte(c) {
                            Some(b) => bytes.push(b),
                            None => bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes()),
                        }
                    }
                }
                PreTokenizer::Metaspace { .. } | PreTokenizer::Whitespace => {
                    if self.byte_fallback {
                        if let Some(b) = parse_byte_token(token) {
                            bytes.push(b);
                            continue;
                        }
                    }
                    let mut buf = [0u8; 4];
                    for c in token.chars() {
                        if c == METASPACE {
                            bytes.push(b' ');
                        } else {
                            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                        }
                    }
                }
            }
        }
        if let (
            true,
            PreTokenizer::Metaspace {
                prepend_first: true,
            },
        ) = (at_start, self.pre)
        {
            if bytes.first() == Some(&b' ') {
                bytes.remove(0);
            }
        }
        bytes
    }
}

/// Parse a `<0xNN>` byte-fallback token.
fn parse_byte_token(token: &str) -> Option<u8> {
    let hex = token.strip_prefix("<0x")?.strip_suffix('>')?;
    if hex.len() == 2 {
        u8::from_str_radix(hex, 16).ok()
    } else {
        None
    }
}

/// Escape a token for embedding in a JSON string literal.
#[cfg(test)]
fn esc(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// Build a byte-level tokenizer.json: all 256 byte-characters get
/// ids 0..=255, then each merge result gets the next id, then each
/// added token `(content, special)`. Shared by the `llm` unit tests.
#[cfg(test)]
pub(crate) fn byte_level_json(
    merges: &[(&str, &str)],
    added: &[(&str, bool)],
    prefix_space: bool,
) -> String {
    let mut vocab: Vec<String> = (0..=255u8).map(|b| byte_to_char(b).to_string()).collect();
    for (l, r) in merges {
        vocab.push(format!("{l}{r}"));
    }
    let vocab_json: Vec<String> = vocab
        .iter()
        .enumerate()
        .map(|(i, t)| format!("\"{}\":{}", esc(t), i))
        .collect();
    let merges_json: Vec<String> = merges
        .iter()
        .map(|(l, r)| format!("\"{} {}\"", esc(l), esc(r)))
        .collect();
    let added_json: Vec<String> = added
        .iter()
        .enumerate()
        .map(|(i, (c, special))| {
            format!(
                "{{\"id\":{},\"content\":\"{}\",\"special\":{}}}",
                vocab.len() + i,
                esc(c),
                special
            )
        })
        .collect();
    format!(
        "{{\"added_tokens\":[{}],\"pre_tokenizer\":{{\"type\":\"ByteLevel\",\"add_prefix_space\":{},\"use_regex\":true}},\"model\":{{\"type\":\"BPE\",\"vocab\":{{{}}},\"merges\":[{}]}}}}",
        added_json.join(","),
        prefix_space,
        vocab_json.join(","),
        merges_json.join(",")
    )
}

#[cfg(test)]
// One-element range lists are meant: they are `plain` arguments.
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use alloc::vec;

    /// `Ġ` is the byte-character for a space.
    const SP: &str = "\u{120}";

    fn hello_tokenizer() -> Tokenizer {
        // Merges, in rank order: h+e, l+l, he+ll, hell+o, Ġ+w, o+r.
        let merges = [
            ("h", "e"),
            ("l", "l"),
            ("he", "ll"),
            ("hell", "o"),
            (SP, "w"),
            ("o", "r"),
        ];
        let json = byte_level_json(
            &merges,
            &[("<|bos|>", true), ("<|eos|>", true), ("<extra>", false)],
            false,
        );
        Tokenizer::from_json(&json).unwrap()
    }

    #[test]
    fn byte_char_table_matches_gpt2() {
        // Spot values from the published GPT-2 table.
        assert_eq!(byte_to_char(b' '), '\u{120}'); // Ġ
        assert_eq!(byte_to_char(b'\n'), '\u{10A}'); // Ċ
        assert_eq!(byte_to_char(b'\t'), '\u{109}'); // ĉ
        assert_eq!(byte_to_char(0x00), '\u{100}');
        assert_eq!(byte_to_char(b'A'), 'A');
        assert_eq!(byte_to_char(0xAD), '\u{143}');
        assert_eq!(byte_to_char(0xFF), '\u{FF}');
        // Bijective over all 256 bytes.
        for b in 0..=255u8 {
            assert_eq!(char_to_byte(byte_to_char(b)), Some(b));
        }
        assert_eq!(char_to_byte('\u{2581}'), None);
    }

    #[test]
    fn gpt2_split_follows_the_rule() {
        assert_eq!(gpt2_split("Hello world"), vec!["Hello", " world"]);
        assert_eq!(gpt2_split("don't stop"), vec!["don", "'t", " stop"]);
        assert_eq!(gpt2_split("a  b"), vec!["a", " ", " b"]);
        assert_eq!(gpt2_split("a\nb"), vec!["a", "\n", "b"]);
        assert_eq!(gpt2_split("x = 42;"), vec!["x", " =", " 42", ";"]);
        assert_eq!(gpt2_split("end  "), vec!["end", "  "]);
        assert_eq!(gpt2_split("  lead"), vec![" ", " lead"]);
        assert_eq!(gpt2_split("héllo!?"), vec!["héllo", "!?"]);
        assert_eq!(gpt2_split(""), Vec::<&str>::new());
        // Pieces always concatenate back to the input.
        for s in ["a \n\n b", "'ll 'x", " \t ", "1,234.5 ok"] {
            assert_eq!(gpt2_split(s).concat(), s);
        }
    }

    #[test]
    fn letters_are_unicode_category_l() {
        for c in ['a', 'Z', 'é', 'ß', '中', 'я', 'ا', 'あ', '한', '𝒜'] {
            assert!(is_letter(c), "{c:?}");
        }
        // Digits, letter-numbers, marks, symbols and punctuation are not.
        for c in [
            '0', '٣', 'Ⅷ', '²', '\u{301}', '\u{93e}', 'Ⓐ', '_', ' ', '€', '😀',
        ] {
            assert!(!is_letter(c), "{c:?}");
        }
        assert!(LETTER_RANGES.windows(2).all(|w| w[0].1 < w[1].0));
        assert!(LETTER_RANGES.iter().all(|&(lo, hi)| lo <= hi));
    }

    #[test]
    fn cl100k_split_follows_the_pattern() {
        let cases: [(&str, &[&str]); 16] = [
            ("Hello world", &["Hello", " world"]),
            (
                "I'm here, they'LL go",
                &["I", "'m", " here", ",", " they", "'LL", " go"],
            ),
            // One leading non-letter joins the letters that follow.
            (
                "(hello) \"quoted\"",
                &["(hello", ")", " \"", "quoted", "\""],
            ),
            ("'tis", &["'t", "is"]),
            ("'quote", &["'quote"]),
            // Digits come in groups of at most three, with no leading space.
            ("in 12345 BC", &["in", " ", "123", "45", " BC"]),
            ("x=3.14", &["x", "=", "3", ".", "14"]),
            // Punctuation takes one leading space and trailing line breaks.
            ("wait ...\n\nnext", &["wait", " ...\n\n", "next"]),
            ("a  !!", &["a", " ", " !!"]),
            // Whitespace up to the last line break is one piece.
            ("a \n \n  b", &["a", " \n \n", " ", " b"]),
            ("a\r\nb", &["a", "\r\n", "b"]),
            // Otherwise the last space is left for the next piece.
            ("a   b", &["a", "  ", " b"]),
            ("a\tb", &["a", "\tb"]),
            ("trailing   ", &["trailing", "   "]),
            (
                "naïve café 中文 привет",
                &["naïve", " café", " 中文", " привет"],
            ),
            ("", &[]),
        ];
        for (text, expected) in cases {
            assert_eq!(cl100k_split(text), expected, "{text:?}");
            assert_eq!(cl100k_split(text).concat(), text);
        }
    }

    #[test]
    fn cl100k_split_never_loses_or_splits_characters() {
        let text = "é'S \u{301}x١٢٣٤ 😀\u{2028}\n\r ' 'd'\u{a0}z'll";
        let pieces = cl100k_split(text);
        assert_eq!(pieces.concat(), text);
        assert!(pieces.iter().all(|p| !p.is_empty()));
    }

    #[test]
    fn split_pattern_selects_the_rule() {
        let with_split = |pattern: &str| {
            let json = format!(
                "{{\"pre_tokenizer\":{{\"type\":\"Sequence\",\"pretokenizers\":[{{\"type\":\"Split\",\"pattern\":{{\"Regex\":\"{}\"}},\"behavior\":\"Removed\",\"invert\":true}},{{\"type\":\"ByteLevel\",\"add_prefix_space\":false,\"use_regex\":false}}]}},\"model\":{{\"type\":\"BPE\",\"vocab\":{{\"a\":0}},\"merges\":[]}}}}",
                esc(pattern)
            );
            Tokenizer::from_json(&json).unwrap().pre
        };
        assert_eq!(
            with_split(CL100K_PATTERN),
            PreTokenizer::ByteLevel {
                add_prefix_space: false,
                split: SplitRule::Cl100k
            }
        );
        assert_eq!(
            with_split("\\s+"),
            PreTokenizer::ByteLevel {
                add_prefix_space: false,
                split: SplitRule::Gpt2
            }
        );
    }

    #[test]
    fn encodes_with_merges_in_rank_order() {
        let t = hello_tokenizer();
        // "hello" merges fully to one token; " world" → "Ġw" "or" "l" "d".
        let ids = t.encode("hello world");
        let toks: Vec<&str> = ids.iter().map(|&i| t.id_to_token(i).unwrap()).collect();
        assert_eq!(toks, vec!["hello", "\u{120}w", "or", "l", "d"]);
        assert_eq!(ids[0], 256 + 3);
    }

    #[test]
    fn decode_round_trips_arbitrary_text() {
        let t = hello_tokenizer();
        for s in [
            "hello world",
            "",
            "  spaces\tand\nnewlines  ",
            "naïve café — ☕ 日本語 \u{1F600}",
            "don't",
        ] {
            assert_eq!(t.decode(&t.encode(s), false), s, "round trip of {s:?}");
        }
    }

    #[test]
    fn special_tokens_are_atomic_and_skippable() {
        let t = hello_tokenizer();
        let bos = t.token_to_id("<|bos|>").unwrap();
        let eos = t.token_to_id("<|eos|>").unwrap();
        let extra = t.token_to_id("<extra>").unwrap();
        let ids = t.encode("<|bos|>hello<extra><|eos|>");
        assert_eq!(ids, vec![bos, 256 + 3, extra, eos]);
        assert!(t.is_special(bos) && t.is_special(eos));
        assert!(!t.is_special(extra));
        assert_eq!(t.decode(&ids, false), "<|bos|>hello<extra><|eos|>");
        // Only tokens flagged special are skipped.
        assert_eq!(t.decode(&ids, true), "hello<extra>");
    }

    #[test]
    fn longest_added_token_wins() {
        let json = byte_level_json(&[], &[("<a>", true), ("<a><b>", true)], false);
        let t = Tokenizer::from_json(&json).unwrap();
        let long = t.token_to_id("<a><b>").unwrap();
        let short = t.token_to_id("<a>").unwrap();
        assert_eq!(t.encode("<a><b><a>"), vec![long, short]);
    }

    #[test]
    fn empty_input_and_unknown_ids() {
        let t = hello_tokenizer();
        assert!(t.encode("").is_empty());
        assert_eq!(t.decode(&[], false), "");
        // An id past the table is skipped, not a panic.
        assert_eq!(t.decode(&[9_999_999, 256 + 3], false), "hello");
        assert_eq!(t.id_to_token(9_999_999), None);
    }

    #[test]
    fn add_prefix_space_applies_to_first_chunk_only() {
        let json = byte_level_json(&[(SP, "w")], &[("<s>", true)], true);
        let t = Tokenizer::from_json(&json).unwrap();
        let ids = t.encode("w<s>w");
        let toks: Vec<&str> = ids.iter().map(|&i| t.id_to_token(i).unwrap()).collect();
        assert_eq!(toks, vec!["\u{120}w", "<s>", "w"]);
    }

    #[test]
    fn decode_bytes_exposes_partial_utf8() {
        let t = hello_tokenizer();
        let ids = t.encode("é"); // two bytes, no merges → two tokens
        assert_eq!(ids.len(), 2);
        assert_eq!(t.decode_bytes(&ids[..1], false), vec![0xC3]);
        assert_eq!(t.decode(&ids[..1], false), "\u{FFFD}");
        assert_eq!(t.decode(&ids, false), "é");
    }

    #[test]
    fn array_form_merges_are_accepted() {
        let json = byte_level_json(&[("a", "b")], &[], false).replace("\"a b\"", "[\"a\",\"b\"]");
        let t = Tokenizer::from_json(&json).unwrap();
        assert_eq!(t.encode("ab"), vec![256]);
    }

    fn metaspace_json(byte_fallback: bool) -> String {
        // ids: 0 <unk>, 1 ▁, 2 h, 3 i, 4 ▁h, 5 ▁hi, 6 <0xC3>, 7 <0xA9>, 8 t
        format!(
            "{{\"pre_tokenizer\":{{\"type\":\"Metaspace\",\"replacement\":\"\u{2581}\",\"prepend_scheme\":\"always\"}},\"model\":{{\"type\":\"BPE\",\"unk_token\":\"<unk>\",\"byte_fallback\":{byte_fallback},\"vocab\":{{\"<unk>\":0,\"\u{2581}\":1,\"h\":2,\"i\":3,\"\u{2581}h\":4,\"\u{2581}hi\":5,\"<0xC3>\":6,\"<0xA9>\":7,\"t\":8}},\"merges\":[\"\u{2581} h\",\"\u{2581}h i\"]}}}}"
        )
    }

    #[test]
    fn metaspace_encode_decode() {
        let t = Tokenizer::from_json(&metaspace_json(false)).unwrap();
        assert_eq!(t.encode("hi hi"), vec![5, 5]);
        assert_eq!(t.decode(&[5, 5], false), "hi hi");
        // Unknown character → <unk> when byte fallback is off.
        assert_eq!(t.encode("hé"), vec![4, 0]);
    }

    #[test]
    fn metaspace_byte_fallback() {
        let t = Tokenizer::from_json(&metaspace_json(true)).unwrap();
        let ids = t.encode("hét");
        assert_eq!(ids, vec![4, 6, 7, 8]);
        assert_eq!(t.decode(&ids, false), "hét");
    }

    /// The textbook merge loop this module used before `merge` became
    /// heap-driven: one full scan per merge. Kept as the reference the
    /// fast version must agree with.
    fn merge_reference(t: &Tokenizer, symbols: &mut Vec<u32>) {
        while symbols.len() > 1 {
            let mut best: Option<(u32, u32, (u32, u32))> = None;
            for w in symbols.windows(2) {
                if let Some(&(rank, merged)) = t.merges.get(&(w[0], w[1])) {
                    if best.is_none_or(|(r, _, _)| rank < r) {
                        best = Some((rank, merged, (w[0], w[1])));
                    }
                }
            }
            let Some((_, merged, pair)) = best else {
                break;
            };
            let mut write = 0;
            let mut read = 0;
            while read < symbols.len() {
                if read + 1 < symbols.len()
                    && symbols[read] == pair.0
                    && symbols[read + 1] == pair.1
                {
                    symbols[write] = merged;
                    read += 2;
                } else {
                    symbols[write] = symbols[read];
                    read += 1;
                }
                write += 1;
            }
            symbols.truncate(write);
        }
    }

    /// A small deterministic generator for test inputs.
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as usize) % n
        }
    }

    /// `count` distinct merges over `alphabet`, each joining two tokens
    /// that already exist, in a random order of ranks.
    fn random_merges(rng: &mut Lcg, alphabet: &str, count: usize) -> Vec<(String, String)> {
        let mut tokens: Vec<String> = alphabet.chars().map(String::from).collect();
        let mut merges = Vec::new();
        let mut attempts = 0;
        while merges.len() < count && attempts < count * 50 {
            attempts += 1;
            let l = tokens[rng.below(tokens.len())].clone();
            let r = tokens[rng.below(tokens.len())].clone();
            let joined = format!("{l}{r}");
            if joined.len() <= 6 && !tokens.contains(&joined) {
                tokens.push(joined);
                merges.push((l, r));
            }
        }
        merges
    }

    #[test]
    fn merge_matches_the_reference_procedure() {
        let mut rng = Lcg(0x5EED);
        let mut compared = 0;
        for (alphabet, count) in [("ab", 6), ("abc", 20), ("abcd", 60), ("abcdefgh", 300)] {
            for _ in 0..4 {
                let owned = random_merges(&mut rng, alphabet, count);
                let merges: Vec<(&str, &str)> = owned
                    .iter()
                    .map(|(l, r)| (l.as_str(), r.as_str()))
                    .collect();
                let t = Tokenizer::from_json(&byte_level_json(&merges, &[], false)).unwrap();
                assert_eq!(t.merges.len(), merges.len());
                let letters: Vec<u32> = alphabet.bytes().map(u32::from).collect();
                // Any token may start a piece, merged ones included.
                let mut any = letters.clone();
                any.extend(256..256 + merges.len() as u32);
                for len in (0..40).chain([64, 97, 200, 513]) {
                    for pool in [&letters, &any] {
                        let input: Vec<u32> =
                            (0..len).map(|_| pool[rng.below(pool.len())]).collect();
                        let mut expected = input.clone();
                        merge_reference(&t, &mut expected);
                        let mut got = input.clone();
                        t.merge(&mut got);
                        assert_eq!(got, expected, "alphabet {alphabet:?}, input {input:?}");
                        compared += 1;
                    }
                }
                // Runs of one letter: overlapping occurrences of a pair.
                for len in 1..24 {
                    let input = alloc::vec![letters[0]; len];
                    let mut expected = input.clone();
                    merge_reference(&t, &mut expected);
                    let mut got = input;
                    t.merge(&mut got);
                    assert_eq!(got, expected);
                }
            }
        }
        assert!(compared > 1000);

        // Through `encode`, on the hand-written vocabulary.
        let t = hello_tokenizer();
        for text in ["hello world", "hellohello worldwor", "llllll", "ororor wo"] {
            let mut expected = Vec::new();
            for piece in gpt2_split(text) {
                let mut symbols: Vec<u32> = piece.bytes().map(u32::from).collect();
                merge_reference(&t, &mut symbols);
                expected.extend(symbols);
            }
            assert_eq!(t.encode(text), expected, "{text:?}");
        }
    }

    #[test]
    fn merge_matches_the_reference_when_ids_are_shared() {
        // A hostile file may give two tokens one id, so that a merge
        // result is again half of the same pair.
        let json = r#"{"model":{"type":"BPE","vocab":{"a":0,"aa":0,"b":1,"ab":2,"abb":1},
            "merges":["a a","a b","ab b"]}}"#;
        let t = Tokenizer::from_json(json).unwrap();
        let mut rng = Lcg(7);
        for len in 0..60 {
            for _ in 0..8 {
                let input: Vec<u32> = (0..len).map(|_| rng.below(3) as u32).collect();
                let mut expected = input.clone();
                merge_reference(&t, &mut expected);
                let mut got = input.clone();
                t.merge(&mut got);
                assert_eq!(got, expected, "{input:?}");
            }
        }
    }

    #[test]
    fn long_letter_run_encodes_in_near_linear_time() {
        extern crate std;

        // Every pair of lowercase letters merges, and 3,000 pairs of
        // those merge again, so thousands of distinct merges fire in
        // one piece: one scan of the piece per merge would take minutes.
        let mut rng = Lcg(42);
        let letters: Vec<String> = (b'a'..=b'z').map(|b| String::from(b as char)).collect();
        let mut owned: Vec<(String, String)> = Vec::new();
        for l in &letters {
            for r in &letters {
                owned.push((l.clone(), r.clone()));
            }
        }
        let mut seen = alloc::collections::BTreeSet::new();
        while seen.len() < 3000 {
            let l = rng.below(676);
            let r = rng.below(676);
            if seen.insert((l, r)) {
                let left = format!("{}{}", owned[l].0, owned[l].1);
                let right = format!("{}{}", owned[r].0, owned[r].1);
                owned.push((left, right));
            }
        }
        let merges: Vec<(&str, &str)> = owned
            .iter()
            .map(|(l, r)| (l.as_str(), r.as_str()))
            .collect();
        let t = Tokenizer::from_json(&byte_level_json(&merges, &[], false)).unwrap();

        let text: String = (0..200_000)
            .map(|_| (b'a' + rng.below(26) as u8) as char)
            .collect();
        let started = std::time::Instant::now();
        let ids = t.encode(&text);
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(10),
            "encoding a 200,000-letter run took {elapsed:?}"
        );
        // One piece, most letters merged into a pair or a quadruple.
        assert!(ids.len() >= 50_000 && ids.len() < 150_000, "{}", ids.len());
        assert_eq!(t.decode(&ids, false), text);

        // The same ids as the reference procedure, on a prefix short
        // enough for it.
        let prefix = &text[..3000];
        let mut expected: Vec<u32> = prefix.bytes().map(u32::from).collect();
        merge_reference(&t, &mut expected);
        assert_eq!(t.encode(prefix), expected);
    }

    #[test]
    fn guarded_ranges_do_not_match_added_tokens() {
        let t = hello_tokenizer();
        let bos = t.token_to_id("<|bos|>").unwrap();
        let eos = t.token_to_id("<|eos|>").unwrap();
        let extra = t.token_to_id("<extra>").unwrap();
        let text = "<|bos|>hello<|eos|><extra><|eos|>";
        // No range: the same as `encode`.
        assert_eq!(t.encode_guarded(text, &[]), t.encode(text));
        assert_eq!(t.encode(text), vec![bos, 256 + 3, eos, extra, eos]);

        // "hello<|eos|><extra>" is content: only the outer markers match.
        let ids = t.encode_guarded(text, &[7..26]);
        assert_eq!(ids.first(), Some(&bos));
        assert_eq!(ids.last(), Some(&eos));
        let inner = &ids[1..ids.len() - 1];
        assert!(inner.iter().all(|&id| !t.is_special(id) && id != extra));
        assert_eq!(inner[0], 256 + 3);
        // The text is unchanged, only its tokenization differs.
        assert_eq!(t.decode(&ids, false), text);
        // Guarded bytes are tokenized exactly as ordinary text is.
        assert_eq!(inner, t.encode_guarded("hello<|eos|><extra>", &[0..19]));

        // A single guarded byte anywhere in a match is enough.
        for at in 0..7 {
            let ids = t.encode_guarded("<|bos|>", &[at..at + 1]);
            assert!(!ids.contains(&bos), "byte {at}");
            assert_eq!(t.decode(&ids, false), "<|bos|>");
        }
        // A range that only touches a match does not block it.
        assert_eq!(t.encode_guarded("<|bos|>x", &[7..8]), vec![bos, 120]);
        assert_eq!(t.encode_guarded("x<|bos|>", &[0..1]), vec![120, bos]);
        // Empty and out-of-range ranges are harmless.
        assert_eq!(t.encode_guarded("<|bos|>", &[3..3, 50..90]), vec![bos]);
    }

    #[test]
    fn guarded_match_falls_back_to_a_shorter_added_token() {
        let json = byte_level_json(&[], &[("<a>", true), ("<a><b>", true)], false);
        let t = Tokenizer::from_json(&json).unwrap();
        let long = t.token_to_id("<a><b>").unwrap();
        let short = t.token_to_id("<a>").unwrap();
        // Template text "<a>" followed by content "<b>": the template's
        // own marker still matches, the longer token does not.
        let ids = t.encode_guarded("<a><b>", &[3..6]);
        assert_eq!(ids[0], short);
        assert!(!ids.contains(&long));
        assert_eq!(t.decode(&ids, false), "<a><b>");
    }

    #[test]
    fn guarded_encoding_keeps_the_prefix_rules() {
        // Byte-level `add_prefix_space`.
        let json = byte_level_json(&[(SP, "w")], &[("<s>", true)], true);
        let t = Tokenizer::from_json(&json).unwrap();
        assert_eq!(t.encode_guarded("w<s>w", &[0..1]), t.encode("w<s>w"));
        let toks: Vec<&str> = t
            .encode_guarded("w<s>w", &[1..4])
            .iter()
            .map(|&i| t.id_to_token(i).unwrap())
            .collect();
        assert_eq!(toks, vec!["\u{120}w", "<", "s", ">", "w"]);
        // Metaspace prepending.
        let t = Tokenizer::from_json(&metaspace_json(false)).unwrap();
        assert_eq!(t.encode_guarded("hi hi", &[0..5]), vec![5, 5]);
    }

    #[test]
    fn decoding_in_pieces_keeps_word_boundaries() {
        let t = Tokenizer::from_json(&metaspace_json(false)).unwrap();
        // One call for the whole sequence: the first marker is dropped.
        assert_eq!(t.decode_bytes(&[5, 5, 5], false), b"hi hi hi");
        // Not at the start: the marker is a space between words.
        assert_eq!(t.decode_bytes_at(&[5], false, false), b" hi");
        assert_eq!(t.decode_bytes_at(&[5], false, true), b"hi");
        let mut bytes = Vec::new();
        for id in [5, 2, 5, 1, 5] {
            let piece = t.decode_bytes_at(&[id], false, bytes.is_empty());
            bytes.extend_from_slice(&piece);
        }
        assert_eq!(bytes, t.decode_bytes(&[5, 2, 5, 1, 5], false));
        assert_eq!(bytes, b"hih hi  hi");
        // Byte-level tokenizers have no marker to drop.
        let t = hello_tokenizer();
        let ids = t.encode(" hello");
        assert_eq!(t.decode_bytes_at(&ids, false, true), b" hello");
    }

    #[test]
    fn ignore_merges_emits_a_vocabulary_piece_directly() {
        // "abc" is in the vocabulary but the merges only reach "ab" + "c".
        let build = |flag: &str| {
            let json = byte_level_json(&[("a", "b")], &[], false)
                .replace("\"merges\":", &format!("{flag}\"merges\":"))
                .replace("\"vocab\":{", "\"vocab\":{\"abc\":300,\"\u{120}abc\":301,");
            Tokenizer::from_json(&json).unwrap()
        };
        let merged = build("");
        assert_eq!(merged.encode("abc"), vec![256, u32::from(b'c')]);
        assert_eq!(
            build("\"ignore_merges\":false,").encode("abc"),
            merged.encode("abc")
        );

        let direct = build("\"ignore_merges\":true,");
        assert_eq!(direct.encode("abc"), vec![300]);
        // Per pre-tokenized piece, leading space included.
        assert_eq!(direct.encode("abc abc"), vec![300, 301]);
        // A piece that is not in the vocabulary still goes through BPE.
        assert_eq!(direct.encode("abcab"), vec![256, u32::from(b'c'), 256]);
        assert_eq!(
            direct.decode(&direct.encode("abc abcab"), false),
            "abc abcab"
        );

        // Character-level (Metaspace) pieces too: "▁hi" is reachable by
        // merges here, "▁hit" is only a vocabulary entry.
        let json = metaspace_json(false)
            .replace("\"merges\":", "\"ignore_merges\":true,\"merges\":")
            .replace("\"t\":8", "\"t\":8,\"\u{2581}hit\":9");
        let t = Tokenizer::from_json(&json).unwrap();
        assert_eq!(t.encode("hit hi"), vec![9, 5]);
        let json = metaspace_json(false).replace("\"t\":8", "\"t\":8,\"\u{2581}hit\":9");
        assert_eq!(
            Tokenizer::from_json(&json).unwrap().encode("hit"),
            vec![5, 8]
        );
    }

    #[test]
    fn load_errors_are_specific() {
        assert!(matches!(
            Tokenizer::from_json("{"),
            Err(TokenizerError::InvalidJson(_))
        ));
        assert!(matches!(
            Tokenizer::from_json("{}"),
            Err(TokenizerError::InvalidFormat(_))
        ));
        assert!(matches!(
            Tokenizer::from_json(r#"{"model":{"type":"Unigram","vocab":{}}}"#),
            Err(TokenizerError::UnsupportedModel(_))
        ));
        assert!(matches!(
            Tokenizer::from_json(r#"{"model":{"type":"BPE","vocab":{"a":-1}}}"#),
            Err(TokenizerError::InvalidFormat(_))
        ));
        assert!(matches!(
            Tokenizer::from_json(r#"{"model":{"type":"BPE","vocab":{"a":4000000000}}}"#),
            Err(TokenizerError::InvalidFormat(_))
        ));
    }

    #[test]
    fn a_watcher_is_called_during_every_part_and_can_end_it() {
        // Parsing sees each token and each merge, and then come three more
        // passes: vocabulary, ids, merges.
        let n = 5 * WATCH_EVERY;
        let vocab: Vec<String> = (0..n).map(|i| format!("\"t{i}\":{i}")).collect();
        let merges = vec!["\"t1 t2\""; n];
        let mut vocab = vocab.join(",");
        vocab.push_str(&format!(",\"t1t2\":{n}"));
        let json = format!(
            "{{\"model\":{{\"type\":\"BPE\",\"vocab\":{{{vocab}}},\"merges\":[{}]}}}}",
            merges.join(",")
        );
        let mut calls = 0;
        let load = |go_on: &mut dyn FnMut() -> bool| Tokenizer::from_json_watched(&json, go_on);
        let watched = load(&mut || {
            calls += 1;
            true
        })
        .unwrap();
        assert_eq!(watched.vocab_size(), n + 1);
        assert_eq!(calls, 5 * n / WATCH_EVERY);
        for end in 1..=calls {
            let mut calls = 0;
            let result = load(&mut || {
                calls += 1;
                calls < end
            });
            assert_eq!(result.err(), Some(TokenizerError::Cancelled), "{end}");
            assert_eq!(calls, end);
        }
    }

    #[test]
    fn vocab_size_counts_added_tokens() {
        let t = hello_tokenizer();
        assert_eq!(t.vocab_size(), 256 + 6 + 3);
    }
}
