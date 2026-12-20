// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Chat API translation layer.
//!
//! Both wire formats — OpenAI Chat Completions and Anthropic Messages —
//! are parsed into one internal [`ChatRequest`], run through the same
//! generation path, and serialised back from one [`ChatResponse`]. The
//! text machinery (tokenizer, prompt templates, sampling, generation
//! loop) lives in `smallaios_onnx_rt::llm`; this module is only the HTTP
//! and JSON side.
//!
//! See `openspec/changes/llm-api-translation-v1/design.md`.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use smallaios_onnx_rt::llm::{
    ChatMessage, ChatRole, DecoderError, FinishReason, GenerationConfig, GenerationLoop,
    GenerationOutput, OnnxDecoder, PromptTemplate, SamplingParams, TemplateKind, Tokenizer,
};
use smallaios_onnx_rt::session::Session;

use crate::json::JsonValue;

/// Tokens generated when an OpenAI request names no limit.
pub const DEFAULT_MAX_TOKENS: usize = 256;

/// Upper bound on `max_tokens`, so one request cannot hold the
/// single-threaded server indefinitely.
pub const MAX_TOKENS_LIMIT: usize = 8192;

// ---------------------------------------------------------------------------
// Internal request / response
// ---------------------------------------------------------------------------

/// A chat request, independent of the wire format it arrived in.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    /// Name of the model to run.
    pub model: String,
    /// Conversation so far, system messages included.
    pub messages: Vec<ChatMessage>,
    /// Maximum number of tokens to generate.
    pub max_tokens: usize,
    /// Sampling temperature; `0` selects greedy decoding.
    pub temperature: f32,
    /// Nucleus sampling threshold; `1` disables it.
    pub top_p: f32,
    /// Top-k filter; `0` disables it.
    pub top_k: usize,
    /// Seed for reproducible sampling.
    pub seed: Option<u64>,
    /// Strings that end generation.
    pub stop_sequences: Vec<String>,
    /// Whether the client asked for a streamed response.
    pub stream: bool,
}

/// Token counts for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenUsage {
    /// Tokens in the rendered prompt.
    pub prompt_tokens: usize,
    /// Tokens the model produced.
    pub completion_tokens: usize,
}

/// A chat response, independent of the wire format it leaves in.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatResponse {
    /// Unique suffix for the response id.
    pub id: u64,
    /// Seconds since the Unix epoch.
    pub created: u64,
    /// Model that produced the response.
    pub model: String,
    /// Generated assistant text.
    pub content: String,
    /// Why generation ended.
    pub finish_reason: FinishReason,
    /// The stop sequence that ended generation, if one did.
    pub stop_sequence: Option<String>,
    /// Token accounting.
    pub usage: TokenUsage,
}

/// A request that cannot be served, with the HTTP status to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatError {
    /// HTTP status code.
    pub status: u16,
    /// Human-readable explanation.
    pub message: String,
}

impl ChatError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            message: message.into(),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            status: 404,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: 500,
            message: message.into(),
        }
    }

    /// The error category both APIs use for this status.
    fn kind(&self) -> &'static str {
        match self.status {
            404 => "not_found_error",
            400..=499 => "invalid_request_error",
            _ => "api_error",
        }
    }

    /// OpenAI error body: `{"error":{"message":…,"type":…}}`.
    pub fn to_openai_json(&self) -> String {
        object(vec![(
            "error",
            object(vec![
                ("message", string(&self.message)),
                ("type", string(self.kind())),
            ]),
        )])
        .serialize()
    }

    /// Anthropic error body: `{"type":"error","error":{"type":…,"message":…}}`.
    pub fn to_anthropic_json(&self) -> String {
        object(vec![
            ("type", string("error")),
            (
                "error",
                object(vec![
                    ("type", string(self.kind())),
                    ("message", string(&self.message)),
                ]),
            ),
        ])
        .serialize()
    }
}

// ---------------------------------------------------------------------------
// JSON helpers
// ---------------------------------------------------------------------------

fn object(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn string(s: &str) -> JsonValue {
    JsonValue::String(s.to_string())
}

fn number(n: usize) -> JsonValue {
    JsonValue::Number(n as f64)
}

fn parse_body(body: &str) -> Result<JsonValue, ChatError> {
    let json = JsonValue::parse(body)
        .map_err(|e| ChatError::bad_request(format!("invalid JSON: {}", e)))?;
    if json.as_object().is_none() {
        return Err(ChatError::bad_request("request body must be a JSON object"));
    }
    Ok(json)
}

fn required_str<'a>(json: &'a JsonValue, key: &str) -> Result<&'a str, ChatError> {
    match json.get(key) {
        Some(JsonValue::String(s)) if !s.is_empty() => Ok(s),
        Some(JsonValue::String(_)) => Err(ChatError::bad_request(format!(
            "'{}' must not be empty",
            key
        ))),
        Some(_) => Err(ChatError::bad_request(format!(
            "'{}' must be a string",
            key
        ))),
        None => Err(ChatError::bad_request(format!("missing '{}' field", key))),
    }
}

/// Reads an optional number, treating an explicit `null` as absent.
fn optional_number(json: &JsonValue, key: &str) -> Result<Option<f64>, ChatError> {
    match json.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Number(n)) if n.is_finite() => Ok(Some(*n)),
        Some(_) => Err(ChatError::bad_request(format!(
            "'{}' must be a number",
            key
        ))),
    }
}

/// Reads an optional non-negative integer.
fn optional_count(json: &JsonValue, key: &str) -> Result<Option<usize>, ChatError> {
    match optional_number(json, key)? {
        None => Ok(None),
        Some(n) if n >= 0.0 && n.fract() == 0.0 && n <= u32::MAX as f64 => Ok(Some(n as usize)),
        Some(_) => Err(ChatError::bad_request(format!(
            "'{}' must be a non-negative integer",
            key
        ))),
    }
}

fn optional_bool(json: &JsonValue, key: &str) -> Result<bool, ChatError> {
    match json.get(key) {
        None | Some(JsonValue::Null) => Ok(false),
        Some(JsonValue::Bool(b)) => Ok(*b),
        Some(_) => Err(ChatError::bad_request(format!(
            "'{}' must be a boolean",
            key
        ))),
    }
}

fn temperature(json: &JsonValue, max: f64) -> Result<f32, ChatError> {
    match optional_number(json, "temperature")? {
        None => Ok(1.0),
        Some(t) if (0.0..=max).contains(&t) => Ok(t as f32),
        Some(_) => Err(ChatError::bad_request(format!(
            "'temperature' must be between 0 and {}",
            max
        ))),
    }
}

