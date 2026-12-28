// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! HuggingFace `config.json` parser.
//!
//! Handles architecture detection and extraction of the Gemma-family
//! transformer hyper-parameters into a typed `GemmaConfig`. The parser
//! is intentionally written from scratch (no `serde`, no
//! `serde_json`) to keep the `onnx-rt` crate dependency-free.
//!
//! The scope of this module is deliberately narrow: it only needs to
//! understand the subset of JSON that real HuggingFace configs use —
//! objects, arrays (including nested and mixed-number), strings,
//! booleans, nulls, and numbers (integer + f64). Float numbers are
//! parsed using Rust's built-in `str::parse::<f64>()`.
//!
//! The safetensors header parser in `safetensors.rs` is a separate,
//! tighter i64-only parser; we deliberately do not share state between
//! them because their error domains differ (`InvalidHeader` vs
//! `InvalidConfig`) and keeping them independent avoids re-touching
//! the already-landed Section 1 code.

use super::LoaderError;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

// ---------------------------------------------------------------------
// Public types
// ---------------------------------------------------------------------

/// Transformer architecture family identified from `config.json`.
///
/// `Unknown` carries the raw architecture string so callers can decide
/// whether to emit a user-facing error listing supported families or
/// treat it as a soft fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelArchitecture {
    /// Gemma 3 (e.g. `Gemma3ForCausalLM`).
    Gemma3,
    /// Gemma 4 (e.g. `Gemma4ForCausalLM`).
    Gemma4,
    /// IBM Granite dense decoders: `GraniteForCausalLM` (Granite 3) and
    /// `GraniteMoeHybridForCausalLM` (Granite 4). The second class also
    /// covers state-space and mixture-of-experts models; those are
    /// refused when the configuration is parsed
    /// ([`GraniteConfig::from_json`]). `GraniteMoe*` is not this family.
    Granite,
    /// Llama family (`LlamaForCausalLM`).
    Llama,
    /// Qwen family (`Qwen2ForCausalLM`, `Qwen3ForCausalLM`, ...).
    Qwen,
    /// Anything else — the original architecture string is preserved.
    Unknown(String),
}

impl ModelArchitecture {
    /// Detect the model family from a raw `config.json` string by
    /// inspecting the `architectures` array (HuggingFace convention).
    ///
    /// Returns an error only if the JSON is malformed or the
    /// `architectures` key is not a non-empty array of strings.
    /// Unrecognized architectures yield `Ok(Unknown(...))` so callers
    /// decide the policy.
    pub fn detect(config_json: &str) -> Result<Self, LoaderError> {
        let root = parse_config_object(config_json)?;
        let archs = root.get("architectures").ok_or_else(|| {
            LoaderError::InvalidConfig("missing 'architectures' field".to_string())
        })?;
        let arr = match archs {
            JsonValue::Array(a) => a,
            _ => {
                return Err(LoaderError::InvalidConfig(
                    "'architectures' must be an array".to_string(),
                ))
            }
        };
        let first = arr.first().ok_or_else(|| {
            LoaderError::InvalidConfig("'architectures' array is empty".to_string())
        })?;
        let name = match first {
            JsonValue::String(s) => s.as_str(),
            _ => {
                return Err(LoaderError::InvalidConfig(
                    "'architectures[0]' must be a string".to_string(),
                ))
            }
        };
        Ok(Self::from_arch_name(name))
    }

    /// Classify a single architecture string.
    fn from_arch_name(name: &str) -> Self {
        // We match on the distinctive prefix rather than the full
        // string so minor variations (e.g. `Gemma3ForCausalLM` vs
        // `Gemma3Model`) all route to the same family.
        if name.starts_with("Gemma3") {
            ModelArchitecture::Gemma3
        } else if name.starts_with("Gemma4") {
            ModelArchitecture::Gemma4
        } else if matches!(
            name,
            "GraniteForCausalLM"
                | "GraniteModel"
                | "GraniteMoeHybridForCausalLM"
                | "GraniteMoeHybridModel"
        ) {
            // Exact names only: `GraniteMoe*` (mixture of experts
            // without the hybrid class) is a different architecture.
            ModelArchitecture::Granite
        } else if name.starts_with("Llama") {
            ModelArchitecture::Llama
        } else if name.starts_with("Qwen") {
            ModelArchitecture::Qwen
        } else {
            ModelArchitecture::Unknown(name.to_string())
        }
    }
}

/// Parsed Gemma transformer configuration. Fields correspond to the
/// keys in a Gemma 3 / Gemma 4 `config.json` with one-to-one names.
#[derive(Debug, Clone, PartialEq)]
pub struct GemmaConfig {
    pub num_hidden_layers: usize,
    pub hidden_size: usize,
    pub intermediate_size: usize,
    pub num_attention_heads: usize,
    pub num_key_value_heads: usize,
    pub head_dim: usize,
    pub vocab_size: usize,
    pub max_position_embeddings: usize,
    pub rope_theta: f32,
    pub sliding_window: usize,
    /// Every Nth layer is a global-attention layer. Gemma 3 defaults
    /// to 6 (5 local + 1 global). Parsed from `sliding_window_pattern`
    /// and defaulted to 6 if absent.
    pub sliding_window_pattern: usize,
    pub rms_norm_eps: f32,
    pub bos_token_id: i64,
    /// First element of the eos token list. Some Gemma configs encode
    /// `eos_token_id` as an array (e.g. `[1, 107]`); we take the first
    /// element for the canonical generation-loop stop token.
    pub eos_token_id: i64,
}

