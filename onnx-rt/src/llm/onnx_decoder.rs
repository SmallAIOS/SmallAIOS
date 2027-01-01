// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! [`DecoderStep`] over an ONNX decoder-only [`Session`].
//!
//! Two graph shapes are supported, detected from the input names:
//!
//! - **KV-threaded** — the graph has `past_key_values.*` inputs and
//!   matching `present.*` outputs (the HuggingFace Optimum export
//!   layout). Each call feeds only the new tokens plus the cache from the
//!   previous call, so a step costs one token of work.
//! - **Stateless** — the graph takes only the token sequence. Every call
//!   re-runs the whole history. Correct, but quadratic; fine for small
//!   models and tests.
//!
//! Optional `attention_mask` and `position_ids` inputs are filled in when
//! the graph declares them.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::generation::{DecoderError, DecoderStep};
use crate::session::{InferenceInput, Session};
use crate::tensor::{DataType, Tensor, TensorShape};
use smallaios_sched_types::work_gate::{self, Work};

const PAST_PREFIX: &str = "past_key_values.";
const PRESENT_PREFIX: &str = "present.";

/// One `past_key_values.*` input and where its successor comes from.
struct KvSlot {
    /// Input name, e.g. `past_key_values.0.key`.
    input: String,
    /// Output name carrying the updated cache, e.g. `present.0.key`.
    output: String,
    /// Cache tensor to feed on the next call.
    state: Tensor,
    /// The empty cache this slot starts from.
    empty: Tensor,
}

/// Drives an ONNX decoder session one token at a time.
pub struct OnnxDecoder<'a> {
    session: &'a Session,
    ids_input: String,
    mask_input: Option<String>,
    position_input: Option<String>,
    logits_output: String,
    slots: Vec<KvSlot>,
    /// Every token seen since the last reset.
    history: Vec<u32>,
    max_context: Option<usize>,
}

impl<'a> OnnxDecoder<'a> {
    /// Wraps an initialized session.
    ///
    /// Fails when the session's inputs and outputs do not look like a
    /// decoder: no token input, no logits output, a cache input with no
    /// matching output, or a cache input whose shape leaves anything but
    /// the batch and sequence axes symbolic.
    pub fn new(session: &'a Session) -> Result<Self, DecoderError> {
        let inputs = session.input_names();
        let outputs = session.output_names();
        let shapes = session.input_shapes();

        let mut ids_input = None;
        let mut mask_input = None;
        let mut position_input = None;
        let mut slots = Vec::new();

        for (index, name) in inputs.iter().enumerate() {
            if let Some(suffix) = name.strip_prefix(PAST_PREFIX) {
                let output = format!("{}{}", PRESENT_PREFIX, suffix);
                if !outputs.contains(&output) {
                    return Err(backend(format!(
                        "cache input `{}` has no `{}` output",
                        name, output
                    )));
                }
                let shape = shapes.get(index).ok_or_else(|| {
                    backend(format!("cache input `{}` has no declared shape", name))
                })?;
                let empty = empty_cache(name, shape)?;
                slots.push(KvSlot {
                    input: name.clone(),
                    output,
                    state: empty.clone(),
                    empty,
                });
            } else if name == "attention_mask" {
                mask_input = Some(name.clone());
            } else if name == "position_ids" {
                position_input = Some(name.clone());
            } else if name == "input_ids" || ids_input.is_none() {
                ids_input = Some(name.clone());
            } else {
                return Err(backend(format!("unrecognised model input `{}`", name)));
            }
        }

        let ids_input = ids_input.ok_or_else(|| backend(String::from("no token input")))?;
        let logits_output = outputs
            .iter()
            .find(|n| n.as_str() == "logits")
            .or_else(|| outputs.iter().find(|n| !n.starts_with(PRESENT_PREFIX)))
            .cloned()
            .ok_or_else(|| backend(String::from("no logits output")))?;

        Ok(Self {
            session,
            ids_input,
            mask_input,
            position_input,
            logits_output,
            slots,
            history: Vec::new(),
            max_context: None,
        })
    }

    /// Sets the context window. Calls that would exceed it return
    /// [`DecoderError::ContextOverflow`] instead of reaching the model.
    pub fn with_max_context(mut self, max_context: usize) -> Self {
        self.max_context = Some(max_context);
        self
    }