fn top_p(json: &JsonValue) -> Result<f32, ChatError> {
    match optional_number(json, "top_p")? {
        None => Ok(1.0),
        Some(p) if p > 0.0 && p <= 1.0 => Ok(p as f32),
        Some(_) => Err(ChatError::bad_request(
            "'top_p' must be greater than 0 and at most 1",
        )),
    }
}

fn max_tokens(value: usize) -> Result<usize, ChatError> {
    if value == 0 || value > MAX_TOKENS_LIMIT {
        return Err(ChatError::bad_request(format!(
            "'max_tokens' must be between 1 and {}",
            MAX_TOKENS_LIMIT
        )));
    }
    Ok(value)
}

/// Reads a list of strings; `key` may hold one string or an array.
fn string_list(json: &JsonValue, key: &str) -> Result<Vec<String>, ChatError> {
    let invalid =
        || ChatError::bad_request(format!("'{}' must be a string or an array of strings", key));
    let list = match json.get(key) {
        None | Some(JsonValue::Null) => Vec::new(),
        Some(JsonValue::String(s)) => vec![s.clone()],
        Some(JsonValue::Array(items)) => items
            .iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(invalid))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(invalid()),
    };
    if list.iter().any(String::is_empty) {
        return Err(ChatError::bad_request(format!(
            "'{}' entries must not be empty",
            key
        )));
    }
    Ok(list)
}

/// Extracts message text from a string or an array of `text` parts.
///
/// Both APIs allow `content` to be either. Parts of any other type
/// (images, tool calls) are rejected: silently dropping them would
/// answer a different question from the one asked.
fn content_text(content: &JsonValue, what: &str) -> Result<String, ChatError> {
    match content {
        JsonValue::String(s) => Ok(s.clone()),
        JsonValue::Array(parts) => {
            let mut text = String::new();
            for part in parts {
                match part.get("type").and_then(JsonValue::as_str) {
                    Some("text") => match part.get("text").and_then(JsonValue::as_str) {
                        Some(t) => text.push_str(t),
                        None => {
                            return Err(ChatError::bad_request(format!(
                                "{}: text part has no 'text' string",
                                what
                            )))
                        }
                    },
                    Some(other) => {
                        return Err(ChatError::bad_request(format!(
                            "{}: content type '{}' is not supported, only 'text'",
                            what, other
                        )))
                    }
                    None => {
                        return Err(ChatError::bad_request(format!(
                            "{}: content part has no 'type'",
                            what
                        )))
                    }
                }
            }
            Ok(text)
        }
        _ => Err(ChatError::bad_request(format!(
            "{}: 'content' must be a string or an array of parts",
            what
        ))),
    }
}

fn message_list(json: &JsonValue) -> Result<&[JsonValue], ChatError> {
    match json.get("messages") {
        Some(JsonValue::Array(items)) if !items.is_empty() => Ok(items),
        Some(JsonValue::Array(_)) => Err(ChatError::bad_request("'messages' must not be empty")),
        Some(_) => Err(ChatError::bad_request("'messages' must be an array")),
        None => Err(ChatError::bad_request("missing 'messages' field")),
    }
}

fn message_parts(item: &JsonValue, index: usize) -> Result<(&str, String), ChatError> {
    let what = format!("messages[{}]", index);
    let role = item
        .get("role")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| ChatError::bad_request(format!("{}: missing 'role'", what)))?;
    let content = item
        .get("content")
        .ok_or_else(|| ChatError::bad_request(format!("{}: missing 'content'", what)))?;
    Ok((role, content_text(content, &what)?))
}

