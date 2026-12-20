// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Autoregressive text generation over a [`DecoderStep`].
//!
//! The loop is a host-side loop (not an ONNX `Loop` operator): it
//! prefills the prompt, then repeatedly samples a token, checks the
//! stop conditions, emits newly completed text and advances the model
//! by one token. It does not know where the model runs or how its
//! key/value cache is stored; that is the [`DecoderStep`]
//! implementation's concern.

use alloc::string::String;
use alloc::vec::Vec;

use super::sampling::{Sampler, SamplingParams};
use super::tokenizer::Tokenizer;

/// Errors a decoder can report to the generation loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecoderError {
    /// The request would exceed the model's maximum context length.
    ContextOverflow,
    /// The prompt contained no tokens.
    EmptyPrompt,
    /// The model back end failed.
    Backend(String),
}

impl core::fmt::Display for DecoderError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            DecoderError::ContextOverflow => write!(f, "context length exceeded"),
            DecoderError::EmptyPrompt => write!(f, "prompt is empty"),
            DecoderError::Backend(m) => write!(f, "decoder failed: {m}"),
        }
    }
}

/// A language model that can be advanced token by token.
///
/// Both methods return the logits for the position **after** the last
/// token consumed: one `f32` per vocabulary entry.
pub trait DecoderStep {
    /// Discard any cached state and consume `tokens` as a fresh prompt.
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError>;
    /// Consume one further token, reusing cached state.
    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError>;
    /// Discard cached state.
    fn reset(&mut self);
}

/// Why generation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    /// The model produced an end-of-sequence token.
    Stop,
    /// The token limit (or the model's context limit) was reached.
    MaxTokens,
    /// A caller-supplied stop sequence appeared in the output.
    StopSequence,
    /// The text callback asked to stop (for example because the client
    /// of a streamed response went away).
    Cancelled,
}

/// Parameters for one generation request.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerationConfig {
    /// Maximum number of new tokens to produce.
    pub max_tokens: usize,
    /// Token ids that end generation. They are not part of the output.
    pub eos_token_ids: Vec<u32>,
    /// Strings that end generation. Output is cut before the match.
    pub stop_sequences: Vec<String>,
    /// Sampling parameters.
    pub sampling: SamplingParams,
}

/// The result of one generation request.
#[derive(Debug, Clone, PartialEq)]
pub struct GenerationOutput {
    /// Generated token ids (without any end-of-sequence token).
    pub tokens: Vec<u32>,
    /// Generated text, special tokens removed, cut before a stop sequence.
    pub text: String,
    /// Why generation ended.
    pub finish_reason: FinishReason,
    /// The stop sequence that ended generation, when
    /// `finish_reason` is [`FinishReason::StopSequence`].
    pub stop_sequence: Option<String>,
    /// Number of prompt tokens consumed.
    pub prompt_tokens: usize,
    /// Number of tokens the model produced (including a final
    /// end-of-sequence token, which is not in `tokens`).
    pub completion_tokens: usize,
}

/// Drives a [`DecoderStep`] to produce text.
pub struct GenerationLoop<'a, D: DecoderStep + ?Sized> {
    decoder: &'a mut D,
    tokenizer: &'a Tokenizer,
}

/// Length of the longest prefix of `bytes` that is valid UTF-8.
fn valid_utf8_len(bytes: &[u8]) -> usize {
    match core::str::from_utf8(bytes) {
        Ok(_) => bytes.len(),
        Err(e) => e.valid_up_to(),
    }
}

/// Byte offset of the first occurrence of `needle` in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Length of the longest suffix of `text` that is a proper prefix of
/// any stop sequence: text that must be held back because the next
/// tokens might complete a stop sequence.
fn held_back(text: &[u8], stops: &[String]) -> usize {
    let mut hold = 0;
    for stop in stops {
        let s = stop.as_bytes();
        let max = s.len().saturating_sub(1).min(text.len());
        for len in (hold + 1..=max).rev() {
            if text[text.len() - len..] == s[..len] {
                hold = len;
                break;
            }
        }
    }
    hold
}

impl<'a, D: DecoderStep + ?Sized> GenerationLoop<'a, D> {
    /// Create a loop over `decoder`, detokenizing with `tokenizer`.
    pub fn new(decoder: &'a mut D, tokenizer: &'a Tokenizer) -> Self {
        GenerationLoop { decoder, tokenizer }
    }