    /// Returns `true` when the session threads a KV cache.
    pub fn uses_kv_cache(&self) -> bool {
        !self.slots.is_empty()
    }

    /// Number of tokens the model has seen since the last reset.
    pub fn position(&self) -> usize {
        self.history.len()
    }

    fn advance(&mut self, work: &Work<'_>, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        if tokens.is_empty() {
            return Err(DecoderError::EmptyPrompt);
        }
        let past = self.history.len();
        let total = past + tokens.len();
        if self.max_context.is_some_and(|max| total > max) {
            return Err(DecoderError::ContextOverflow);
        }

        // With a cache the model sees only the new tokens; without one it
        // sees everything again.
        let cached = self.uses_kv_cache();
        let mut fed: Vec<u32> = Vec::with_capacity(total);
        if !cached {
            fed.extend_from_slice(&self.history);
        }
        fed.extend_from_slice(tokens);
        let first_position = if cached { past } else { 0 };

        let mut inputs = Vec::with_capacity(3 + self.slots.len());
        inputs.push(InferenceInput {
            name: self.ids_input.clone(),
            tensor: int64_row(&self.ids_input, fed.iter().map(|&t| i64::from(t))),
        });
        if let Some(name) = &self.mask_input {
            // The mask always spans cached and new positions.
            inputs.push(InferenceInput {
                name: name.clone(),
                tensor: int64_row(name, core::iter::repeat_n(1, total)),
            });
        }
        if let Some(name) = &self.position_input {
            let positions = (first_position..first_position + fed.len()).map(|p| p as i64);
            inputs.push(InferenceInput {
                name: name.clone(),
                tensor: int64_row(name, positions),
            });
        }
        for slot in &self.slots {
            inputs.push(InferenceInput {
                name: slot.input.clone(),
                tensor: slot.state.clone(),
            });
        }

        let outputs = self
            .session
            .run_within(work, &inputs)
            .map_err(DecoderError::from)?;

        let mut logits = None;
        let mut next_states: Vec<Option<Tensor>> = vec![None; self.slots.len()];
        for output in outputs {
            if output.name == self.logits_output {
                logits = Some(last_position_logits(&output.tensor)?);
            } else if let Some(i) = self.slots.iter().position(|s| s.output == output.name) {
                next_states[i] = Some(output.tensor);
            }
        }
        let logits = logits
            .ok_or_else(|| backend(format!("model returned no `{}` output", self.logits_output)))?;

        // Commit only once the whole call has succeeded, so a failed run
        // leaves the decoder where it was.
        let mut committed = Vec::with_capacity(self.slots.len());
        for (slot, state) in self.slots.iter().zip(next_states) {
            let mut state = state
                .ok_or_else(|| backend(format!("model returned no `{}` output", slot.output)))?;
            state.name = slot.input.clone();
            committed.push(state);
        }
        for (slot, state) in self.slots.iter_mut().zip(committed) {
            slot.state = state;
        }
        self.history.extend_from_slice(tokens);
        Ok(logits)
    }
}

impl DecoderStep for OnnxDecoder<'_> {
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        let work = work_gate::begin().map_err(DecoderError::Refused)?;
        self.reset();
        self.advance(&work, tokens)
    }

    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
        if self.history.is_empty() {
            return Err(DecoderError::EmptyPrompt);
        }
        let work = work_gate::join().map_err(DecoderError::Stopped)?;
        self.advance(&work, &[token])
    }

    fn reset(&mut self) {
        self.history.clear();
        for slot in &mut self.slots {
            slot.state = slot.empty.clone();
        }
    }
}

fn backend(message: String) -> DecoderError {
    DecoderError::Backend(message)
}

/// Builds a `[1, n]` int64 tensor.
fn int64_row(name: &str, values: impl Iterator<Item = i64>) -> Tensor {
    let mut raw = Vec::new();
    let mut count = 0i64;
    for value in values {
        raw.extend_from_slice(&value.to_le_bytes());
        count += 1;
    }
    let mut tensor = Tensor::new(
        DataType::Int64,
        TensorShape::new(vec![1, count]),
        String::from(name),
    );
    tensor.raw_data = raw;
    tensor
}