impl GemmaConfig {
    /// Parse a HuggingFace `config.json` string into a `GemmaConfig`
    /// and validate invariants.
    ///
    /// Returns `LoaderError::InvalidConfig` with a descriptive message
    /// on any structural, type, or validation failure.
    pub fn from_json(json: &str) -> Result<Self, LoaderError> {
        let root = parse_config_object(json)?;

        let num_hidden_layers = req_usize(&root, "num_hidden_layers")?;
        let hidden_size = req_usize(&root, "hidden_size")?;
        let intermediate_size = req_usize(&root, "intermediate_size")?;
        let num_attention_heads = req_usize(&root, "num_attention_heads")?;
        let num_key_value_heads = req_usize(&root, "num_key_value_heads")?;
        let vocab_size = req_usize(&root, "vocab_size")?;
        let max_position_embeddings = req_usize(&root, "max_position_embeddings")?;
        let rope_theta = req_f32(&root, "rope_theta")?;
        let rms_norm_eps = req_f32(&root, "rms_norm_eps")?;

        // `head_dim` defaults to `hidden_size / num_attention_heads`
        // when absent (HuggingFace Gemma convention).
        let head_dim = match root.get("head_dim") {
            Some(v) => json_value_to_usize(v, "head_dim")?,
            None => {
                if num_attention_heads == 0 {
                    return Err(LoaderError::InvalidConfig(
                        "num_attention_heads must be > 0 to derive head_dim".to_string(),
                    ));
                }
                hidden_size / num_attention_heads
            }
        };

        // `sliding_window` is optional for Llama-shaped Gemma configs
        // but required for the Gemma local-attention layers. Treat a
        // missing value as 0 — validation catches cases where the
        // architecture needs it non-zero.
        let sliding_window = match root.get("sliding_window") {
            Some(JsonValue::Null) | None => 0,
            Some(v) => json_value_to_usize(v, "sliding_window")?,
        };

        let sliding_window_pattern = match root.get("sliding_window_pattern") {
            Some(v) => json_value_to_usize(v, "sliding_window_pattern")?,
            None => 6, // Gemma 3 default
        };

        let bos_token_id = req_i64_or_first(&root, "bos_token_id")?;
        let eos_token_id = req_i64_or_first(&root, "eos_token_id")?;

        let cfg = GemmaConfig {
            num_hidden_layers,
            hidden_size,
            intermediate_size,
            num_attention_heads,
            num_key_value_heads,
            head_dim,
            vocab_size,
            max_position_embeddings,
            rope_theta,
            sliding_window,
            sliding_window_pattern,
            rms_norm_eps,
            bos_token_id,
            eos_token_id,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// Check structural invariants. Callers may invoke this directly
    /// on a hand-constructed config.
    pub fn validate(&self) -> Result<(), LoaderError> {
        if self.num_hidden_layers == 0 {
            return Err(LoaderError::InvalidConfig(
                "num_hidden_layers must be > 0".to_string(),
            ));
        }
        if self.hidden_size == 0 {
            return Err(LoaderError::InvalidConfig(
                "hidden_size must be > 0".to_string(),
            ));
        }
        if self.vocab_size == 0 {
            return Err(LoaderError::InvalidConfig(
                "vocab_size must be > 0".to_string(),
            ));
        }
        if self.num_attention_heads == 0 {
            return Err(LoaderError::InvalidConfig(
                "num_attention_heads must be > 0".to_string(),
            ));
        }
        if self.num_key_value_heads == 0 {
            return Err(LoaderError::InvalidConfig(
                "num_key_value_heads must be > 0".to_string(),
            ));
        }
        if !self.hidden_size.is_multiple_of(self.num_attention_heads) {
            return Err(LoaderError::InvalidConfig(format!(
                "hidden_size ({}) not divisible by num_attention_heads ({})",
                self.hidden_size, self.num_attention_heads
            )));
        }
        if !self
            .num_attention_heads
            .is_multiple_of(self.num_key_value_heads)
        {
            return Err(LoaderError::InvalidConfig(format!(
                "num_attention_heads ({}) not divisible by num_key_value_heads ({})",
                self.num_attention_heads, self.num_key_value_heads
            )));
        }
        if self.rope_theta.is_nan() || self.rope_theta <= 0.0 {
            return Err(LoaderError::InvalidConfig(
                "rope_theta must be > 0".to_string(),
            ));
        }
        if self.rms_norm_eps.is_nan() || self.rms_norm_eps <= 0.0 {
            return Err(LoaderError::InvalidConfig(
                "rms_norm_eps must be > 0".to_string(),
            ));
        }
        Ok(())
    }
}

/// How a Granite block's MLP weights are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraniteMlp {
    /// `GraniteForCausalLM`: `mlp.gate_proj`, `mlp.up_proj` and
    /// `mlp.down_proj`.
    Separate,
    /// `GraniteMoeHybridForCausalLM`: `shared_mlp.input_linear` holds
    /// the gate rows followed by the up rows, and
    /// `shared_mlp.output_linear` is the down projection.
    Shared,
}

/// Parsed IBM Granite decoder configuration (`GraniteForCausalLM`, or
/// a dense attention-only `GraniteMoeHybridForCausalLM`).
///
/// A Granite dense model is a pre-norm decoder with rotary position
/// embeddings, grouped-query attention and a SwiGLU MLP, plus four
/// scaling values that the reference applies at fixed points:
///
/// - `embedding_multiplier` multiplies the token embeddings;
/// - `attention_multiplier` replaces the usual `1/sqrt(head_dim)`
///   attention scale;
/// - `residual_multiplier` multiplies each block's attention and MLP
///   output before it is added back to the residual stream;
/// - `logits_scaling` divides the output logits.
#[derive(Debug, Clone, PartialEq)]
pub struct GraniteConfig {
    pub num_hidden_layers: usize,
    pub hidden_size: usize,
    /// Width of the MLP's hidden layer (`shared_intermediate_size` for
    /// the hybrid class).
    pub intermediate_size: usize,
    /// Which tensors hold the MLP.
    pub mlp: GraniteMlp,
    pub num_attention_heads: usize,
    pub num_key_value_heads: usize,
    pub head_dim: usize,
    pub vocab_size: usize,
    pub max_position_embeddings: usize,
    pub rope_theta: f32,
    pub rms_norm_eps: f32,
    pub embedding_multiplier: f32,
    pub attention_multiplier: f32,
    pub residual_multiplier: f32,
    pub logits_scaling: f32,
    /// End-of-sequence token id, when the config declares one.
    pub eos_token_id: Option<i64>,
}

impl GraniteConfig {
    /// Parse and validate a Granite `config.json`.
    ///
    /// The four scaling values are required: a config without them is
    /// not a Granite dense model, and defaulting them would silently
    /// compute something else. Configs that declare layer types other
    /// than attention (the hybrid state-space variants), expert layers,
    /// a position scheme other than rotary, or biased or non-SiLU
    /// layers are rejected.
    pub fn from_json(json: &str) -> Result<Self, LoaderError> {
        let root = parse_config_object(json)?;

        let hybrid_class = match root.get("architectures") {
            Some(JsonValue::Array(names)) => names
                .iter()
                .any(|n| matches!(n, JsonValue::String(s) if s.starts_with("GraniteMoeHybrid"))),
            _ => false,
        } || matches!(root.get("model_type"), Some(JsonValue::String(s)) if s == "granitemoehybrid");
        if hybrid_class {
            if let Some(v) = root.get("num_local_experts") {
                if !matches!(v, JsonValue::Null) && json_value_to_usize(v, "num_local_experts")? > 0
                {
                    return Err(LoaderError::InvalidConfig(
                        "unsupported Granite variant: mixture-of-experts layers \
                         ('num_local_experts' > 0)"
                            .to_string(),
                    ));
                }
            }
            for (key, expected) in [
                ("position_embedding_type", "rope"),
                ("normalization_function", "rmsnorm"),
            ] {
                match root.get(key) {
                    None => {}
                    Some(JsonValue::String(s)) if s == expected => {}
                    Some(other) => {
                        return Err(LoaderError::InvalidConfig(format!(
                            "unsupported Granite variant: '{key}' is {other:?} \
                             (only '{expected}')"
                        )))
                    }
                }
            }
        }
        let (mlp, intermediate_key) = if hybrid_class {
            (GraniteMlp::Shared, "shared_intermediate_size")
        } else {
            (GraniteMlp::Separate, "intermediate_size")
        };

        if let Some(JsonValue::Array(types)) = root.get("layer_types") {
            for t in types {
                match t {
                    JsonValue::String(s) if s == "attention" => {}
                    JsonValue::String(s) => {
                        return Err(LoaderError::InvalidConfig(format!(
                            "unsupported Granite variant: layer type '{s}' \
                             (only attention layers are supported)"
                        )))
                    }
                    _ => {
                        return Err(LoaderError::InvalidConfig(
                            "'layer_types' must be an array of strings".to_string(),
                        ))
                    }
                }
            }
        }
        if let Some(JsonValue::String(act)) = root.get("hidden_act") {
            if act != "silu" {
                return Err(LoaderError::InvalidConfig(format!(
                    "unsupported 'hidden_act' '{act}' (only 'silu')"
                )));
            }
        }
        for key in ["attention_bias", "mlp_bias"] {
            if let Some(JsonValue::Bool(true)) = root.get(key) {
                return Err(LoaderError::InvalidConfig(format!(
                    "'{key}' = true is not supported"
                )));
            }
        }

        let num_attention_heads = req_usize(&root, "num_attention_heads")?;
        let hidden_size = req_usize(&root, "hidden_size")?;
        if num_attention_heads == 0 {
            return Err(LoaderError::InvalidConfig(
                "num_attention_heads must be > 0".to_string(),
            ));
        }
        // Absent means "same as the attention head count" in the reference.
        let num_key_value_heads = match root.get("num_key_value_heads") {
            Some(JsonValue::Null) | None => num_attention_heads,
            Some(v) => json_value_to_usize(v, "num_key_value_heads")?,
        };
        let eos_token_id = match root.get("eos_token_id") {
            Some(JsonValue::Null) | None => None,
            Some(_) => Some(req_i64_or_first(&root, "eos_token_id")?),
        };

        let cfg = GraniteConfig {
            num_hidden_layers: req_usize(&root, "num_hidden_layers")?,
            hidden_size,
            intermediate_size: req_usize(&root, intermediate_key)?,
            mlp,
            num_attention_heads,
            num_key_value_heads,
            head_dim: hidden_size / num_attention_heads,
            vocab_size: req_usize(&root, "vocab_size")?,
            max_position_embeddings: req_usize(&root, "max_position_embeddings")?,
            rope_theta: req_f32(&root, "rope_theta")?,
            rms_norm_eps: req_f32(&root, "rms_norm_eps")?,
            embedding_multiplier: req_f32(&root, "embedding_multiplier")?,
            attention_multiplier: req_f32(&root, "attention_multiplier")?,
            residual_multiplier: req_f32(&root, "residual_multiplier")?,
            logits_scaling: req_f32(&root, "logits_scaling")?,
            eos_token_id,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// How many tokens of a prompt to give the model at once, from 1 to 16,
    /// where something has to be looked after between two operators.
    ///
    /// The output head always computes one row of `vocab_size` products of
    /// `hidden_size`; the widest matrix of a layer computes one of up to
    /// `2 * intermediate_size` for each token. So many tokens that a layer
    /// takes no longer than the head make no operator longer than it is
    /// anyway. Models with a small head are fast enough for some more.
    pub fn prefill_chunk(&self) -> usize {
        const FAST_ENOUGH: usize = 1 << 25;
        let head = self.vocab_size.saturating_mul(self.hidden_size);
        let token = self.intermediate_size.saturating_mul(self.hidden_size);
        (head.max(FAST_ENOUGH) / token.saturating_mul(2).max(1)).clamp(1, 16)
    }

    /// Most decoder layers a configuration may declare.
    pub const MAX_LAYERS: usize = 1024;
    /// Largest `hidden_size`, `intermediate_size` or `vocab_size`.
    pub const MAX_WIDTH: usize = 1 << 24;
    /// Largest `max_position_embeddings`.
    pub const MAX_POSITIONS: usize = 1 << 20;
    /// Most entries in one rotary table
    /// (`max_position_embeddings * head_dim / 2`).
    pub const MAX_ROTARY_ENTRIES: usize = 1 << 26;

    /// Check structural invariants; each error names the field.
    ///
    /// Sizes also have upper limits, far above any published Granite
    /// model: `config.json` is untrusted, and the loader allocates from
    /// these values, so an absurd one must be an error here rather than
    /// an overflow or an allocation failure later.
    pub fn validate(&self) -> Result<(), LoaderError> {
        let invalid = |msg: String| Err(LoaderError::InvalidConfig(msg));
        for (name, value, max) in [
            (
                "num_hidden_layers",
                self.num_hidden_layers,
                Self::MAX_LAYERS,
            ),
            ("hidden_size", self.hidden_size, Self::MAX_WIDTH),
            ("intermediate_size", self.intermediate_size, Self::MAX_WIDTH),
            (
                "num_attention_heads",
                self.num_attention_heads,
                Self::MAX_WIDTH,
            ),
            (
                "num_key_value_heads",
                self.num_key_value_heads,
                Self::MAX_WIDTH,
            ),
            ("vocab_size", self.vocab_size, Self::MAX_WIDTH),
            (
                "max_position_embeddings",
                self.max_position_embeddings,
                Self::MAX_POSITIONS,
            ),
        ] {
            if value == 0 {
                return invalid(format!("{name} must be > 0"));
            }
            if value > max {
                return invalid(format!("{name} ({value}) exceeds the limit of {max}"));
            }
        }
        if !self.hidden_size.is_multiple_of(self.num_attention_heads) {
            return invalid(format!(
                "hidden_size ({}) not divisible by num_attention_heads ({})",
                self.hidden_size, self.num_attention_heads
            ));
        }
        if !self
            .num_attention_heads
            .is_multiple_of(self.num_key_value_heads)
        {
            return invalid(format!(
                "num_attention_heads ({}) not divisible by num_key_value_heads ({})",
                self.num_attention_heads, self.num_key_value_heads
            ));
        }
        if self.head_dim != self.hidden_size / self.num_attention_heads {
            return invalid(format!(
                "head_dim ({}) must equal hidden_size / num_attention_heads",
                self.head_dim
            ));
        }
        if !self.head_dim.is_multiple_of(2) {
            return invalid(format!(
                "head_dim ({}) must be even for rotary embeddings",
                self.head_dim
            ));
        }
        // Both factors are bounded above, so this cannot overflow.
        let rotary_entries = self.max_position_embeddings * (self.head_dim / 2);
        if rotary_entries > Self::MAX_ROTARY_ENTRIES {
            return invalid(format!(
                "max_position_embeddings ({}) with head_dim ({}) needs rotary tables of \
                 {rotary_entries} entries, over the limit of {}",
                self.max_position_embeddings,
                self.head_dim,
                Self::MAX_ROTARY_ENTRIES
            ));
        }
        for (name, value) in [
            ("rope_theta", self.rope_theta),
            ("rms_norm_eps", self.rms_norm_eps),
            ("embedding_multiplier", self.embedding_multiplier),
            ("attention_multiplier", self.attention_multiplier),
            ("residual_multiplier", self.residual_multiplier),
            ("logits_scaling", self.logits_scaling),
        ] {
            if !value.is_finite() || value <= 0.0 {
                return invalid(format!("{name} must be a finite number > 0"));
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// Typed field extraction helpers
// ---------------------------------------------------------------------

type ConfigMap = BTreeMap<String, JsonValue>;

fn req_usize(root: &ConfigMap, key: &str) -> Result<usize, LoaderError> {
    let v = root
        .get(key)
        .ok_or_else(|| LoaderError::InvalidConfig(format!("missing required field '{key}'")))?;
    json_value_to_usize(v, key)
}

fn req_f32(root: &ConfigMap, key: &str) -> Result<f32, LoaderError> {
    let v = root
        .get(key)
        .ok_or_else(|| LoaderError::InvalidConfig(format!("missing required field '{key}'")))?;
    json_value_to_f32(v, key)
}

/// Extract an i64, accepting either a plain number or a non-empty
/// array of numbers (taking the first element). Gemma configs use the
/// latter for `eos_token_id` when a model has multiple end-of-turn
/// tokens.
fn req_i64_or_first(root: &ConfigMap, key: &str) -> Result<i64, LoaderError> {
    let v = root
        .get(key)
        .ok_or_else(|| LoaderError::InvalidConfig(format!("missing required field '{key}'")))?;
    match v {
        JsonValue::Number(n) => number_to_i64(*n, key),
        JsonValue::Array(arr) => {
            let first = arr
                .first()
                .ok_or_else(|| LoaderError::InvalidConfig(format!("'{key}' array is empty")))?;
            match first {
                JsonValue::Number(n) => number_to_i64(*n, key),
                _ => Err(LoaderError::InvalidConfig(format!(
                    "'{key}[0]' must be a number"
                ))),
            }
        }
        _ => Err(LoaderError::InvalidConfig(format!(
            "'{key}' must be a number or array of numbers"
        ))),
    }
}

fn json_value_to_usize(v: &JsonValue, key: &str) -> Result<usize, LoaderError> {
    match v {
        JsonValue::Number(n) => {
            if !n.is_finite() || *n < 0.0 {
                return Err(LoaderError::InvalidConfig(format!(
                    "'{key}' must be a non-negative integer, got {n}"
                )));
            }
            let truncated = super::math::trunc(*n);
            if (n - truncated).abs() > f64::EPSILON {
                return Err(LoaderError::InvalidConfig(format!(
                    "'{key}' must be an integer, got {n}"
                )));
            }
            Ok(truncated as usize)
        }
        _ => Err(LoaderError::InvalidConfig(format!(
            "'{key}' must be a number"
        ))),
    }
}

fn json_value_to_f32(v: &JsonValue, key: &str) -> Result<f32, LoaderError> {
    match v {
        JsonValue::Number(n) => {
            if !n.is_finite() {
                return Err(LoaderError::InvalidConfig(format!(
                    "'{key}' must be finite, got {n}"
                )));
            }
            Ok(*n as f32)
        }
        _ => Err(LoaderError::InvalidConfig(format!(
            "'{key}' must be a number"
        ))),
    }
}

fn number_to_i64(n: f64, key: &str) -> Result<i64, LoaderError> {
    if !n.is_finite() {
        return Err(LoaderError::InvalidConfig(format!(
            "'{key}' must be finite"
        )));
    }
    let truncated = super::math::trunc(n);
    if (n - truncated).abs() > f64::EPSILON {
        return Err(LoaderError::InvalidConfig(format!(
            "'{key}' must be an integer, got {n}"
        )));
    }
    if !(i64::MIN as f64..=i64::MAX as f64).contains(&truncated) {
        return Err(LoaderError::InvalidConfig(format!(
            "'{key}' out of i64 range"
        )));
    }
    Ok(truncated as i64)
}

// ---------------------------------------------------------------------
// Config-oriented JSON parser
//
// Supports objects, arrays (including nested and mixed-type), strings
// with JSON escapes, booleans, null, and numbers (parsed as f64 with
// exponent support). Deliberately kept independent from the
// safetensors i64 parser so their error domains stay separate.
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(ConfigMap),
}

/// Convert a single ASCII hex digit to its numeric value.
fn hex_digit_value(d: u8) -> Option<u8> {
    match d {
        b'0'..=b'9' => Some(d - b'0'),
        b'a'..=b'f' => Some(d - b'a' + 10),
        b'A'..=b'F' => Some(d - b'A' + 10),
        _ => None,
    }
}

fn parse_config_object(input: &str) -> Result<ConfigMap, LoaderError> {
    let mut p = ConfigJsonParser::new(input);
    p.skip_ws();
    let v = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(LoaderError::InvalidConfig(format!(
            "trailing data after JSON at byte {}",
            p.pos
        )));
    }
    match v {
        JsonValue::Object(o) => Ok(o),
        _ => Err(LoaderError::InvalidConfig(
            "top-level config.json must be an object".to_string(),
        )),
    }
}

struct ConfigJsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    /// Arrays and objects around the current position.
    depth: usize,
}

impl<'a> ConfigJsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect(&mut self, b: u8) -> Result<(), LoaderError> {
        match self.bump() {
            Some(c) if c == b => Ok(()),
            Some(c) => Err(LoaderError::InvalidConfig(format!(
                "expected '{}' got '{}' at byte {}",
                b as char, c as char, self.pos
            ))),
            None => Err(LoaderError::InvalidConfig(format!(
                "expected '{}' at EOF",
                b as char
            ))),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, LoaderError> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.nested(Self::parse_object),
            Some(b'[') => self.nested(Self::parse_array),
            Some(b'"') => Ok(JsonValue::String(self.parse_string()?)),
            Some(b't') | Some(b'f') => self.parse_bool(),
            Some(b'n') => self.parse_null(),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.parse_number(),
            Some(c) => Err(LoaderError::InvalidConfig(format!(
                "unexpected byte '{}' at {}",
                c as char, self.pos
            ))),
            None => Err(LoaderError::InvalidConfig(
                "unexpected EOF in JSON value".to_string(),
            )),
        }
    }

    /// Every level takes stack, and a kernel's stack has nothing behind it
    /// that would catch an overflow.
    fn nested(
        &mut self,
        parse: fn(&mut Self) -> Result<JsonValue, LoaderError>,
    ) -> Result<JsonValue, LoaderError> {
        if self.depth == crate::llm::json::MAX_DEPTH {
            return Err(LoaderError::InvalidConfig(format!(
                "nesting too deep at byte {}",
                self.pos
            )));
        }
        self.depth += 1;
        let value = parse(self);
        self.depth -= 1;
        value
    }

    fn parse_object(&mut self) -> Result<JsonValue, LoaderError> {
        self.expect(b'{')?;
        let mut out = ConfigMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(out));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            self.expect(b':')?;
            let value = self.parse_value()?;
            out.insert(key, value);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b'}') => return Ok(JsonValue::Object(out)),
                Some(c) => {
                    return Err(LoaderError::InvalidConfig(format!(
                        "expected ',' or '}}' got '{}' at byte {}",
                        c as char, self.pos
                    )))
                }
                None => {
                    return Err(LoaderError::InvalidConfig(
                        "unexpected EOF in object".to_string(),
                    ))
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, LoaderError> {
        self.expect(b'[')?;
        let mut out: Vec<JsonValue> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(out));
        }
        loop {
            let v = self.parse_value()?;
            out.push(v);
            self.skip_ws();
            match self.bump() {
                Some(b',') => continue,
                Some(b']') => return Ok(JsonValue::Array(out)),
                Some(c) => {
                    return Err(LoaderError::InvalidConfig(format!(
                        "expected ',' or ']' got '{}' at byte {}",
                        c as char, self.pos
                    )))
                }
                None => {
                    return Err(LoaderError::InvalidConfig(
                        "unexpected EOF in array".to_string(),
                    ))
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, LoaderError> {
        self.skip_ws();
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            match self.bump() {
                Some(b'"') => return Ok(out),
                Some(b'\\') => self.consume_escape(&mut out)?,
                Some(b) => {
                    out.push(b as char);
                }
                None => {
                    return Err(LoaderError::InvalidConfig(
                        "unterminated string".to_string(),
                    ))
                }
            }
        }
    }

    /// Consume one `\<x>` escape sequence (already past the backslash).
    fn consume_escape(&mut self, out: &mut String) -> Result<(), LoaderError> {
        match self.bump() {
            Some(b'"') => out.push('"'),
            Some(b'\\') => out.push('\\'),
            Some(b'/') => out.push('/'),
            Some(b'n') => out.push('\n'),
            Some(b'r') => out.push('\r'),
            Some(b't') => out.push('\t'),
            Some(b'b') => out.push('\u{08}'),
            Some(b'f') => out.push('\u{0C}'),
            Some(b'u') => self.consume_unicode_escape(out)?,
            Some(c) => {
                return Err(LoaderError::InvalidConfig(format!(
                    "bad escape '\\{}'",
                    c as char
                )))
            }
            None => {
                return Err(LoaderError::InvalidConfig(
                    "unterminated escape".to_string(),
                ))
            }
        }
        Ok(())
    }

    /// Consume the 4 hex digits of a `\uXXXX` escape.
    fn consume_unicode_escape(&mut self, out: &mut String) -> Result<(), LoaderError> {
        let mut code: u32 = 0;
        for _ in 0..4 {
            let d = self
                .bump()
                .ok_or_else(|| LoaderError::InvalidConfig("truncated \\u escape".to_string()))?;
            let hv = hex_digit_value(d).ok_or_else(|| {
                LoaderError::InvalidConfig(format!("bad hex digit '{}' in \\u escape", d as char))
            })?;
            code = (code << 4) | hv as u32;
        }
        let c = char::from_u32(code).ok_or_else(|| {
            LoaderError::InvalidConfig(format!("invalid unicode codepoint U+{code:04X}"))
        })?;
        out.push(c);
        Ok(())
    }

    fn parse_number(&mut self) -> Result<JsonValue, LoaderError> {
        let start = self.pos;
        self.consume_optional_sign();
        self.consume_digits();
        self.consume_fraction_part();
        self.consume_exponent_part();
        let slice = &self.bytes[start..self.pos];
        let s = core::str::from_utf8(slice)
            .map_err(|_| LoaderError::InvalidConfig("non-utf8 number".to_string()))?;
        let n: f64 = s
            .parse()
            .map_err(|_| LoaderError::InvalidConfig(format!("bad number '{s}'")))?;
        Ok(JsonValue::Number(n))
    }

    fn consume_optional_sign(&mut self) {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
    }

    /// Advance past any run of ASCII digits.
    fn consume_digits(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    /// Advance past `.<digits>` if present.
    fn consume_fraction_part(&mut self) {
        if self.peek() == Some(b'.') {
            self.pos += 1;
            self.consume_digits();
        }
    }

    /// Advance past `(e|E)[+-]?<digits>` if present.
    fn consume_exponent_part(&mut self) {
        if !matches!(self.peek(), Some(b'e') | Some(b'E')) {
            return;
        }
        self.pos += 1;
        if matches!(self.peek(), Some(b'+') | Some(b'-')) {
            self.pos += 1;
        }
        self.consume_digits();
    }

    fn parse_bool(&mut self) -> Result<JsonValue, LoaderError> {
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(JsonValue::Bool(true))
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(JsonValue::Bool(false))
        } else {
            Err(LoaderError::InvalidConfig(
                "expected true/false".to_string(),
            ))
        }
    }

    fn parse_null(&mut self) -> Result<JsonValue, LoaderError> {
        if self.bytes[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(JsonValue::Null)
        } else {
            Err(LoaderError::InvalidConfig("expected null".to_string()))
        }
    }
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Gemma 3 4B-it style config (trimmed to the fields we parse,
    /// plus a few unrelated keys and a nested `rope_scaling` object
    /// to exercise the nested-object parser path).
    const GEMMA3_4B: &str = r#"{
        "architectures": ["Gemma3ForCausalLM"],
        "model_type": "gemma3",
        "num_hidden_layers": 34,
        "hidden_size": 2560,
        "intermediate_size": 10240,
        "num_attention_heads": 8,
        "num_key_value_heads": 4,
        "head_dim": 256,
        "vocab_size": 262144,
        "max_position_embeddings": 131072,
        "rope_theta": 1000000.0,
        "sliding_window": 1024,
        "sliding_window_pattern": 6,
        "rms_norm_eps": 1e-6,
        "bos_token_id": 2,
        "eos_token_id": [1, 107],
        "rope_scaling": {
            "type": "linear",
            "factor": 8.0
        },
        "torch_dtype": "bfloat16"
    }"#;

    /// Gemma 4 31B-it style config — larger dims, scalar `eos_token_id`.
    const GEMMA4_31B: &str = r#"{
        "architectures": ["Gemma4ForCausalLM"],
        "model_type": "gemma4",
        "num_hidden_layers": 56,
        "hidden_size": 5376,
        "intermediate_size": 21504,
        "num_attention_heads": 32,
        "num_key_value_heads": 8,
        "head_dim": 168,
        "vocab_size": 262144,
        "max_position_embeddings": 131072,
        "rope_theta": 1000000.0,
        "sliding_window": 4096,
        "sliding_window_pattern": 6,
        "rms_norm_eps": 0.000001,
        "bos_token_id": 2,
        "eos_token_id": 1
    }"#;

    /// Llama 3 8B style config — architecture-detected as Llama; no
    /// sliding window in the Gemma sense.
    const LLAMA3_8B: &str = r#"{
        "architectures": ["LlamaForCausalLM"],
        "model_type": "llama",
        "num_hidden_layers": 32,
        "hidden_size": 4096,
        "intermediate_size": 14336,
        "num_attention_heads": 32,
        "num_key_value_heads": 8,
        "vocab_size": 128256,
        "max_position_embeddings": 8192,
        "rope_theta": 500000.0,
        "rms_norm_eps": 1e-5,
        "bos_token_id": 128000,
        "eos_token_id": 128001
    }"#;

