// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Opt-in tests against the pinned IBM Granite checkpoint,
//! `ibm-granite/granite-4.0-350m`.
//!
//! The checkpoint (705 MB of weights, a 7 MB tokenizer) is not in the
//! repository. These tests are ignored by default; to run them, download
//! the files of the revision recorded in
//! `tests/fixtures/granite-4.0-350m/tensors.json` into a directory and
//! point `SMALLAIOS_GRANITE_DIR` at it:
//!
//! ```text
//! SMALLAIOS_GRANITE_DIR=/path/to/granite-4.0-350m \
//!   cargo test --release -p smallaios-onnx-rt --features safetensors \
//!   --test granite_checkpoint -- --ignored --nocapture
//! ```
//!
//! The expected values were recorded from the reference implementation
//! by `tools/llm-fixtures/granite_reference.py`.

#![cfg(feature = "safetensors")]

use std::path::PathBuf;
use std::time::Instant;

use smallaios_onnx_rt::llm::json::Json;
use smallaios_onnx_rt::llm::{
    ChatMessage, ChatRole, DecoderStep, FinishReason, GenerationConfig, GenerationLoop,
    PromptTemplate, SamplingParams, TemplateKind, Tokenizer,
};
use smallaios_onnx_rt::model_loader::CpuDecoderSession;

const TOKENIZER_CASES: &str = include_str!("fixtures/granite-4.0-350m/tokenizer_cases.json");
const REFERENCE: &str = include_str!("fixtures/granite-4.0-350m/reference.json");
const TENSORS: &str = include_str!("fixtures/granite-4.0-350m/tensors.json");

fn model_dir() -> PathBuf {
    let dir = std::env::var_os("SMALLAIOS_GRANITE_DIR")
        .expect("set SMALLAIOS_GRANITE_DIR to a directory holding granite-4.0-350m");
    PathBuf::from(dir)
}

fn tokenizer() -> Tokenizer {
    let text = std::fs::read_to_string(model_dir().join("tokenizer.json")).expect("tokenizer.json");
    Tokenizer::from_json(&text).expect("tokenizer.json parses")
}

fn ids(value: &Json) -> Vec<u32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u32().unwrap())
        .collect()
}

fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    value.get(key).unwrap().as_str().unwrap()
}

/// Peak resident memory of this process in bytes (Linux only).
fn peak_resident_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// The weight file is the one the expected values were recorded from.
#[test]
#[ignore = "needs the Granite checkpoint (SMALLAIOS_GRANITE_DIR)"]
fn weight_file_is_the_pinned_one() {
    let recorded = Json::parse(TENSORS).unwrap();
    let size = std::fs::metadata(model_dir().join("model.safetensors"))
        .expect("model.safetensors")
        .len();
    assert_eq!(
        size as f64,
        recorded.get("bytes").unwrap().as_f64().unwrap()
    );
}

/// Every recorded string encodes to the reference token ids and decodes
/// back to the reference text.
#[test]
#[ignore = "needs the Granite checkpoint (SMALLAIOS_GRANITE_DIR)"]
fn tokenizer_matches_the_reference() {
    let tokenizer = tokenizer();
    let recorded = Json::parse(TOKENIZER_CASES).unwrap();
    assert_eq!(
        tokenizer.vocab_size() as f64,
        recorded.get("vocab_size").unwrap().as_f64().unwrap()
    );
    assert_eq!(
        tokenizer.token_to_id(text(&recorded, "eos_token")),
        recorded.get("eos_token_id").unwrap().as_u32()
    );

    let cases = recorded.get("cases").unwrap().as_array().unwrap();
    assert!(cases.len() >= 30);
    let mut failures = Vec::new();
    for case in cases {
        let input = text(case, "text");
        let expected = ids(case.get("ids").unwrap());
        let actual = tokenizer.encode(input);
        if actual != expected {
            failures.push(format!(
                "{input:?}\n  expected {expected:?}\n  actual   {actual:?}"
            ));
            continue;
        }
        assert_eq!(
            tokenizer.decode(&expected, false),
            text(case, "decoded"),
            "{input:?}"
        );
        assert_eq!(
            tokenizer.decode(&expected, true),
            text(case, "decoded_skip_special"),
            "{input:?}"
        );
    }
    assert!(
        failures.is_empty(),
        "{} of {} strings tokenize differently:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

/// The rendered chat prompts tokenize to the reference ids.
#[test]
#[ignore = "needs the Granite checkpoint (SMALLAIOS_GRANITE_DIR)"]
fn chat_prompts_tokenize_like_the_reference() {
    let tokenizer = tokenizer();
    let recorded = Json::parse(TOKENIZER_CASES).unwrap();
    let template = PromptTemplate::builtin(TemplateKind::Granite);
    for (name, case) in recorded.get("prompts").unwrap().as_object().unwrap() {
        let messages: Vec<ChatMessage> = case
            .get("messages")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                let role = match text(m, "role") {
                    "system" => ChatRole::System,
                    "user" => ChatRole::User,
                    _ => ChatRole::Assistant,
                };
                ChatMessage::new(role, text(m, "content"))
            })
            .collect();
        let prompt = template.render(&messages);
        assert_eq!(prompt, text(case, "prompt"), "{name}");
        assert_eq!(
            tokenizer.encode(&prompt),
            ids(case.get("prompt_ids").unwrap()),
            "{name}"
        );
    }
}