/// Rejects fields that change what the response must contain and that
/// this server does not implement.
fn reject_unsupported(json: &JsonValue, keys: &[&str]) -> Result<(), ChatError> {
    for key in keys {
        match json.get(key) {
            None | Some(JsonValue::Null) => {}
            Some(JsonValue::Array(a)) if a.is_empty() => {}
            Some(_) => {
                return Err(ChatError::bad_request(format!(
                    "'{}' is not supported",
                    key
                )))
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Wire formats
// ---------------------------------------------------------------------------

impl ChatRequest {
    /// Parses an OpenAI Chat Completions request body.
    pub fn from_openai_json(body: &str) -> Result<Self, ChatError> {
        let json = parse_body(body)?;
        reject_unsupported(&json, &["tools", "functions", "response_format"])?;
        if let Some(n) = optional_count(&json, "n")? {
            if n != 1 {
                return Err(ChatError::bad_request("'n' must be 1"));
            }
        }

        let mut messages = Vec::new();
        for (index, item) in message_list(&json)?.iter().enumerate() {
            let (role, content) = message_parts(item, index)?;
            let role = match role {
                // `developer` is the newer name for the system role.
                "system" | "developer" => ChatRole::System,
                "user" => ChatRole::User,
                "assistant" => ChatRole::Assistant,
                other => {
                    return Err(ChatError::bad_request(format!(
                        "messages[{}]: unsupported role '{}'",
                        index, other
                    )))
                }
            };
            messages.push(ChatMessage::new(role, &content));
        }

        // `max_completion_tokens` supersedes `max_tokens` in the OpenAI API.
        let limit = match optional_count(&json, "max_completion_tokens")? {
            Some(n) => Some(n),
            None => optional_count(&json, "max_tokens")?,
        };

        Ok(ChatRequest {
            model: required_str(&json, "model")?.to_string(),
            messages,
            max_tokens: max_tokens(limit.unwrap_or(DEFAULT_MAX_TOKENS))?,
            temperature: temperature(&json, 2.0)?,
            top_p: top_p(&json)?,
            top_k: optional_count(&json, "top_k")?.unwrap_or(0),
            seed: optional_count(&json, "seed")?.map(|s| s as u64),
            stop_sequences: string_list(&json, "stop")?,
            stream: optional_bool(&json, "stream")?,
        })
    }

    /// Parses an Anthropic Messages request body.
    ///
    /// The top-level `system` field becomes a leading system message.
    pub fn from_anthropic_json(body: &str) -> Result<Self, ChatError> {
        let json = parse_body(body)?;
        reject_unsupported(&json, &["tools", "thinking"])?;

        let mut messages = Vec::new();
        match json.get("system") {
            None | Some(JsonValue::Null) => {}
            Some(system) => {
                let text = content_text(system, "system")?;
                if !text.is_empty() {
                    messages.push(ChatMessage::new(ChatRole::System, &text));
                }
            }
        }
        for (index, item) in message_list(&json)?.iter().enumerate() {
            let (role, content) = message_parts(item, index)?;
            let role = match role {
                "user" => ChatRole::User,
                "assistant" => ChatRole::Assistant,
                other => {
                    return Err(ChatError::bad_request(format!(
                        "messages[{}]: unsupported role '{}', use 'user' or 'assistant'",
                        index, other
                    )))
                }
            };
            messages.push(ChatMessage::new(role, &content));
        }

        let limit = optional_count(&json, "max_tokens")?
            .ok_or_else(|| ChatError::bad_request("missing 'max_tokens' field"))?;

        Ok(ChatRequest {
            model: required_str(&json, "model")?.to_string(),
            messages,
            max_tokens: max_tokens(limit)?,
            temperature: temperature(&json, 1.0)?,
            top_p: top_p(&json)?,
            top_k: optional_count(&json, "top_k")?.unwrap_or(0),
            seed: None,
            stop_sequences: string_list(&json, "stop_sequences")?,
            stream: optional_bool(&json, "stream")?,
        })
    }
}

impl ChatResponse {
    /// Serialises to the OpenAI Chat Completions response format.
    pub fn to_openai_json(&self) -> String {
        let finish_reason = match self.finish_reason {
            FinishReason::Stop | FinishReason::StopSequence => "stop",
            FinishReason::MaxTokens => "length",
        };
        object(vec![
            ("id", string(&format!("chatcmpl-{}", self.id))),
            ("object", string("chat.completion")),
            ("created", JsonValue::Number(self.created as f64)),
            ("model", string(&self.model)),
            (
                "choices",
                JsonValue::Array(vec![object(vec![
                    ("index", number(0)),
                    (
                        "message",
                        object(vec![
                            ("role", string("assistant")),
                            ("content", string(&self.content)),
                        ]),
                    ),
                    ("finish_reason", string(finish_reason)),
                ])]),
            ),
            (
                "usage",
                object(vec![
                    ("prompt_tokens", number(self.usage.prompt_tokens)),
                    ("completion_tokens", number(self.usage.completion_tokens)),
                    (
                        "total_tokens",
                        number(self.usage.prompt_tokens + self.usage.completion_tokens),
                    ),
                ]),
            ),
        ])
        .serialize()
    }

    /// Serialises to the Anthropic Messages response format.
    pub fn to_anthropic_json(&self) -> String {
        let stop_reason = match self.finish_reason {
            FinishReason::Stop => "end_turn",
            FinishReason::MaxTokens => "max_tokens",
            FinishReason::StopSequence => "stop_sequence",
        };
        let stop_sequence = match &self.stop_sequence {
            Some(s) => string(s),
            None => JsonValue::Null,
        };
        object(vec![
            ("id", string(&format!("msg_{}", self.id))),
            ("type", string("message")),
            ("role", string("assistant")),
            ("model", string(&self.model)),
            (
                "content",
                JsonValue::Array(vec![object(vec![
                    ("type", string("text")),
                    ("text", string(&self.content)),
                ])]),
            ),
            ("stop_reason", string(stop_reason)),
            ("stop_sequence", stop_sequence),
            (
                "usage",
                object(vec![
                    ("input_tokens", number(self.usage.prompt_tokens)),
                    ("output_tokens", number(self.usage.completion_tokens)),
                ]),
            ),
        ])
        .serialize()
    }
}

// ---------------------------------------------------------------------------
// Chat-capable models
// ---------------------------------------------------------------------------

/// Something that can turn prompt tokens into generated text.
///
/// One implementation wraps an ONNX session; the CPU safetensors session
/// from `granite-cpu-inference-v1` adds another.
pub trait ChatBackend: Send + Sync {
    /// Runs one generation request.
    fn generate(
        &self,
        tokenizer: &Tokenizer,
        prompt_tokens: &[u32],
        config: &GenerationConfig,
    ) -> Result<GenerationOutput, DecoderError>;
}

/// [`ChatBackend`] over a session in the shared HTTP session map.
pub struct OnnxChatBackend {
    sessions: Arc<BTreeMap<String, Session>>,
    name: String,
}

impl OnnxChatBackend {
    /// Uses the session registered under `name`.
    pub fn new(sessions: Arc<BTreeMap<String, Session>>, name: &str) -> Self {
        Self {
            sessions,
            name: name.to_string(),
        }
    }
}

impl ChatBackend for OnnxChatBackend {
    fn generate(
        &self,
        tokenizer: &Tokenizer,
        prompt_tokens: &[u32],
        config: &GenerationConfig,
    ) -> Result<GenerationOutput, DecoderError> {
        let session = self.sessions.get(&self.name).ok_or_else(|| {
            DecoderError::Backend(format!("session '{}' is not loaded", self.name))
        })?;
        let mut decoder = OnnxDecoder::new(session)?;
        GenerationLoop::new(&mut decoder, tokenizer).generate(prompt_tokens, config, &mut |_| {})
    }
}

/// A model that can serve chat requests: weights plus the text side.
pub struct ChatModel {
    /// Text ↔ token conversion for this model.
    pub tokenizer: Tokenizer,
    /// How conversations are laid out for this model.
    pub template: PromptTemplate,
    /// Token ids that end the assistant turn.
    pub eos_token_ids: Vec<u32>,
    /// The model itself.
    pub backend: Box<dyn ChatBackend>,
}

impl ChatModel {
    /// Bundles a backend with its tokenizer and template. End-of-turn
    /// token ids are the template's stop tokens that exist in the
    /// vocabulary.
    pub fn new(
        tokenizer: Tokenizer,
        template: PromptTemplate,
        backend: Box<dyn ChatBackend>,
    ) -> Self {
        let eos_token_ids = template
            .stop_tokens
            .iter()
            .filter_map(|t| tokenizer.token_to_id(t))
            .collect();
        Self {
            tokenizer,
            template,
            eos_token_ids,
            backend,
        }
    }
}

impl ChatModel {
    /// Also end the turn on `id` (for example the end-of-sequence id
    /// from a model's `config.json`).
    pub fn with_eos_token(mut self, id: u32) -> Self {
        if !self.eos_token_ids.contains(&id) {
            self.eos_token_ids.push(id);
        }
        self
    }
}

/// [`ChatBackend`] over a CPU safetensors decoder session.
///
/// The session owns its key/value cache, so requests take turns.
#[cfg(feature = "safetensors")]
pub struct CpuChatBackend {
    session: std::sync::Mutex<smallaios_onnx_rt::model_loader::CpuDecoderSession>,
}

#[cfg(feature = "safetensors")]
impl CpuChatBackend {
    /// Wraps a loaded session.
    pub fn new(session: smallaios_onnx_rt::model_loader::CpuDecoderSession) -> Self {
        Self {
            session: std::sync::Mutex::new(session),
        }
    }
}

#[cfg(feature = "safetensors")]
impl ChatBackend for CpuChatBackend {
    fn generate(
        &self,
        tokenizer: &Tokenizer,
        prompt_tokens: &[u32],
        config: &GenerationConfig,
    ) -> Result<GenerationOutput, DecoderError> {
        // A request that panicked mid-generation leaves a cache the
        // next prefill resets, so a poisoned lock is still usable.
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        GenerationLoop::new(&mut *session, tokenizer).generate(prompt_tokens, config, &mut |_| {})
    }
}

/// Loads a safetensors model directory as a CPU chat model.
///
/// The directory must hold the weights, `config.json` and
/// `tokenizer.json`. Returns the reason when any of them is missing or
/// unsupported.
#[cfg(feature = "safetensors")]
pub fn load_cpu_chat_model(dir: &Path, model_name: &str) -> Result<ChatModel, String> {
    use smallaios_onnx_rt::model_loader::CpuDecoderSession;

    let session = CpuDecoderSession::open(dir).map_err(|e| e.to_string())?;
    let eos = session.eos_token_id();
    // Every architecture the CPU session supports is Granite today.
    let (tokenizer, template) = load_text_side(dir, model_name, Some(TemplateKind::Granite))?
        .ok_or_else(|| format!("{}: no tokenizer.json", dir.display()))?;
    if tokenizer.vocab_size() > session.vocab_size() {
        return Err(format!(
            "tokenizer has {} tokens but the model's vocabulary is {}",
            tokenizer.vocab_size(),
            session.vocab_size()
        ));
    }
    let model = ChatModel::new(tokenizer, template, Box::new(CpuChatBackend::new(session)));
    Ok(match eos {
        Some(id) => model.with_eos_token(id),
        None => model,
    })
}

/// Chat-capable models by name.
pub type ChatRegistry = BTreeMap<String, ChatModel>;

static NEXT_RESPONSE_ID: AtomicU64 = AtomicU64::new(1);

fn unix_time() -> (u64, u64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    (now.as_secs(), now.as_nanos() as u64)
}

/// Runs a chat request against the registry.
pub fn run_chat(request: &ChatRequest, registry: &ChatRegistry) -> Result<ChatResponse, ChatError> {
    let model = registry.get(&request.model).ok_or_else(|| {
        ChatError::not_found(format!(
            "model '{}' not found or has no tokenizer",
            request.model
        ))
    })?;
    if request.stream {
        return Err(ChatError::bad_request(
            "streaming is not supported yet; send 'stream': false",
        ));
    }

    let prompt = model.template.render(&request.messages);
    let prompt_tokens = model.tokenizer.encode(&prompt);
    if prompt_tokens.is_empty() {
        return Err(ChatError::bad_request("the prompt is empty"));
    }

    let (created, nanos) = unix_time();
    let config = GenerationConfig {
        max_tokens: request.max_tokens,
        eos_token_ids: model.eos_token_ids.clone(),
        stop_sequences: request.stop_sequences.clone(),
        sampling: SamplingParams {
            temperature: request.temperature,
            top_k: request.top_k,
            top_p: request.top_p,
            // Unseeded requests must differ from one another.
            seed: request.seed.unwrap_or(nanos),
        },
    };

    let output = model
        .backend
        .generate(&model.tokenizer, &prompt_tokens, &config)
        .map_err(|e| match e {
            DecoderError::ContextOverflow => {
                ChatError::bad_request("the prompt does not fit in the model's context window")
            }
            DecoderError::EmptyPrompt => ChatError::bad_request("the prompt is empty"),
            DecoderError::Backend(message) => {
                ChatError::internal(format!("generation failed: {}", message))
            }
        })?;

    Ok(ChatResponse {
        id: NEXT_RESPONSE_ID.fetch_add(1, Ordering::Relaxed),
        created,
        model: request.model.clone(),
        content: output.text,
        finish_reason: output.finish_reason,
        stop_sequence: output.stop_sequence,
        usage: TokenUsage {
            prompt_tokens: output.prompt_tokens,
            completion_tokens: output.completion_tokens,
        },
    })
}

// ---------------------------------------------------------------------------
// Loading the text side from disk
// ---------------------------------------------------------------------------

/// Where a model's text-side files may live.
///
/// For a model directory (safetensors) the files sit inside it. For a
/// single file such as `models/gpt2.onnx` they sit either next to it,
/// prefixed with the model name (`models/gpt2.tokenizer.json`), or in a
/// sibling directory named after the model (`models/gpt2/tokenizer.json`).
fn candidate_paths(model_path: &Path, model_name: &str, file: &str) -> Vec<std::path::PathBuf> {
    if model_path.is_dir() {
        return vec![model_path.join(file)];
    }
    let dir = model_path.parent().unwrap_or_else(|| Path::new("."));
    vec![
        dir.join(format!("{}.{}", model_name, file)),
        dir.join(model_name).join(file),
    ]
}

fn read_first(paths: &[std::path::PathBuf]) -> Option<(std::path::PathBuf, String)> {
    paths.iter().find_map(|p| {
        std::fs::read_to_string(p)
            .ok()
            .map(|text| (p.clone(), text))
    })
}

/// Loads the tokenizer and prompt template for a model.
///
/// Returns `Ok(None)` when the model has no `tokenizer.json`: it is then
/// a plain tensor model, served only by `/v1/inference`. A
/// `prompt_template.json` overrides the built-in template, which is
/// `architecture_template` when the caller knows the architecture and
/// otherwise chosen from the model name. Files that exist but do not
/// parse are errors.
pub fn load_text_side(
    model_path: &Path,
    model_name: &str,
    architecture_template: Option<TemplateKind>,
) -> Result<Option<(Tokenizer, PromptTemplate)>, String> {
    let Some((tokenizer_path, tokenizer_json)) =
        read_first(&candidate_paths(model_path, model_name, "tokenizer.json"))
    else {
        return Ok(None);
    };
    let tokenizer = Tokenizer::from_json(&tokenizer_json)
        .map_err(|e| format!("{}: {:?}", tokenizer_path.display(), e))?;

    let template = match read_first(&candidate_paths(
        model_path,
        model_name,
        "prompt_template.json",
    )) {
        Some((path, json)) => {
            PromptTemplate::from_json(&json).map_err(|e| format!("{}: {}", path.display(), e))?
        }
        // A template implied by the architecture is more reliable than
        // one guessed from the directory name.
        None => match architecture_template {
            Some(kind) => PromptTemplate::builtin(kind),
            None => PromptTemplate::for_model(model_name),
        },
    };
    Ok(Some((tokenizer, template)))
}

#[cfg(test)]
pub(crate) mod test_support {
    //! A tiny ONNX "language model" shared by the chat tests: five
    //! single-character tokens where each token's likeliest successor is
    //! the next one, and the fifth ends the turn.

    use super::*;
    use smallaios_onnx_rt::onnx_types::{
        GraphProto, ModelProto, NodeProto, OperatorSetIdProto, TensorProto, ValueInfoProto,
        CURRENT_IR_VERSION,
    };
    use smallaios_onnx_rt::session::SessionConfig;

    pub const TOKENIZER_JSON: &str = r#"{"model":{"type":"BPE",
        "vocab":{"a":0,"b":1,"c":2,"d":3,"<eos>":4},"merges":[]},
        "added_tokens":[{"id":4,"content":"<eos>","special":true}]}"#;

    pub const TEMPLATE_JSON: &str = r#"{"stop":["<eos>"]}"#;

    const VOCAB: usize = 5;

    pub fn successor_model() -> ModelProto {
        let mut table = vec![0.0f32; VOCAB * VOCAB];
        for t in 0..VOCAB {
            table[t * VOCAB + (t + 1) % VOCAB] = 10.0;
        }
        ModelProto {
            ir_version: CURRENT_IR_VERSION,
            opset_import: vec![OperatorSetIdProto {
                domain: String::new(),
                version: 17,
            }],
            producer_name: "test".into(),
            producer_version: "1.0".into(),
            domain: String::new(),
            model_version: 1,
            doc_string: String::new(),
            graph: Some(GraphProto {
                name: "successor".into(),
                node: vec![NodeProto {
                    op_type: "Gather".into(),
                    name: "gather".into(),
                    input: vec!["table".into(), "input_ids".into()],
                    output: vec!["logits".into()],
                    ..NodeProto::default()
                }],
                input: vec![ValueInfoProto {
                    name: "input_ids".into(),
                    elem_type: 7,
                    shape: vec![-1, -1],
                }],
                output: vec![ValueInfoProto {
                    name: "logits".into(),
                    elem_type: 1,
                    shape: vec![-1, -1, VOCAB as i64],
                }],
                initializer: vec![TensorProto {
                    dims: vec![VOCAB as i64, VOCAB as i64],
                    data_type: 1,
                    name: "table".into(),
                    float_data: table,
                    ..TensorProto::default()
                }],
            }),
        }
    }

    /// A registry with one model, `tiny`, backed by a real ONNX session.
    pub fn registry() -> ChatRegistry {
        let mut session = Session::new(SessionConfig::default()).unwrap();
        session.initialize(&successor_model()).unwrap();
        let mut sessions = BTreeMap::new();
        sessions.insert("tiny".to_string(), session);
        let sessions = Arc::new(sessions);

        let mut registry = ChatRegistry::new();
        registry.insert(
            "tiny".to_string(),
            ChatModel::new(
                Tokenizer::from_json(TOKENIZER_JSON).unwrap(),
                PromptTemplate::from_json(TEMPLATE_JSON).unwrap(),
                Box::new(OnnxChatBackend::new(sessions, "tiny")),
            ),
        );
        registry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(result: Result<ChatRequest, ChatError>) -> ChatError {
        result.expect_err("request should be rejected")
    }

    // ---- OpenAI requests ----

    #[test]
    fn openai_request_with_every_field() {
        let req = ChatRequest::from_openai_json(
            r#"{"model":"granite","messages":[
                 {"role":"system","content":"Be brief."},
                 {"role":"user","content":"Hi"},
                 {"role":"assistant","content":"Hello"},
                 {"role":"user","content":"Bye"}],
               "max_tokens":32,"temperature":0.5,"top_p":0.9,"top_k":40,
               "seed":7,"stop":["\n\n","END"],"stream":false}"#,
        )
        .unwrap();
        assert_eq!(req.model, "granite");
        assert_eq!(req.messages.len(), 4);
        assert_eq!(
            req.messages[0],
            ChatMessage::new(ChatRole::System, "Be brief.")
        );
        assert_eq!(
            req.messages[2],
            ChatMessage::new(ChatRole::Assistant, "Hello")
        );
        assert_eq!(req.max_tokens, 32);
        assert_eq!(req.temperature, 0.5);
        assert_eq!(req.top_p, 0.9);
        assert_eq!(req.top_k, 40);
        assert_eq!(req.seed, Some(7));
        assert_eq!(req.stop_sequences, vec!["\n\n", "END"]);
        assert!(!req.stream);
    }

    #[test]
    fn openai_request_defaults() {
        let req = ChatRequest::from_openai_json(
            r#"{"model":"m","messages":[{"role":"user","content":"Hi"}]}"#,
        )
        .unwrap();
        assert_eq!(req.max_tokens, DEFAULT_MAX_TOKENS);
        assert_eq!(req.temperature, 1.0);
        assert_eq!(req.top_p, 1.0);
        assert_eq!(req.top_k, 0);
        assert_eq!(req.seed, None);
        assert!(req.stop_sequences.is_empty());
        assert!(!req.stream);
    }

    #[test]
    fn openai_request_variants() {
        // A single stop string, the newer token-limit name, the developer
        // role, content as parts, and explicit nulls.
        let req = ChatRequest::from_openai_json(
            r#"{"model":"m","stop":"END","max_completion_tokens":9,"max_tokens":5,
               "temperature":null,"stream":true,"n":1,"tools":[],
               "messages":[{"role":"developer","content":"sys"},
                 {"role":"user","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}]}"#,
        )
        .unwrap();
        assert_eq!(req.stop_sequences, vec!["END"]);
        assert_eq!(req.max_tokens, 9);
        assert_eq!(req.temperature, 1.0);
        assert!(req.stream);
        assert_eq!(req.messages[0].role, ChatRole::System);
        assert_eq!(req.messages[1].content, "ab");
    }

    #[test]
    fn openai_request_rejections() {
        let user = r#""messages":[{"role":"user","content":"x"}]"#;
        let cases: Vec<(String, &str)> =
            vec![
            ("{".into(), "invalid JSON"),
            ("[]".into(), "JSON object"),
            (format!("{{{}}}", user), "missing 'model'"),
            (format!(r#"{{"model":"",{}}}"#, user), "must not be empty"),
            (format!(r#"{{"model":3,{}}}"#, user), "must be a string"),
            (r#"{"model":"m"}"#.into(), "missing 'messages'"),
            (r#"{"model":"m","messages":[]}"#.into(), "must not be empty"),
            (r#"{"model":"m","messages":"hi"}"#.into(), "must be an array"),
            (
                r#"{"model":"m","messages":[{"content":"x"}]}"#.into(),
                "missing 'role'",
            ),
            (
                r#"{"model":"m","messages":[{"role":"user"}]}"#.into(),
                "missing 'content'",
            ),
            (
                r#"{"model":"m","messages":[{"role":"tool","content":"x"}]}"#.into(),
                "unsupported role 'tool'",
            ),
            (
                r#"{"model":"m","messages":[{"role":"user","content":7}]}"#.into(),
                "must be a string or an array",
            ),
            (
                r#"{"model":"m","messages":[{"role":"user","content":[{"type":"image_url"}]}]}"#
                    .into(),
                "'image_url' is not supported",
            ),
            (
                r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text"}]}]}"#.into(),
                "no 'text' string",
            ),
            (
                r#"{"model":"m","messages":[{"role":"user","content":[{}]}]}"#.into(),
                "no 'type'",
            ),
            (format!(r#"{{"model":"m","max_tokens":0,{}}}"#, user), "'max_tokens' must be"),
            (
                format!(r#"{{"model":"m","max_tokens":100000,{}}}"#, user),
                "'max_tokens' must be",
            ),
            (
                format!(r#"{{"model":"m","max_tokens":1.5,{}}}"#, user),
                "non-negative integer",
            ),
            (
                format!(r#"{{"model":"m","max_tokens":"9",{}}}"#, user),
                "must be a number",
            ),
            (
                format!(r#"{{"model":"m","temperature":2.5,{}}}"#, user),
                "'temperature' must be between 0 and 2",
            ),
            (format!(r#"{{"model":"m","top_p":0,{}}}"#, user), "'top_p' must be"),
            (format!(r#"{{"model":"m","top_p":1.5,{}}}"#, user), "'top_p' must be"),
            (format!(r#"{{"model":"m","stop":5,{}}}"#, user), "'stop' must be"),
            (format!(r#"{{"model":"m","stop":[5],{}}}"#, user), "'stop' must be"),
            (
                format!(r#"{{"model":"m","stop":[""],{}}}"#, user),
                "must not be empty",
            ),
            (
                format!(r#"{{"model":"m","stream":"yes",{}}}"#, user),
                "must be a boolean",
            ),
            (format!(r#"{{"model":"m","n":2,{}}}"#, user), "'n' must be 1"),
            (
                format!(r#"{{"model":"m","tools":[{{"type":"function"}}],{}}}"#, user),
                "'tools' is not supported",
            ),
        ];
        for (body, expected) in cases {
            let e = err(ChatRequest::from_openai_json(&body));
            assert_eq!(e.status, 400, "{}", body);
            assert!(
                e.message.contains(expected),
                "{} → {:?}, expected {:?}",
                body,
                e.message,
                expected
            );
        }
    }

    // ---- Anthropic requests ----

    #[test]
    fn anthropic_request_with_every_field() {
        let req = ChatRequest::from_anthropic_json(
            r#"{"model":"granite","system":"Be brief.","max_tokens":64,
               "messages":[{"role":"user","content":"Hi"},
                 {"role":"assistant","content":[{"type":"text","text":"Hello"}]},
                 {"role":"user","content":"Bye"}],
               "temperature":0.2,"top_p":0.8,"top_k":5,
               "stop_sequences":["Human:"],"stream":false}"#,
        )
        .unwrap();
        assert_eq!(req.messages.len(), 4);
        assert_eq!(
            req.messages[0],
            ChatMessage::new(ChatRole::System, "Be brief.")
        );
        assert_eq!(
            req.messages[2],
            ChatMessage::new(ChatRole::Assistant, "Hello")
        );
        assert_eq!(req.max_tokens, 64);
        assert_eq!(req.temperature, 0.2);
        assert_eq!(req.top_p, 0.8);
        assert_eq!(req.top_k, 5);
        assert_eq!(req.stop_sequences, vec!["Human:"]);
        assert_eq!(req.seed, None);
    }

    #[test]
    fn anthropic_system_forms() {
        let base = r#""model":"m","max_tokens":1,"messages":[{"role":"user","content":"x"}]"#;
        // Blocks are concatenated.
        let req = ChatRequest::from_anthropic_json(&format!(
            r#"{{"system":[{{"type":"text","text":"A"}},{{"type":"text","text":"B"}}],{}}}"#,
            base
        ))
        .unwrap();
        assert_eq!(req.messages[0], ChatMessage::new(ChatRole::System, "AB"));
        // Absent, null and empty system prompts add no message.
        for system in ["", r#""system":null,"#, r#""system":"","#] {
            let req = ChatRequest::from_anthropic_json(&format!("{{{}{}}}", system, base)).unwrap();
            assert_eq!(req.messages.len(), 1);
        }
    }

    #[test]
    fn anthropic_request_rejections() {
        let user = r#""messages":[{"role":"user","content":"x"}]"#;
        let cases: Vec<(String, &str)> = vec![
            (
                format!(r#"{{"model":"m",{}}}"#, user),
                "missing 'max_tokens'",
            ),
            (
                r#"{"model":"m","max_tokens":1,"messages":[{"role":"system","content":"x"}]}"#
                    .into(),
                "unsupported role 'system'",
            ),
            (
                format!(
                    r#"{{"model":"m","max_tokens":1,"temperature":1.5,{}}}"#,
                    user
                ),
                "'temperature' must be between 0 and 1",
            ),
            (
                format!(r#"{{"model":"m","max_tokens":1,"system":5,{}}}"#, user),
                "system: 'content' must be",
            ),
            (
                format!(
                    r#"{{"model":"m","max_tokens":1,"stop_sequences":"x","tools":[{{}}],{}}}"#,
                    user
                ),
                "'tools' is not supported",
            ),
            (
                format!(
                    r#"{{"model":"m","max_tokens":1,"thinking":{{"type":"enabled"}},{}}}"#,
                    user
                ),
                "'thinking' is not supported",
            ),
        ];
        for (body, expected) in cases {
            let e = err(ChatRequest::from_anthropic_json(&body));
            assert_eq!(e.status, 400, "{}", body);
            assert!(e.message.contains(expected), "{} → {:?}", body, e.message);
        }
    }

    // ---- Responses ----

    fn response(finish_reason: FinishReason, stop_sequence: Option<&str>) -> ChatResponse {
        ChatResponse {
            id: 42,
            created: 1_800_000_000,
            model: "granite".into(),
            content: "He said \"hi\"\n".into(),
            finish_reason,
            stop_sequence: stop_sequence.map(str::to_string),
            usage: TokenUsage {
                prompt_tokens: 11,
                completion_tokens: 4,
            },
        }
    }

    #[test]
    fn openai_response_matches_reference() {
        assert_eq!(
            response(FinishReason::Stop, None).to_openai_json(),
            concat!(
                r#"{"id":"chatcmpl-42","object":"chat.completion","created":1800000000,"#,
                r#""model":"granite","choices":[{"index":0,"message":{"role":"assistant","#,
                r#""content":"He said \"hi\"\n"},"finish_reason":"stop"}],"#,
                r#""usage":{"prompt_tokens":11,"completion_tokens":4,"total_tokens":15}}"#
            )
        );
    }

    #[test]
    fn openai_finish_reasons() {
        for (reason, expected) in [
            (FinishReason::Stop, "stop"),
            (FinishReason::StopSequence, "stop"),
            (FinishReason::MaxTokens, "length"),
        ] {
            let json = JsonValue::parse(&response(reason, None).to_openai_json()).unwrap();
            let choice = &json.get("choices").unwrap().as_array().unwrap()[0];
            assert_eq!(
                choice.get("finish_reason").unwrap().as_str(),
                Some(expected)
            );
        }
    }

    #[test]
    fn anthropic_response_matches_reference() {
        assert_eq!(
            response(FinishReason::Stop, None).to_anthropic_json(),
            concat!(
                r#"{"id":"msg_42","type":"message","role":"assistant","model":"granite","#,
                r#""content":[{"type":"text","text":"He said \"hi\"\n"}],"#,
                r#""stop_reason":"end_turn","stop_sequence":null,"#,
                r#""usage":{"input_tokens":11,"output_tokens":4}}"#
            )
        );
    }

    #[test]
    fn anthropic_stop_reasons() {
        let json =
            JsonValue::parse(&response(FinishReason::MaxTokens, None).to_anthropic_json()).unwrap();
        assert_eq!(
            json.get("stop_reason").unwrap().as_str(),
            Some("max_tokens")
        );

        let json = JsonValue::parse(
            &response(FinishReason::StopSequence, Some("Human:")).to_anthropic_json(),
        )
        .unwrap();
        assert_eq!(
            json.get("stop_reason").unwrap().as_str(),
            Some("stop_sequence")
        );
        assert_eq!(json.get("stop_sequence").unwrap().as_str(), Some("Human:"));
    }

    #[test]
    fn error_bodies() {
        let missing = ChatError::not_found("model 'x' not found");
        assert_eq!(
            missing.to_openai_json(),
            r#"{"error":{"message":"model 'x' not found","type":"not_found_error"}}"#
        );
        assert_eq!(
            ChatError::bad_request("bad \"input\"").to_anthropic_json(),
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad \"input\""}}"#
        );
        assert!(ChatError::internal("boom")
            .to_openai_json()
            .contains("api_error"));
    }

    // ---- Running requests ----

    fn request(body: &str) -> ChatRequest {
        ChatRequest::from_openai_json(body).unwrap()
    }

    #[test]
    fn run_chat_generates_until_the_end_token() {
        let registry = test_support::registry();
        let response = run_chat(
            &request(
                r#"{"model":"tiny","temperature":0,"messages":[{"role":"user","content":"a"}]}"#,
            ),
            &registry,
        )
        .unwrap();
        assert_eq!(response.content, "bcd");
        assert_eq!(response.finish_reason, FinishReason::Stop);
        assert_eq!(response.usage.prompt_tokens, 1);
        assert_eq!(response.usage.completion_tokens, 4);
        assert_eq!(response.model, "tiny");
    }

    #[test]
    fn run_chat_honours_max_tokens_and_stop_sequences() {
        let registry = test_support::registry();
        let limited = run_chat(
            &request(
                r#"{"model":"tiny","temperature":0,"max_tokens":2,
                   "messages":[{"role":"user","content":"a"}]}"#,
            ),
            &registry,
        )
        .unwrap();
        assert_eq!(limited.content, "bc");
        assert_eq!(limited.finish_reason, FinishReason::MaxTokens);

        let stopped = run_chat(
            &request(
                r#"{"model":"tiny","temperature":0,"stop":"c",
                   "messages":[{"role":"user","content":"a"}]}"#,
            ),
            &registry,
        )
        .unwrap();
        assert_eq!(stopped.content, "b");
        assert_eq!(stopped.finish_reason, FinishReason::StopSequence);
        assert_eq!(stopped.stop_sequence.as_deref(), Some("c"));
    }

    #[test]
    fn run_chat_same_seed_same_output() {
        let registry = test_support::registry();
        let body = r#"{"model":"tiny","temperature":2,"seed":123,"max_tokens":12,
                      "messages":[{"role":"user","content":"a"}]}"#;
        let first = run_chat(&request(body), &registry).unwrap();
        let second = run_chat(&request(body), &registry).unwrap();
        assert_eq!(first.content, second.content);
        assert_ne!(first.id, second.id);
    }

    #[test]
    fn run_chat_errors() {
        let registry = test_support::registry();
        let unknown = run_chat(
            &request(r#"{"model":"nope","messages":[{"role":"user","content":"a"}]}"#),
            &registry,
        )
        .unwrap_err();
        assert_eq!(unknown.status, 404);

        let streaming = run_chat(
            &request(
                r#"{"model":"tiny","stream":true,"messages":[{"role":"user","content":"a"}]}"#,
            ),
            &registry,
        )
        .unwrap_err();
        assert_eq!(streaming.status, 400);
        assert!(streaming.message.contains("streaming"));

        let empty = run_chat(
            &request(r#"{"model":"tiny","messages":[{"role":"user","content":""}]}"#),
            &registry,
        )
        .unwrap_err();
        assert_eq!(empty.status, 400);

        // A backend failure is the server's fault; running out of
        // context is the caller's.
        struct Failing;
        impl ChatBackend for Failing {
            fn generate(
                &self,
                _: &Tokenizer,
                _: &[u32],
                _: &GenerationConfig,
            ) -> Result<GenerationOutput, DecoderError> {
                Err(DecoderError::Backend("gather out of range".into()))
            }
        }
        struct Overflowing;
        impl ChatBackend for Overflowing {
            fn generate(
                &self,
                _: &Tokenizer,
                _: &[u32],
                _: &GenerationConfig,
            ) -> Result<GenerationOutput, DecoderError> {
                Err(DecoderError::ContextOverflow)
            }
        }
        let mut registry = ChatRegistry::new();
        for (name, backend) in [
            ("failing", Box::new(Failing) as Box<dyn ChatBackend>),
            ("overflowing", Box::new(Overflowing)),
        ] {
            registry.insert(
                name.to_string(),
                ChatModel::new(
                    Tokenizer::from_json(test_support::TOKENIZER_JSON).unwrap(),
                    PromptTemplate::from_json(test_support::TEMPLATE_JSON).unwrap(),
                    backend,
                ),
            );
        }
        let failed = run_chat(
            &request(r#"{"model":"failing","messages":[{"role":"user","content":"a"}]}"#),
            &registry,
        )
        .unwrap_err();
        assert_eq!(failed.status, 500);
        assert!(failed.message.contains("gather out of range"));

        let overflow = run_chat(
            &request(r#"{"model":"overflowing","messages":[{"role":"user","content":"a"}]}"#),
            &registry,
        )
        .unwrap_err();
        assert_eq!(overflow.status, 400);
        assert!(overflow.message.contains("context window"));
    }

    // ---- Safetensors models on CPU ----

    #[cfg(feature = "safetensors")]
    fn granite_fixture() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../onnx-rt/tests/fixtures/granite-tiny")
    }

    #[cfg(feature = "safetensors")]
    #[test]
    fn granite_directory_serves_chat_with_the_reference_output() {
        let dir = granite_fixture();
        let reference =
            JsonValue::parse(&std::fs::read_to_string(dir.join("reference.json")).unwrap())
                .unwrap();
        let chat = reference.get("chat").unwrap();
        let expected_ids: Vec<u32> = chat
            .get("generated_ids")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap() as u32)
            .collect();

        let model = load_cpu_chat_model(&dir, "granite-tiny").unwrap();
        assert_eq!(model.template.kind, TemplateKind::Granite);
        assert_eq!(model.eos_token_ids, vec![0]);
        let expected_text = model.tokenizer.decode(&expected_ids, true);
        let mut registry = ChatRegistry::new();
        registry.insert("granite-tiny".to_string(), model);

        let request = ChatRequest::from_openai_json(&format!(
            r#"{{"model":"granite-tiny","temperature":0,"max_tokens":{},"messages":{}}}"#,
            chat.get("max_tokens").unwrap().as_f64().unwrap(),
            chat.get("messages").unwrap().serialize()
        ))
        .unwrap();
        let response = run_chat(&request, &registry).unwrap();
        assert_eq!(response.content, expected_text);
        assert_eq!(
            response.content,
            chat.get("generated_text").unwrap().as_str().unwrap()
        );
        assert_eq!(
            response.usage.prompt_tokens,
            chat.get("prompt_ids").unwrap().as_array().unwrap().len()
        );
        assert_eq!(response.usage.completion_tokens, expected_ids.len());

        // The session is reused: a second identical request agrees.
        let again = run_chat(&request, &registry).unwrap();
        assert_eq!(again.content, response.content);
    }

    #[cfg(feature = "safetensors")]
    #[test]
    fn prompt_longer_than_the_context_window_is_a_client_error() {
        let model = load_cpu_chat_model(&granite_fixture(), "granite-tiny").unwrap();
        let mut registry = ChatRegistry::new();
        registry.insert("granite-tiny".to_string(), model);
        let long = "a".repeat(200);
        let request = ChatRequest::from_openai_json(&format!(
            r#"{{"model":"granite-tiny","messages":[{{"role":"user","content":"{long}"}}]}}"#
        ))
        .unwrap();
        let error = run_chat(&request, &registry).unwrap_err();
        assert_eq!(error.status, 400);
        assert!(error.message.contains("context window"));
    }

    #[cfg(feature = "safetensors")]
    #[test]
    fn unloadable_safetensors_directories_report_why() {
        let dir = temp_dir("st");
        // Unsupported architecture.
        std::fs::write(
            dir.join("config.json"),
            r#"{"architectures":["Gemma3ForCausalLM"]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("model.safetensors"), b"").unwrap();
        let reason = load_cpu_chat_model(&dir, "m").err().unwrap();
        assert!(
            reason.contains("Gemma3") && reason.contains("Granite"),
            "{reason}"
        );

        // Supported architecture, weights and config present, no tokenizer.
        for file in ["config.json", "model.safetensors"] {
            std::fs::copy(granite_fixture().join(file), dir.join(file)).unwrap();
        }
        let reason = load_cpu_chat_model(&dir, "m").err().unwrap();
        assert!(reason.contains("no tokenizer.json"), "{reason}");

        // A tokenizer larger than the model's vocabulary cannot be its tokenizer.
        let mut vocab = String::new();
        for i in 0..70 {
            vocab.push_str(&format!(r#""t{i}":{i},"#));
        }
        vocab.pop();
        std::fs::write(
            dir.join("tokenizer.json"),
            format!(r#"{{"model":{{"type":"BPE","vocab":{{{vocab}}},"merges":[]}}}}"#),
        )
        .unwrap();
        let reason = load_cpu_chat_model(&dir, "m").err().unwrap();
        assert!(reason.contains("70 tokens"), "{reason}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // ---- Text-side files ----

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "smallaios-chat-{}-{}-{}",
            tag,
            std::process::id(),
            NEXT_RESPONSE_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn text_side_next_to_a_model_file() {
        let dir = temp_dir("flat");
        let model = dir.join("tiny.onnx");
        std::fs::write(&model, b"").unwrap();

        // No tokenizer: not a chat model.
        assert!(load_text_side(&model, "tiny", None).unwrap().is_none());

        std::fs::write(
            dir.join("tiny.tokenizer.json"),
            test_support::TOKENIZER_JSON,
        )
        .unwrap();
        let (tokenizer, template) = load_text_side(&model, "tiny", None).unwrap().unwrap();
        assert_eq!(tokenizer.token_to_id("<eos>"), Some(4));
        // No template file: chosen from the model name.
        assert_eq!(template, PromptTemplate::for_model("tiny"));

        std::fs::write(
            dir.join("tiny.prompt_template.json"),
            test_support::TEMPLATE_JSON,
        )
        .unwrap();
        let (_, template) = load_text_side(&model, "tiny", None).unwrap().unwrap();
        assert_eq!(template.stop_tokens, vec!["<eos>"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn text_side_in_a_model_directory() {
        let dir = temp_dir("nested");
        let model = dir.join("tiny.onnx");
        std::fs::write(&model, b"").unwrap();
        std::fs::create_dir_all(dir.join("tiny")).unwrap();
        std::fs::write(
            dir.join("tiny/tokenizer.json"),
            test_support::TOKENIZER_JSON,
        )
        .unwrap();
        assert!(load_text_side(&model, "tiny", None).unwrap().is_some());
        // A safetensors-style model directory holds the files itself.
        assert!(load_text_side(&dir.join("tiny"), "tiny", None)
            .unwrap()
            .is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn text_side_files_that_do_not_parse_are_errors() {
        let dir = temp_dir("broken");
        let model = dir.join("tiny.onnx");
        std::fs::write(&model, b"").unwrap();
        std::fs::write(dir.join("tiny.tokenizer.json"), "{").unwrap();
        let e = load_text_side(&model, "tiny", None).unwrap_err();
        assert!(e.contains("tiny.tokenizer.json"), "{}", e);

        std::fs::write(
            dir.join("tiny.tokenizer.json"),
            test_support::TOKENIZER_JSON,
        )
        .unwrap();
        std::fs::write(dir.join("tiny.prompt_template.json"), "[]").unwrap();
        let e = load_text_side(&model, "tiny", None).unwrap_err();
        assert!(e.contains("tiny.prompt_template.json"), "{}", e);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