    #[test]
    fn prompt_pieces_fit_the_model() {
        let mut cfg = GraniteConfig::from_json(GRANITE_FIXTURE).unwrap();
        for (hidden, intermediate, vocab, expected) in [
            (1024, 2048, 100_352, 16),   // Granite 4.0 350M
            (2560, 8192, 100_352, 6),    // Granite 4.0 Micro
            (32, 64, 64, 16),            // the tiny test model
            (4096, 1 << 20, 100_352, 1), // nothing fits
            (usize::MAX, usize::MAX, usize::MAX, 1),
            (0, 0, 0, 16),
        ] {
            cfg.hidden_size = hidden;
            cfg.intermediate_size = intermediate;
            cfg.vocab_size = vocab;
            assert_eq!(cfg.prefill_chunk(), expected, "{hidden} {intermediate}");
        }
    }

    #[test]
    fn refuses_deep_nesting() {
        let nested = |n: usize| format!("{{\"x\":{}{}}}", "[".repeat(n), "]".repeat(n));
        let most = crate::llm::json::MAX_DEPTH - 1;
        assert!(parse_config_object(&nested(most)).is_ok());
        for n in [most + 1, 100_000] {
            let error = parse_config_object(&nested(n)).unwrap_err();
            assert!(format!("{error}").contains("nesting too deep"), "{error}");
        }
        // Side by side is no nesting.
        let wide = format!("{{\"x\":[{}[]]}}", "[],".repeat(1000));
        assert!(parse_config_object(&wide).is_ok());
    }