/// Builds the zero-length cache tensor a slot starts from.
///
/// A cache input is declared as `[batch, heads, past_len, head_dim]` with
/// batch and past length symbolic. Batch becomes 1 and past length 0;
/// any other symbolic axis cannot be guessed and is an error.
fn empty_cache(name: &str, declared: &[i64]) -> Result<Tensor, DecoderError> {
    if declared.len() != 4 {
        return Err(backend(format!(
            "cache input `{}` has rank {}, expected 4",
            name,
            declared.len()
        )));
    }
    if declared[1] <= 0 || declared[3] <= 0 {
        return Err(backend(format!(
            "cache input `{}` has a symbolic head count or head size",
            name
        )));
    }
    Ok(Tensor::new(
        DataType::Float,
        TensorShape::new(vec![1, declared[1], 0, declared[3]]),
        String::from(name),
    ))
}

/// Extracts the logits of the final sequence position.
///
/// Accepts `[batch, seq, vocab]`, `[seq, vocab]` or `[vocab]`.
fn last_position_logits(tensor: &Tensor) -> Result<Vec<f32>, DecoderError> {
    if tensor.data_type != DataType::Float {
        return Err(backend(format!(
            "logits are {}, expected float",
            tensor.data_type.name()
        )));
    }
    let vocab = match tensor.shape.dims.last() {
        Some(&v) if v > 0 => v as usize,
        _ => return Err(backend(String::from("logits have no vocabulary axis"))),
    };
    let bytes = &tensor.raw_data;
    let width = vocab * 4;
    if bytes.len() < width || !bytes.len().is_multiple_of(width) {
        return Err(backend(format!(
            "logits payload of {} bytes does not hold rows of {} values",
            bytes.len(),
            vocab
        )));
    }
    Ok(bytes[bytes.len() - width..]
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::generation::{FinishReason, GenerationConfig, GenerationLoop};
    use crate::llm::sampling::SamplingParams;
    use crate::llm::tokenizer::Tokenizer;
    use crate::onnx_types::{
        AttributeProto, AttributeType, GraphProto, ModelProto, NodeProto, OperatorSetIdProto,
        TensorProto, ValueInfoProto, CURRENT_IR_VERSION,
    };
    use crate::session::SessionConfig;

    const VOCAB: usize = 5;

    /// Row `t` of the table puts the largest logit on token `t + 1`, so
    /// the greedy continuation of `t` is `(t + 1) % VOCAB`.
    fn successor_table() -> TensorProto {
        let mut data = vec![0.0f32; VOCAB * VOCAB];
        for t in 0..VOCAB {
            data[t * VOCAB + (t + 1) % VOCAB] = 10.0;
        }
        TensorProto {
            dims: vec![VOCAB as i64, VOCAB as i64],
            data_type: 1,
            name: String::from("table"),
            float_data: data,
            ..TensorProto::default()
        }
    }

    fn value(name: &str, elem_type: i32, shape: &[i64]) -> ValueInfoProto {
        ValueInfoProto {
            name: String::from(name),
            elem_type,
            shape: shape.to_vec(),
        }
    }

    fn node(op: &str, inputs: &[&str], outputs: &[&str]) -> NodeProto {
        NodeProto {
            op_type: String::from(op),
            name: format!("{}_{}", op, outputs[0]),
            input: inputs.iter().map(|s| String::from(*s)).collect(),
            output: outputs.iter().map(|s| String::from(*s)).collect(),
            ..NodeProto::default()
        }
    }

    fn int_attr(name: &str, value: i64) -> AttributeProto {
        AttributeProto {
            name: String::from(name),
            attr_type: AttributeType::Int,
            i: value,
            ..AttributeProto::default()
        }
    }

    fn model(graph: GraphProto) -> ModelProto {
        ModelProto {
            ir_version: CURRENT_IR_VERSION,
            opset_import: vec![OperatorSetIdProto {
                domain: String::new(),
                version: 17,
            }],
            producer_name: String::from("test"),
            producer_version: String::from("1.0"),
            domain: String::new(),
            model_version: 1,
            doc_string: String::new(),
            graph: Some(graph),
        }
    }

    /// `logits = table[input_ids]` — a stateless bigram model.
    fn stateless_model() -> ModelProto {
        model(GraphProto {
            name: String::from("bigram"),
            node: vec![node("Gather", &["table", "input_ids"], &["logits"])],
            input: vec![value("input_ids", 7, &[-1, -1])],
            output: vec![value("logits", 1, &[-1, -1, VOCAB as i64])],
            initializer: vec![successor_table()],
        })
    }

    /// The bigram model plus one cache slot that grows by the number of
    /// tokens fed, and an attention mask the graph ignores.
    fn cached_model() -> ModelProto {
        let mut concat = node(
            "Concat",
            &["past_key_values.0.key", "fresh"],
            &["present.0.key"],
        );
        concat.attribute.push(int_attr("axis", 2));
        let mut cast = node("Cast", &["ids4"], &["fresh"]);
        cast.attribute.push(int_attr("to", 1));
        model(GraphProto {
            name: String::from("bigram-kv"),
            node: vec![
                node("Gather", &["table", "input_ids"], &["logits"]),
                // [1, n] -> [1, 1, n, 1]
                node("Reshape", &["input_ids", "cache_shape"], &["ids4"]),
                cast,
                concat,
            ],
            input: vec![
                value("input_ids", 7, &[-1, -1]),
                value("attention_mask", 7, &[-1, -1]),
                value("past_key_values.0.key", 1, &[-1, 1, -1, 1]),
            ],
            output: vec![
                value("logits", 1, &[-1, -1, VOCAB as i64]),
                value("present.0.key", 1, &[-1, 1, -1, 1]),
            ],
            initializer: vec![
                successor_table(),
                TensorProto {
                    dims: vec![4],
                    data_type: 7,
                    name: String::from("cache_shape"),
                    raw_data: [1i64, 1, -1, 1]
                        .iter()
                        .flat_map(|v| v.to_le_bytes())
                        .collect(),
                    ..TensorProto::default()
                },
            ],
        })
    }

    fn session(model: &ModelProto) -> Session {
        let mut session = Session::new(SessionConfig::default()).unwrap();
        session.initialize(model).unwrap();
        session
    }

    fn argmax(logits: &[f32]) -> u32 {
        let mut best = 0;
        for (i, &v) in logits.iter().enumerate() {
            if v > logits[best] {
                best = i;
            }
        }
        best as u32
    }

    #[test]
    fn stateless_decoder_follows_the_successor_table() {
        let model = stateless_model();
        let session = session(&model);
        let mut decoder = OnnxDecoder::new(&session).unwrap();
        assert!(!decoder.uses_kv_cache());

        let logits = decoder.prefill(&[0, 1]).unwrap();
        assert_eq!(logits.len(), VOCAB);
        assert_eq!(argmax(&logits), 2);
        assert_eq!(argmax(&decoder.step(2).unwrap()), 3);
        assert_eq!(argmax(&decoder.step(4).unwrap()), 0);
        assert_eq!(decoder.position(), 4);
    }

    #[test]
    fn cached_decoder_feeds_only_new_tokens_and_threads_the_cache() {
        let model = cached_model();
        let session = session(&model);
        let mut decoder = OnnxDecoder::new(&session).unwrap();
        assert!(decoder.uses_kv_cache());

        assert_eq!(argmax(&decoder.prefill(&[3, 0, 1]).unwrap()), 2);
        assert_eq!(decoder.slots[0].state.shape.dims, vec![1, 1, 3, 1]);

        assert_eq!(argmax(&decoder.step(2).unwrap()), 3);
        assert_eq!(argmax(&decoder.step(3).unwrap()), 4);

        // The cache holds every token fed so far, in order, which is only
        // true if each call passed the previous call's output back in.
        let state = &decoder.slots[0].state;
        assert_eq!(state.shape.dims, vec![1, 1, 5, 1]);
        let cached: Vec<f32> = state
            .raw_data
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        assert_eq!(cached, vec![3.0, 0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn reset_and_prefill_start_from_an_empty_cache() {
        let model = cached_model();
        let session = session(&model);
        let mut decoder = OnnxDecoder::new(&session).unwrap();
        decoder.prefill(&[1, 2, 3]).unwrap();
        decoder.reset();
        assert_eq!(decoder.position(), 0);
        assert_eq!(decoder.slots[0].state.shape.dims, vec![1, 1, 0, 1]);

        decoder.prefill(&[1, 2, 3]).unwrap();
        decoder.prefill(&[4]).unwrap();
        assert_eq!(decoder.slots[0].state.shape.dims, vec![1, 1, 1, 1]);
    }

    #[test]
    fn step_before_prefill_and_empty_prefill_are_rejected() {
        let model = stateless_model();
        let session = session(&model);
        let mut decoder = OnnxDecoder::new(&session).unwrap();
        assert_eq!(decoder.step(1), Err(DecoderError::EmptyPrompt));
        assert_eq!(decoder.prefill(&[]), Err(DecoderError::EmptyPrompt));
    }

    #[test]
    fn context_limit_is_enforced_without_losing_state() {
        let model = cached_model();
        let session = session(&model);
        let mut decoder = OnnxDecoder::new(&session).unwrap().with_max_context(3);
        assert_eq!(
            decoder.prefill(&[0, 1, 2, 3]),
            Err(DecoderError::ContextOverflow)
        );
        decoder.prefill(&[0, 1, 2]).unwrap();
        assert_eq!(decoder.step(3), Err(DecoderError::ContextOverflow));
        assert_eq!(decoder.position(), 3);
        assert_eq!(decoder.slots[0].state.shape.dims, vec![1, 1, 3, 1]);
    }

    #[test]
    fn a_failed_run_leaves_the_decoder_unchanged() {
        let model = stateless_model();
        let session = session(&model);
        let mut decoder = OnnxDecoder::new(&session).unwrap();
        decoder.prefill(&[0]).unwrap();
        // Token 99 is outside the table, so Gather fails.
        assert!(matches!(decoder.step(99), Err(DecoderError::Backend(_))));
        assert_eq!(decoder.position(), 1);
        assert_eq!(argmax(&decoder.step(1).unwrap()), 2);
    }

    #[test]
    fn graphs_that_are_not_decoders_are_rejected() {
        // Cache input without a matching output.
        let mut orphan = cached_model();
        orphan.graph.as_mut().unwrap().output.truncate(1);
        orphan.graph.as_mut().unwrap().node.truncate(1);
        let session_orphan = session(&orphan);
        assert!(matches!(
            OnnxDecoder::new(&session_orphan),
            Err(DecoderError::Backend(_))
        ));

        // Cache input whose head count is symbolic.
        let mut symbolic = cached_model();
        symbolic.graph.as_mut().unwrap().input[2].shape = vec![-1, -1, -1, 1];
        let session_symbolic = session(&symbolic);
        assert!(matches!(
            OnnxDecoder::new(&session_symbolic),
            Err(DecoderError::Backend(_))
        ));
    }

    #[test]
    fn logits_extraction_checks_type_and_size() {
        let mut ints = Tensor::new(
            DataType::Int64,
            TensorShape::new(vec![1, 2]),
            String::from("logits"),
        );
        ints.raw_data = vec![0; 16];
        assert!(last_position_logits(&ints).is_err());

        let mut ragged = Tensor::new(
            DataType::Float,
            TensorShape::new(vec![1, 1, 3]),
            String::from("logits"),
        );
        ragged.raw_data = vec![0; 8];
        assert!(last_position_logits(&ragged).is_err());

        let mut two_rows = Tensor::new(
            DataType::Float,
            TensorShape::new(vec![1, 2, 2]),
            String::from("logits"),
        );
        two_rows.raw_data = [1.0f32, 2.0, 3.0, 4.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        assert_eq!(last_position_logits(&two_rows).unwrap(), vec![3.0, 4.0]);
    }

    #[test]
    fn generation_loop_runs_over_an_onnx_session() {
        // Five single-character tokens; token 4 is the end marker.
        let tokenizer = Tokenizer::from_json(
            r#"{"model":{"type":"BPE","vocab":{"a":0,"b":1,"c":2,"d":3,"<eos>":4},"merges":[]},
                "added_tokens":[{"id":4,"content":"<eos>","special":true}]}"#,
        )
        .unwrap();
        let model = cached_model();
        let session = session(&model);
        let mut decoder = OnnxDecoder::new(&session).unwrap();

        let config = GenerationConfig {
            max_tokens: 16,
            eos_token_ids: vec![4],
            stop_sequences: Vec::new(),
            sampling: SamplingParams::greedy(),
        };
        let mut streamed = String::new();
        let output = GenerationLoop::new(&mut decoder, &tokenizer)
            .generate(&tokenizer.encode("a"), &config, &mut |piece: &str| {
                streamed.push_str(piece);
                true
            })
            .unwrap();

        assert_eq!(output.text, "bcd");
        assert_eq!(streamed, "bcd");
        assert_eq!(output.finish_reason, FinishReason::Stop);
        assert_eq!(output.prompt_tokens, 1);
        assert_eq!(output.completion_tokens, 4); // b, c, d and the end marker
    }
}