    /// Generate a completion for `prompt_tokens`.
    ///
    /// `on_text` is called with each newly completed piece of output
    /// text, in order, as soon as it is known not to be part of a stop
    /// sequence and to end on a character boundary. The concatenation
    /// of all pieces equals [`GenerationOutput::text`].
    ///
    /// `on_text` returns whether to keep going. Returning `false` ends
    /// generation before the next token is computed, with
    /// [`FinishReason::Cancelled`]; the output holds what was produced
    /// up to that point.
    pub fn generate(
        &mut self,
        prompt_tokens: &[u32],
        config: &GenerationConfig,
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<GenerationOutput, DecoderError> {
        if prompt_tokens.is_empty() {
            return Err(DecoderError::EmptyPrompt);
        }
        let mut sampler = Sampler::new(config.sampling);
        let stops: Vec<String> = config
            .stop_sequences
            .iter()
            .filter(|s| !s.is_empty())
            .cloned()
            .collect();

        let mut tokens: Vec<u32> = Vec::new();
        let mut bytes: Vec<u8> = Vec::new();
        let mut emitted = 0usize;
        let mut completion_tokens = 0usize;
        let mut finish = FinishReason::MaxTokens;
        let mut stop_sequence: Option<String> = None;

        if config.max_tokens > 0 {
            let mut logits = self.decoder.prefill(prompt_tokens)?;
            loop {
                let Some(next) = sampler.sample(&logits) else {
                    return Err(DecoderError::Backend(String::from(
                        "model produced no usable logits",
                    )));
                };
                completion_tokens += 1;
                if config.eos_token_ids.contains(&next) {
                    finish = FinishReason::Stop;
                    break;
                }
                tokens.push(next);
                bytes.extend_from_slice(&self.tokenizer.decode_bytes(&[next], true));

                // Stop-sequence check. A match can start no earlier than
                // (longest stop − 1) bytes before the text already emitted.
                let longest = stops.iter().map(String::len).max().unwrap_or(0);
                let scan_from = emitted.saturating_sub(longest.saturating_sub(1));
                let hit = stops
                    .iter()
                    .filter_map(|s| {
                        find(&bytes[scan_from..], s.as_bytes()).map(|p| (p + scan_from, s))
                    })
                    .min_by_key(|&(pos, _)| pos);
                if let Some((pos, matched)) = hit {
                    bytes.truncate(pos.max(emitted));
                    stop_sequence = Some(matched.clone());
                    finish = FinishReason::StopSequence;
                    break;
                }

                // Emit what is complete and cannot begin a stop sequence.
                let valid = valid_utf8_len(&bytes);
                let safe =
                    valid - held_back(&bytes[..valid], &stops).min(valid - emitted.min(valid));
                if safe > emitted {
                    // `safe` may fall inside a character when a stop
                    // sequence starts mid-character; back up to a boundary.
                    let mut end = safe;
                    while end > emitted && core::str::from_utf8(&bytes[emitted..end]).is_err() {
                        end -= 1;
                    }
                    if let Ok(piece) = core::str::from_utf8(&bytes[emitted..end]) {
                        if !piece.is_empty() {
                            let keep_going = on_text(piece);
                            emitted = end;
                            if !keep_going {
                                finish = FinishReason::Cancelled;
                                break;
                            }
                        }
                    }
                }

                if completion_tokens >= config.max_tokens {
                    finish = FinishReason::MaxTokens;
                    break;
                }
                logits = match self.decoder.step(next) {
                    Ok(l) => l,
                    // Running out of context mid-generation is a length stop.
                    Err(DecoderError::ContextOverflow) => {
                        finish = FinishReason::MaxTokens;
                        break;
                    }
                    Err(e) => return Err(e),
                };
            }
        }

        // Flush the tail. Incomplete trailing bytes become U+FFFD.
        let tail = String::from_utf8_lossy(&bytes[emitted..]).into_owned();
        if !tail.is_empty() {
            on_text(&tail);
        }
        let mut text = String::from_utf8_lossy(&bytes[..emitted]).into_owned();
        text.push_str(&tail);

        Ok(GenerationOutput {
            tokens,
            text,
            finish_reason: finish,
            stop_sequence,
            prompt_tokens: prompt_tokens.len(),
            completion_tokens,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::ToString;
    use alloc::vec;

    /// A tokenizer whose vocabulary is the 256 byte-characters plus
    /// `<eos>` (id 256, special). Token id == byte value.
    fn byte_tokenizer() -> Tokenizer {
        let mut vocab = Vec::new();
        for b in 0..=255u32 {
            // Mirror the GPT-2 byte table: direct bytes map to themselves.
            let direct = matches!(b, 0x21..=0x7E | 0xA1..=0xAC | 0xAE..=0xFF);
            let c = if direct {
                char::from_u32(b).unwrap()
            } else {
                let n = (0..b)
                    .filter(|i| !matches!(i, 0x21..=0x7E | 0xA1..=0xAC | 0xAE..=0xFF))
                    .count() as u32;
                char::from_u32(256 + n).unwrap()
            };
            let escaped = match c {
                '"' => "\\\"".to_string(),
                '\\' => "\\\\".to_string(),
                c => c.to_string(),
            };
            vocab.push(format!("\"{escaped}\":{b}"));
        }
        let json = format!(
            "{{\"added_tokens\":[{{\"id\":256,\"content\":\"<eos>\",\"special\":true}}],\"pre_tokenizer\":{{\"type\":\"ByteLevel\"}},\"model\":{{\"type\":\"BPE\",\"vocab\":{{{}}},\"merges\":[]}}}}",
            vocab.join(",")
        );
        Tokenizer::from_json(&json).unwrap()
    }

    const EOS: u32 = 256;

    /// A mock model that replays a fixed script of tokens, one per call,
    /// as one-hot logits, and records how it was driven.
    struct Scripted {
        script: Vec<u32>,
        pos: usize,
        prefills: usize,
        stepped: Vec<u32>,
        context_limit: Option<usize>,
    }

    impl Scripted {
        fn new(script: &[u32]) -> Self {
            Scripted {
                script: script.to_vec(),
                pos: 0,
                prefills: 0,
                stepped: Vec::new(),
                context_limit: None,
            }
        }
        fn text(s: &str) -> Self {
            let mut script: Vec<u32> = s.bytes().map(u32::from).collect();
            script.push(EOS);
            Self::new(&script)
        }
        fn logits(&mut self) -> Vec<f32> {
            let mut l = vec![-10.0f32; 257];
            let t = self.script.get(self.pos).copied().unwrap_or(EOS);
            self.pos += 1;
            l[t as usize] = 10.0;
            l
        }
    }

    impl DecoderStep for Scripted {
        fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
            assert!(!tokens.is_empty());
            self.prefills += 1;
            self.pos = 0;
            Ok(self.logits())
        }
        fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
            self.stepped.push(token);
            if self.context_limit.is_some_and(|n| self.stepped.len() >= n) {
                return Err(DecoderError::ContextOverflow);
            }
            Ok(self.logits())
        }
        fn reset(&mut self) {
            self.pos = 0;
        }
    }

    fn config(max_tokens: usize, stops: &[&str]) -> GenerationConfig {
        GenerationConfig {
            max_tokens,
            eos_token_ids: vec![EOS],
            stop_sequences: stops.iter().map(|s| s.to_string()).collect(),
            sampling: SamplingParams::greedy(),
        }
    }

    #[test]
    fn callback_can_cancel_generation() {
        let tok = byte_tokenizer();
        let mut model = Scripted::text("abcdef");
        let mut pieces = Vec::new();
        let out = GenerationLoop::new(&mut model, &tok)
            .generate(&[1], &config(16, &[]), &mut |p| {
                pieces.push(p.to_string());
                pieces.len() < 2
            })
            .unwrap();
        assert_eq!(out.finish_reason, FinishReason::Cancelled);
        assert_eq!(out.text, "ab");
        assert_eq!(pieces, ["a", "b"]);
        // No token was computed after the callback declined.
        assert_eq!(model.stepped, [u32::from(b'a')]);
    }

    fn run(model: &mut Scripted, cfg: &GenerationConfig) -> (GenerationOutput, Vec<String>) {
        let tok = byte_tokenizer();
        let mut pieces = Vec::new();
        let out = GenerationLoop::new(model, &tok)
            .generate(&[1, 2, 3], cfg, &mut |p| {
                pieces.push(p.to_string());
                true
            })
            .unwrap();
        assert_eq!(
            pieces.concat(),
            out.text,
            "streamed pieces must equal the final text"
        );
        (out, pieces)
    }

    #[test]
    fn stops_on_eos() {
        let mut m = Scripted::text("Hello");
        let (out, pieces) = run(&mut m, &config(64, &[]));
        assert_eq!(out.text, "Hello");
        assert_eq!(out.finish_reason, FinishReason::Stop);
        assert_eq!(out.tokens.len(), 5);
        assert_eq!(out.completion_tokens, 6); // five letters + EOS
        assert_eq!(out.prompt_tokens, 3);
        assert_eq!(pieces.len(), 5); // one piece per token
        assert_eq!(m.prefills, 1);
        // Each produced token except the last was fed back exactly once.
        assert_eq!(
            m.stepped,
            "Hello".bytes().map(u32::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn enforces_max_tokens() {
        let mut m = Scripted::text("abcdefghij");
        let (out, _) = run(&mut m, &config(4, &[]));
        assert_eq!(out.text, "abcd");
        assert_eq!(out.finish_reason, FinishReason::MaxTokens);
        assert_eq!(out.completion_tokens, 4);
        // The fourth token is not fed back: no wasted forward pass.
        assert_eq!(m.stepped.len(), 3);
    }

    #[test]
    fn max_tokens_zero_never_runs_the_model() {
        let mut m = Scripted::text("abc");
        let (out, pieces) = run(&mut m, &config(0, &[]));
        assert_eq!(out.text, "");
        assert_eq!(out.finish_reason, FinishReason::MaxTokens);
        assert_eq!(m.prefills, 0);
        assert!(pieces.is_empty());
    }

    #[test]
    fn stop_sequence_truncates_and_is_never_streamed() {
        let mut m = Scripted::text("Answer\n\nHuman: more");
        let (out, pieces) = run(&mut m, &config(64, &["\n\nHuman:"]));
        assert_eq!(out.text, "Answer");
        assert_eq!(out.finish_reason, FinishReason::StopSequence);
        assert_eq!(out.stop_sequence.as_deref(), Some("\n\nHuman:"));
        assert!(pieces.iter().all(|p| !p.contains('\n')));
    }

    #[test]
    fn partial_stop_sequence_is_released_when_it_does_not_complete() {
        let mut m = Scripted::text("a\n\nHi");
        let (out, pieces) = run(&mut m, &config(64, &["\n\nHuman:"]));
        assert_eq!(out.text, "a\n\nHi");
        assert_eq!(out.finish_reason, FinishReason::Stop);
        // "\n\nH" was held back while it could still become the stop text.
        assert_eq!(pieces[0], "a");
    }

    #[test]
    fn earliest_of_several_stop_sequences_wins() {
        let mut m = Scripted::text("one STOP two END");
        let (out, _) = run(&mut m, &config(64, &["END", "STOP"]));
        assert_eq!(out.text, "one ");
        assert_eq!(out.finish_reason, FinishReason::StopSequence);
    }

    #[test]
    fn multibyte_characters_are_streamed_whole() {
        let mut m = Scripted::text("né ☕");
        let (out, pieces) = run(&mut m, &config(64, &[]));
        assert_eq!(out.text, "né ☕");
        assert_eq!(pieces, vec!["n", "é", " ", "☕"]);
    }

    #[test]
    fn truncated_multibyte_tail_becomes_replacement_character() {
        // 0xE2 0x98 are the first two of the three bytes of '☕'.
        let mut m = Scripted::new(&[b'a' as u32, 0xE2, 0x98, EOS]);
        let (out, _) = run(&mut m, &config(64, &[]));
        assert_eq!(out.text, "a\u{FFFD}");
    }

    #[test]
    fn context_overflow_mid_generation_is_a_length_stop() {
        let mut m = Scripted::text("abcdef");
        m.context_limit = Some(2);
        let (out, _) = run(&mut m, &config(64, &[]));
        assert_eq!(out.text, "ab");
        assert_eq!(out.finish_reason, FinishReason::MaxTokens);
    }

    #[test]
    fn empty_prompt_is_an_error() {
        let tok = byte_tokenizer();
        let mut m = Scripted::text("x");
        let err = GenerationLoop::new(&mut m, &tok)
            .generate(&[], &config(4, &[]), &mut |_| true)
            .unwrap_err();
        assert_eq!(err, DecoderError::EmptyPrompt);
    }

    #[test]
    fn backend_errors_propagate() {
        struct Failing;
        impl DecoderStep for Failing {
            fn prefill(&mut self, _: &[u32]) -> Result<Vec<f32>, DecoderError> {
                Err(DecoderError::ContextOverflow)
            }
            fn step(&mut self, _: u32) -> Result<Vec<f32>, DecoderError> {
                unreachable!()
            }
            fn reset(&mut self) {}
        }
        let tok = byte_tokenizer();
        let err = GenerationLoop::new(&mut Failing, &tok)
            .generate(&[1], &config(4, &[]), &mut |_| true)
            .unwrap_err();
        assert_eq!(err, DecoderError::ContextOverflow);
    }

    #[test]
    fn sampling_is_reproducible_with_a_seed() {
        struct Flat;
        impl DecoderStep for Flat {
            fn prefill(&mut self, _: &[u32]) -> Result<Vec<f32>, DecoderError> {
                Ok(vec![0.0; 100])
            }
            fn step(&mut self, _: u32) -> Result<Vec<f32>, DecoderError> {
                Ok(vec![0.0; 100])
            }
            fn reset(&mut self) {}
        }
        let tok = byte_tokenizer();
        let gen = |seed: u64| {
            let cfg = GenerationConfig {
                max_tokens: 16,
                eos_token_ids: vec![],
                stop_sequences: vec![],
                sampling: SamplingParams {
                    temperature: 1.0,
                    top_k: 0,
                    top_p: 1.0,
                    seed,
                },
            };
            GenerationLoop::new(&mut Flat, &tok)
                .generate(&[1], &cfg, &mut |_| true)
                .unwrap()
                .tokens
        };
        assert_eq!(gen(5), gen(5));
        assert_ne!(gen(5), gen(6));
    }
}