    #[test]
    fn detects_gemma3_architecture() {
        let arch = ModelArchitecture::detect(GEMMA3_4B).unwrap();
        assert_eq!(arch, ModelArchitecture::Gemma3);
    }

    #[test]
    fn detects_gemma4_architecture() {
        let arch = ModelArchitecture::detect(GEMMA4_31B).unwrap();
        assert_eq!(arch, ModelArchitecture::Gemma4);
    }

    #[test]
    fn detects_llama_architecture() {
        let arch = ModelArchitecture::detect(LLAMA3_8B).unwrap();
        assert_eq!(arch, ModelArchitecture::Llama);
    }

    #[test]
    fn detects_qwen_architecture() {
        let json = r#"{"architectures":["Qwen2ForCausalLM"]}"#;
        assert_eq!(
            ModelArchitecture::detect(json).unwrap(),
            ModelArchitecture::Qwen
        );
    }

    #[test]
    fn detects_unknown_architecture_as_soft() {
        let json = r#"{"architectures":["MysteryNetForCausalLM"]}"#;
        match ModelArchitecture::detect(json).unwrap() {
            ModelArchitecture::Unknown(s) => assert_eq!(s, "MysteryNetForCausalLM"),
            other => panic!("expected Unknown, got {other:?}"),
        }
    }