/// The M0 demonstration: the real checkpoint, loaded and run on the CPU
/// by SmallAIOS, gives the reference's next-token logits and the
/// reference's greedy answer. Prints load time, speed and peak memory.
#[test]
#[ignore = "needs the Granite checkpoint (SMALLAIOS_GRANITE_DIR)"]
fn greedy_decode_matches_the_reference() {
    let reference = Json::parse(REFERENCE).unwrap();
    let prompt_ids = ids(reference.get("prompt_ids").unwrap());
    let expected = ids(reference.get("generated_ids").unwrap());
    let tolerance = reference.get("logit_tolerance").unwrap().as_f64().unwrap() as f32;
    let max_new_tokens = reference.get("max_new_tokens").unwrap().as_u32().unwrap() as usize;

    let tokenizer = tokenizer();
    let started = Instant::now();
    let mut session = CpuDecoderSession::open(model_dir()).expect("open checkpoint");
    let load_time = started.elapsed();
    let eos = session.eos_token_id().expect("eos token id");

    // Next-token logits after the prompt.
    let started = Instant::now();
    let logits = session.prefill(&prompt_ids).expect("prefill");
    let prefill_time = started.elapsed();
    assert_eq!(logits.len(), session.vocab_size());
    let mut worst = 0.0f32;
    for entry in reference
        .get("next_token_top_logits")
        .unwrap()
        .as_array()
        .unwrap()
    {
        let id = entry.get("id").unwrap().as_u32().unwrap() as usize;
        let want = entry.get("logit").unwrap().as_f64().unwrap() as f32;
        let delta = (logits[id] - want).abs();
        assert!(
            delta <= tolerance,
            "logit of token {id}: {} vs reference {want}",
            logits[id]
        );
        worst = worst.max(delta);
    }

    // Greedy continuation through the generation loop.
    let config = GenerationConfig {
        max_tokens: max_new_tokens,
        eos_token_ids: vec![eos],
        stop_sequences: Vec::new(),
        sampling: SamplingParams::greedy(),
    };
    let started = Instant::now();
    let output = GenerationLoop::new(&mut session, &tokenizer)
        .generate(&prompt_ids, &config, &mut |_| true)
        .expect("generate");
    let generate_time = started.elapsed();

    // The reference list ends with the end-of-sequence token; the loop
    // reports it as the finish reason instead of as a token.
    let (last, body) = expected.split_last().unwrap();
    assert_eq!(*last, eos);
    assert_eq!(output.tokens, body);
    assert_eq!(output.finish_reason, FinishReason::Stop);
    assert_eq!(output.text, text(&reference, "generated_text"));

    let decode_steps = output.completion_tokens.saturating_sub(1).max(1);
    let decode_time = generate_time.saturating_sub(prefill_time);
    println!(
        "granite-4.0-350m on CPU ({} threads)",
        std::thread::available_parallelism().map_or(1, |n| n.get())
    );
    println!("  answer:            {:?}", output.text);
    println!("  load:              {:.2} s", load_time.as_secs_f64());
    println!(
        "  prefill:           {} tokens in {:.2} s ({:.1} tokens/s)",
        prompt_ids.len(),
        prefill_time.as_secs_f64(),
        prompt_ids.len() as f64 / prefill_time.as_secs_f64()
    );
    println!(
        "  decode:            {} tokens in about {:.2} s ({:.1} tokens/s)",
        decode_steps,
        decode_time.as_secs_f64(),
        decode_steps as f64 / decode_time.as_secs_f64()
    );
    println!("  worst logit delta: {worst:.4} (tolerance {tolerance})");
    println!(
        "  owned weights:     {:.1} MiB",
        session.owned_weight_bytes() as f64 / (1 << 20) as f64
    );
    if let Some(peak) = peak_resident_bytes() {
        println!(
            "  peak resident:     {:.0} MiB",
            peak as f64 / (1 << 20) as f64
        );
    }
}
