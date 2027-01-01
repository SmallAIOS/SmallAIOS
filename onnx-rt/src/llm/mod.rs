// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Text-side components for language-model inference.
//!
//! Everything here is `no_std` + `alloc` with no dependencies and no
//! feature gate, so bare-metal targets can generate text without the
//! container:
//!
//! - [`tokenizer`] — BPE tokenizer loading HuggingFace `tokenizer.json`
//! - [`prompt_templates`] — chat messages → model-specific prompt text
//! - [`sampling`] — greedy, temperature, top-k and top-p sampling
//! - [`generation`] — the autoregressive loop over a [`DecoderStep`]
//! - [`report`] — tokens per second from measured times
//! - [`onnx_decoder`] — [`DecoderStep`] over an ONNX [`crate::session::Session`]
//!
//! See `openspec/changes/llm-api-translation-v1/design.md` (D10, D11).

pub mod generation;
pub mod json;
pub mod onnx_decoder;
pub mod prompt_templates;
pub mod report;
pub mod sampling;
pub mod tokenizer;
mod unicode_letters;

pub use generation::{
    DecoderError, DecoderStep, FinishReason, GenerationConfig, GenerationLoop, GenerationOutput,
};
pub use onnx_decoder::OnnxDecoder;
pub use prompt_templates::{ChatMessage, ChatRole, PromptTemplate, TemplateKind};
pub use sampling::{Sampler, SamplingParams};
pub use tokenizer::{Tokenizer, TokenizerError};