    #[test]
    fn detect_errors_on_missing_architectures_field() {
        let json = r#"{"model_type":"gemma3"}"#;
        let err = ModelArchitecture::detect(json).unwrap_err();
        assert!(matches!(err, LoaderError::InvalidConfig(_)));
    }

    #[test]
    fn parses_gemma3_4b_config() {
        let cfg = GemmaConfig::from_json(GEMMA3_4B).unwrap();
        assert_eq!(cfg.num_hidden_layers, 34);
        assert_eq!(cfg.hidden_size, 2560);
        assert_eq!(cfg.intermediate_size, 10240);
        assert_eq!(cfg.num_attention_heads, 8);
        assert_eq!(cfg.num_key_value_heads, 4);
        assert_eq!(cfg.head_dim, 256);
        assert_eq!(cfg.vocab_size, 262144);
        assert_eq!(cfg.max_position_embeddings, 131072);
        assert!((cfg.rope_theta - 1_000_000.0).abs() < 1.0);
        assert_eq!(cfg.sliding_window, 1024);
        assert_eq!(cfg.sliding_window_pattern, 6);
        assert!(cfg.rms_norm_eps > 0.0 && cfg.rms_norm_eps < 1e-5);
        assert_eq!(cfg.bos_token_id, 2);
        // eos_token_id is an array — first element wins.
        assert_eq!(cfg.eos_token_id, 1);
    }

    #[test]
    fn parses_gemma4_31b_config() {
        let cfg = GemmaConfig::from_json(GEMMA4_31B).unwrap();
        assert_eq!(cfg.num_hidden_layers, 56);
        assert_eq!(cfg.hidden_size, 5376);
        assert_eq!(cfg.num_attention_heads, 32);
        assert_eq!(cfg.num_key_value_heads, 8);
        assert_eq!(cfg.head_dim, 168);
        // scalar eos_token_id path
        assert_eq!(cfg.eos_token_id, 1);
        assert_eq!(cfg.sliding_window, 4096);
    }

    #[test]
    fn head_dim_defaults_to_hidden_div_heads_when_absent() {
        // Drop head_dim from a Gemma-ish config and check we fall
        // back to hidden_size / num_attention_heads.
        let json = r#"{
            "architectures":["Gemma3ForCausalLM"],
            "num_hidden_layers":2,
            "hidden_size":64,
            "intermediate_size":128,
            "num_attention_heads":4,
            "num_key_value_heads":2,
            "vocab_size":1000,
            "max_position_embeddings":512,
            "rope_theta":10000.0,
            "rms_norm_eps":0.00001,
            "bos_token_id":0,
            "eos_token_id":1
        }"#;
        let cfg = GemmaConfig::from_json(json).unwrap();
        assert_eq!(cfg.head_dim, 16);
        // sliding_window_pattern defaults to 6 when absent.
        assert_eq!(cfg.sliding_window_pattern, 6);
        // sliding_window missing -> 0.
        assert_eq!(cfg.sliding_window, 0);
    }

    #[test]
    fn missing_required_field_reports_name() {
        // No num_hidden_layers.
        let json = r#"{
            "architectures":["Gemma3ForCausalLM"],
            "hidden_size":64,
            "intermediate_size":128,
            "num_attention_heads":4,
            "num_key_value_heads":2,
            "vocab_size":1000,
            "max_position_embeddings":512,
            "rope_theta":10000.0,
            "rms_norm_eps":0.00001,
            "bos_token_id":0,
            "eos_token_id":1
        }"#;
        match GemmaConfig::from_json(json).unwrap_err() {
            LoaderError::InvalidConfig(msg) => {
                assert!(
                    msg.contains("num_hidden_layers"),
                    "message should name the missing field, got: {msg}"
                );
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
        }
    }

    #[test]
    fn validation_rejects_indivisible_hidden_size() {
        let json = r#"{
            "architectures":["Gemma3ForCausalLM"],
            "num_hidden_layers":2,
            "hidden_size":65,
            "intermediate_size":128,
            "num_attention_heads":4,
            "num_key_value_heads":2,
            "head_dim":16,
            "vocab_size":1000,
            "max_position_embeddings":512,
            "rope_theta":10000.0,
            "rms_norm_eps":0.00001,
            "bos_token_id":0,
            "eos_token_id":1
        }"#;
        let err = GemmaConfig::from_json(json).unwrap_err();
        match err {
            LoaderError::InvalidConfig(msg) => {
                assert!(msg.contains("hidden_size"));
                assert!(msg.contains("num_attention_heads"));
            }
            other => panic!("expected InvalidConfig, got {other:?}"),
        }
    }

    #[test]
    fn validation_rejects_gqa_mismatch() {
        // num_attention_heads (6) not divisible by num_key_value_heads (4).
        let json = r#"{
            "architectures":["Gemma3ForCausalLM"],
            "num_hidden_layers":2,
            "hidden_size":96,
            "intermediate_size":128,
            "num_attention_heads":6,
            "num_key_value_heads":4,
            "head_dim":16,
            "vocab_size":1000,
            "max_position_embeddings":512,
            "rope_theta":10000.0,
            "rms_norm_eps":0.00001,
            "bos_token_id":0,
            "eos_token_id":1
        }"#;
        let err = GemmaConfig::from_json(json).unwrap_err();
        assert!(matches!(err, LoaderError::InvalidConfig(_)));
    }

    #[test]
    fn validation_rejects_zero_num_hidden_layers() {
        let json = r#"{
            "architectures":["Gemma3ForCausalLM"],
            "num_hidden_layers":0,
            "hidden_size":64,
            "intermediate_size":128,
            "num_attention_heads":4,
            "num_key_value_heads":2,
            "head_dim":16,
            "vocab_size":1000,
            "max_position_embeddings":512,
            "rope_theta":10000.0,
            "rms_norm_eps":0.00001,
            "bos_token_id":0,
            "eos_token_id":1
        }"#;
        let err = GemmaConfig::from_json(json).unwrap_err();
        match err {
            LoaderError::InvalidConfig(msg) => assert!(msg.contains("num_hidden_layers")),
            other => panic!("expected InvalidConfig, got {other:?}"),
        }
    }

    #[test]
    fn validation_rejects_non_positive_rope_theta() {
        let json = r#"{
            "architectures":["Gemma3ForCausalLM"],
            "num_hidden_layers":2,
            "hidden_size":64,
            "intermediate_size":128,
            "num_attention_heads":4,
            "num_key_value_heads":2,
            "head_dim":16,
            "vocab_size":1000,
            "max_position_embeddings":512,
            "rope_theta":0.0,
            "rms_norm_eps":0.00001,
            "bos_token_id":0,
            "eos_token_id":1
        }"#;
        let err = GemmaConfig::from_json(json).unwrap_err();
        assert!(matches!(err, LoaderError::InvalidConfig(_)));
    }

    #[test]
    fn eos_token_id_scalar_path() {
        // Gemma 4 style scalar eos_token_id (already covered by the
        // 31B test but this is a focused regression).
        let cfg = GemmaConfig::from_json(GEMMA4_31B).unwrap();
        assert_eq!(cfg.eos_token_id, 1);
    }

    #[test]
    fn eos_token_id_array_path() {
        let cfg = GemmaConfig::from_json(GEMMA3_4B).unwrap();
        assert_eq!(cfg.eos_token_id, 1);
    }

    #[test]
    fn empty_eos_token_id_array_errors() {
        let json = r#"{
            "architectures":["Gemma3ForCausalLM"],
            "num_hidden_layers":2,
            "hidden_size":64,
            "intermediate_size":128,
            "num_attention_heads":4,
            "num_key_value_heads":2,
            "head_dim":16,
            "vocab_size":1000,
            "max_position_embeddings":512,
            "rope_theta":10000.0,
            "rms_norm_eps":0.00001,
            "bos_token_id":0,
            "eos_token_id":[]
        }"#;
        assert!(matches!(
            GemmaConfig::from_json(json).unwrap_err(),
            LoaderError::InvalidConfig(_)
        ));
    }

    #[test]
    fn llama_config_detects_as_llama_and_parses_as_gemma_shape() {
        // A Llama config doesn't have sliding_window, but otherwise the
        // Gemma parser can still extract it — we just don't call it
        // via the Gemma path in production. This test is belt and
        // braces to ensure the parser is tolerant.
        let arch = ModelArchitecture::detect(LLAMA3_8B).unwrap();
        assert_eq!(arch, ModelArchitecture::Llama);
        let cfg = GemmaConfig::from_json(LLAMA3_8B).unwrap();
        assert_eq!(cfg.num_hidden_layers, 32);
        assert_eq!(cfg.head_dim, 128); // derived: 4096 / 32
        assert_eq!(cfg.sliding_window, 0);
    }

    #[test]
    fn rejects_malformed_json() {
        let err = GemmaConfig::from_json("{ not valid json").unwrap_err();
        assert!(matches!(err, LoaderError::InvalidConfig(_)));
    }

    #[test]
    fn rejects_non_object_top_level() {
        let err = GemmaConfig::from_json("[1,2,3]").unwrap_err();
        assert!(matches!(err, LoaderError::InvalidConfig(_)));
    }

    #[test]
    fn nested_rope_scaling_object_does_not_break_parser() {
        // This is implicitly covered by `parses_gemma3_4b_config` but
        // guards against regressions in the nested-object path.
        let cfg = GemmaConfig::from_json(GEMMA3_4B).unwrap();
        assert_eq!(cfg.num_hidden_layers, 34);
    }

    // --- Granite ---

    const GRANITE_FIXTURE: &str = include_str!("../../tests/fixtures/granite-tiny/config.json");

    #[test]
    fn detects_granite_architecture() {
        assert_eq!(
            ModelArchitecture::detect(GRANITE_FIXTURE).unwrap(),
            ModelArchitecture::Granite
        );
        // The Granite 4 class is the same family; whether a particular
        // model is supported is decided when its configuration is parsed.
        assert_eq!(
            ModelArchitecture::detect(GRANITE4_FIXTURE).unwrap(),
            ModelArchitecture::Granite
        );
        // The mixture-of-experts class without "Hybrid" is not.
        let json = r#"{"architectures":["GraniteMoeForCausalLM"]}"#;
        assert_eq!(
            ModelArchitecture::detect(json).unwrap(),
            ModelArchitecture::Unknown("GraniteMoeForCausalLM".to_string())
        );
    }

    /// The pinned checkpoint's real `config.json`
    /// (`ibm-granite/granite-4.0-350m`).
    const GRANITE4_FIXTURE: &str =
        include_str!("../../tests/fixtures/granite-4.0-350m/config.json");

    #[test]
    fn parses_the_pinned_granite4_config() {
        let cfg = GraniteConfig::from_json(GRANITE4_FIXTURE).unwrap();
        assert_eq!(cfg.mlp, GraniteMlp::Shared);
        assert_eq!(cfg.num_hidden_layers, 28);
        assert_eq!(cfg.hidden_size, 1024);
        assert_eq!(cfg.intermediate_size, 2048);
        assert_eq!(cfg.num_attention_heads, 16);
        assert_eq!(cfg.num_key_value_heads, 4);
        assert_eq!(cfg.head_dim, 64);
        assert_eq!(cfg.vocab_size, 100352);
        assert_eq!(cfg.max_position_embeddings, 32768);
        assert_eq!(cfg.rope_theta, 10_000_000.0);
        assert_eq!(cfg.rms_norm_eps, 1e-5);
        assert_eq!(cfg.embedding_multiplier, 12.0);
        assert_eq!(cfg.attention_multiplier, 0.015625);
        assert_eq!(cfg.residual_multiplier, 0.263);
        assert_eq!(cfg.logits_scaling, 4.0);
        assert_eq!(cfg.eos_token_id, Some(100257));
    }

    #[test]
    fn granite4_variants_that_are_not_dense_attention_are_refused() {
        let with = |from: &str, to: &str| {
            assert!(GRANITE4_FIXTURE.contains(from), "{from}");
            GRANITE4_FIXTURE.replacen(from, to, 1)
        };
        for (from, to, expected) in [
            (
                "\"num_local_experts\": 0",
                "\"num_local_experts\": 32",
                "mixture-of-experts",
            ),
            (
                "\"position_embedding_type\": \"rope\"",
                "\"position_embedding_type\": null",
                "position_embedding_type",
            ),
            (
                "\"normalization_function\": \"rmsnorm\"",
                "\"normalization_function\": \"layernorm\"",
                "normalization_function",
            ),
            ("\"attention\",", "\"mamba\",", "mamba"),
        ] {
            let err = GraniteConfig::from_json(&with(from, to)).unwrap_err();
            assert!(
                matches!(&err, LoaderError::InvalidConfig(m)
                    if m.contains("unsupported Granite variant") && m.contains(expected)),
                "{to}: {err:?}"
            );
        }
        let err =
            GraniteConfig::from_json(&with("\"shared_intermediate_size\"", "\"x\"")).unwrap_err();
        assert!(
            format!("{err:?}").contains("shared_intermediate_size"),
            "{err:?}"
        );
    }

    #[test]
    fn parses_granite_fixture_config() {
        let cfg = GraniteConfig::from_json(GRANITE_FIXTURE).unwrap();
        assert_eq!(cfg.num_hidden_layers, 2);
        assert_eq!(cfg.hidden_size, 32);
        assert_eq!(cfg.intermediate_size, 64);
        assert_eq!(cfg.mlp, GraniteMlp::Separate);
        assert_eq!(cfg.num_attention_heads, 4);
        assert_eq!(cfg.num_key_value_heads, 2);
        assert_eq!(cfg.head_dim, 8);
        assert_eq!(cfg.vocab_size, 64);
        assert_eq!(cfg.max_position_embeddings, 64);
        assert_eq!(cfg.rope_theta, 10000.0);
        assert_eq!(cfg.rms_norm_eps, 1e-5);
        assert_eq!(cfg.embedding_multiplier, 12.0);
        assert_eq!(cfg.attention_multiplier, 0.25);
        assert_eq!(cfg.residual_multiplier, 0.22);
        assert_eq!(cfg.logits_scaling, 8.0);
        assert_eq!(cfg.eos_token_id, Some(0));
    }

    /// The fixture config with one top-level line removed or replaced.
    fn granite_with(key: &str, replacement: Option<&str>) -> String {
        let needle = format!("\"{key}\":");
        let lines: Vec<String> = GRANITE_FIXTURE
            .lines()
            .filter_map(|line| {
                if line.trim_start().starts_with(&needle) {
                    let comma = if line.trim_end().ends_with(',') {
                        ","
                    } else {
                        ""
                    };
                    replacement.map(|r| format!("  \"{key}\": {r}{comma}"))
                } else {
                    Some(line.to_string())
                }
            })
            .collect();
        lines.join("\n")
    }

    #[test]
    fn granite_missing_required_field_reports_name() {
        for key in [
            "num_hidden_layers",
            "hidden_size",
            "intermediate_size",
            "num_attention_heads",
            "max_position_embeddings",
            "rope_theta",
            "rms_norm_eps",
            "embedding_multiplier",
            "attention_multiplier",
            "residual_multiplier",
            "logits_scaling",
        ] {
            let err = GraniteConfig::from_json(&granite_with(key, None)).unwrap_err();
            match err {
                LoaderError::InvalidConfig(msg) => assert!(msg.contains(key), "{key}: {msg}"),
                other => panic!("{key}: unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn granite_optional_fields_default() {
        let cfg = GraniteConfig::from_json(&granite_with("num_key_value_heads", None)).unwrap();
        assert_eq!(cfg.num_key_value_heads, cfg.num_attention_heads);
        let cfg = GraniteConfig::from_json(&granite_with("eos_token_id", None)).unwrap();
        assert_eq!(cfg.eos_token_id, None);
    }

    #[test]
    fn granite_inconsistent_values_report_the_field() {
        let cases = [
            ("num_attention_heads", "5", "num_attention_heads"),
            ("num_key_value_heads", "3", "num_key_value_heads"),
            ("num_attention_heads", "0", "num_attention_heads"),
            ("num_attention_heads", "32", "head_dim"),
            ("hidden_size", "\"big\"", "hidden_size"),
            ("logits_scaling", "0", "logits_scaling"),
            ("attention_multiplier", "-1.0", "attention_multiplier"),
            ("vocab_size", "0", "vocab_size"),
        ];
        for (key, value, expected) in cases {
            let err = GraniteConfig::from_json(&granite_with(key, Some(value))).unwrap_err();
            match err {
                LoaderError::InvalidConfig(msg) => {
                    assert!(msg.contains(expected), "{key}={value}: {msg}")
                }
                other => panic!("{key}={value}: unexpected {other:?}"),
            }
        }
    }

    #[test]
    fn granite_oversized_values_report_the_field() {
        // Sizes no model has, including ones that saturate `usize`.
        for (key, value) in [
            ("max_position_embeddings", "1e15"),
            ("max_position_embeddings", "1e19"),
            ("max_position_embeddings", "1048577"),
            ("num_hidden_layers", "1e12"),
            ("num_hidden_layers", "1025"),
            ("hidden_size", "1e18"),
            ("intermediate_size", "1e12"),
            ("vocab_size", "16777217"),
            ("num_key_value_heads", "1e19"),
        ] {
            let err = GraniteConfig::from_json(&granite_with(key, Some(value))).unwrap_err();
            assert!(
                matches!(&err, LoaderError::InvalidConfig(m)
                    if m.contains(key) && m.contains("limit")),
                "{key}={value}: {err:?}"
            );
        }

        // The limits themselves are accepted.
        let mut cfg = GraniteConfig::from_json(GRANITE_FIXTURE).unwrap();
        cfg.max_position_embeddings = GraniteConfig::MAX_POSITIONS;
        cfg.num_hidden_layers = GraniteConfig::MAX_LAYERS;
        cfg.vocab_size = GraniteConfig::MAX_WIDTH;
        cfg.validate().unwrap();

        // Each in range, but the rotary tables they imply are not.
        cfg.head_dim = 256;
        cfg.hidden_size = cfg.num_attention_heads * 256;
        let err = cfg.validate().unwrap_err();
        assert!(
            matches!(&err, LoaderError::InvalidConfig(m) if m.contains("rotary tables")),
            "{err:?}"
        );
    }

    #[test]
    fn granite_rejects_non_attention_layers_and_unsupported_options() {
        let hybrid = granite_with(
            "hidden_act",
            Some("\"silu\",\n  \"layer_types\": [\"mamba\", \"attention\"]"),
        );
        let err = GraniteConfig::from_json(&hybrid).unwrap_err();
        assert!(
            matches!(&err, LoaderError::InvalidConfig(m)
                if m.contains("unsupported Granite variant") && m.contains("mamba")),
            "{err:?}"
        );

        // All-attention layer lists are fine.
        let plain = granite_with(
            "hidden_act",
            Some("\"silu\",\n  \"layer_types\": [\"attention\", \"attention\"]"),
        );
        assert!(GraniteConfig::from_json(&plain).is_ok());

        for (key, value, expected) in [
            ("hidden_act", "\"gelu\"", "hidden_act"),
            ("attention_bias", "true", "attention_bias"),
            ("mlp_bias", "true", "mlp_bias"),
        ] {
            let err = GraniteConfig::from_json(&granite_with(key, Some(value))).unwrap_err();
            assert!(
                matches!(&err, LoaderError::InvalidConfig(m) if m.contains(expected)),
                "{key}: {err:?}"
            );
        }
    }
}
