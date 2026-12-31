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
//!
//! The last two tests answer with every product with a weight matrix worked
//! out from the panels of the GPU kernel `mv_panel`: once by its stand-in on
//! the CPU, once by the kernel itself on this PC's GPU. That one also needs the
//! kernels for this GPU in `SMALLAIOS_KERNELS`:
//!
//! ```text
//! python3 scripts/build_gpu_kernels.py --gpu sm_86 --out DIR
//! ```

#![cfg(feature = "safetensors")]

use std::path::PathBuf;
use std::time::Instant;

use smallaios_onnx_rt::llm::json::Json;
use smallaios_onnx_rt::llm::report::{farthest, unlike, USUAL_DISTANCE};
use smallaios_onnx_rt::llm::{
    ChatMessage, ChatRole, DecoderError, DecoderStep, FinishReason, GenerationConfig,
    GenerationLoop, PromptTemplate, SamplingParams, TemplateKind, Tokenizer,
};
use smallaios_onnx_rt::model_loader::cpu_decoder::Through;
use smallaios_onnx_rt::model_loader::panels::{HostKernel, Launch, Launcher, PanelProducts};
use smallaios_onnx_rt::model_loader::products::Checked;
use smallaios_onnx_rt::model_loader::CpuDecoderSession;

#[cfg(target_os = "linux")]
mod pc_gpu;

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

/// The largest value, and how far the next one is below it.
fn best(logits: &[f32]) -> (usize, f32) {
    let mut order: Vec<usize> = (0..logits.len()).collect();
    order.sort_unstable_by(|&a, &b| logits[b].total_cmp(&logits[a]));
    (order[0], logits[order[0]] - logits[order[1]])
}

/// The session through another back end, with the CPU beside it.
struct Beside<'a> {
    through: Through<'a>,
    cpu: &'a mut CpuDecoderSession,
    /// The largest difference of any logit, and the smallest lead of a token.
    difference: f32,
    lead: f32,
    /// After the prompt and after each step.
    logits: Vec<Vec<f32>>,
    seconds: f64,
}

impl Beside<'_> {
    fn both(
        &mut self,
        run: impl Fn(&mut dyn DecoderStep) -> Result<Vec<f32>, DecoderError>,
    ) -> Result<Vec<f32>, DecoderError> {
        let started = Instant::now();
        let logits = run(&mut self.through)?;
        self.seconds += started.elapsed().as_secs_f64();
        let cpu = run(self.cpu)?;
        self.difference = self.difference.max(farthest(&logits, &cpu));
        assert_eq!(best(&logits).0, best(&cpu).0);
        self.lead = self.lead.min(best(&logits).1);
        self.logits.push(logits.clone());
        Ok(logits)
    }
}

impl DecoderStep for Beside<'_> {
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        self.both(|decoder| decoder.prefill(tokens))
    }

    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
        self.both(|decoder| decoder.step(token))
    }

    fn reset(&mut self) {
        self.through.reset();
        self.cpu.reset();
    }
}

/// Granite answers with every product in launches of `mv_panel`, in the course
/// planned for the board: arrange the weights, check them, compare all products
/// of one token, answer, compare all products of a second pass.
fn answers_from_panels<L: Launcher>(name: &str, launcher: impl FnOnce(&'static [u8]) -> L) {
    let mut session = CpuDecoderSession::open(model_dir()).expect("open checkpoint");
    let layout = session.panel_layout().unwrap();
    assert_eq!(session.projections().count(), 169);
    assert_eq!((layout.matrices(), layout.bytes()), (169, 704_643_072));

    let started = Instant::now();
    let copy = vec![0u8; layout.bytes()].leak();
    layout
        .fill(session.weights(), copy, &mut || true)
        .expect("fill");
    let fill_time = started.elapsed();
    let started = Instant::now();
    layout
        .check(session.weights(), copy, &mut || true)
        .expect("check");
    let check_time = started.elapsed();
    let mut products = PanelProducts::new(&layout, launcher(copy));

    // All products of the prompt's first token, each row against its bound.
    let reference = Json::parse(REFERENCE).unwrap();
    let prompt = ids(reference.get("prompt_ids").unwrap());
    let mut checked = Checked::new(&mut products, || Ok(()));
    session
        .through(&mut checked)
        .prefill(&prompt[..1])
        .expect("within the bounds");
    let (count, equal, worst) = (checked.count, checked.equal, checked.worst);
    if let Some(first) = &checked.first_unequal {
        panic!(
            "{equal} of {count} products with equal bits, {} results differ, the first: {first}",
            checked.unequal_rows
        );
    }
    assert_eq!((count, equal), (169, 169));
    assert_eq!((products.launches, products.read), (184, 704_643_072));
    assert_eq!(products.products, 169);

    // The answer.
    let tokenizer = tokenizer();
    let config = GenerationConfig {
        max_tokens: reference.get("max_new_tokens").unwrap().as_u32().unwrap() as usize,
        eos_token_ids: session.eos_token_id().into_iter().collect(),
        stop_sequences: Vec::new(),
        sampling: SamplingParams::greedy(),
    };
    let mut beside = Beside {
        through: session.through(&mut products),
        cpu: &mut CpuDecoderSession::open(model_dir()).unwrap(),
        difference: 0.0,
        lead: f32::INFINITY,
        logits: Vec::new(),
        seconds: 0.0,
    };
    let output = GenerationLoop::new(&mut beside, &tokenizer)
        .generate(&prompt, &config, &mut |_| true)
        .expect("generate");
    let expected = ids(reference.get("generated_ids").unwrap());
    assert_eq!(output.tokens, expected[..expected.len() - 1]);
    assert_eq!(output.finish_reason, FinishReason::Stop);
    assert_eq!(output.text, text(&reference, "generated_text"));

    let top = reference.get("next_token_top_logits").unwrap();
    let mut off = 0.0f32;
    for entry in top.as_array().unwrap() {
        let id = entry.get("id").unwrap().as_u32().unwrap() as usize;
        let want = entry.get("logit").unwrap().as_f64().unwrap() as f32;
        off = off.max((beside.logits[0][id] - want).abs());
    }
    let tolerance = reference.get("logit_tolerance").unwrap().as_f64().unwrap() as f32;
    assert!(off <= tolerance, "{off}");
    // Far below what step 10 wants explained.
    assert!(beside.difference < USUAL_DISTANCE / 4.0);
    let (difference, lead, seconds) = (beside.difference, beside.lead, beside.seconds);
    let logits = beside.logits;
    // 37 tokens, the head for the last; then 7 whole ones.
    let steps = expected.len() - 1;
    let launches = 184 + prompt.len() * 168 + 16 + steps * 184;
    assert_eq!(products.launches, launches);
    // The numbers that step 10 must say on the board.
    let counts = [products.products - 169, launches - 184];
    assert_eq!((prompt.len(), steps, counts), (37, 7, [7400, 7520]));

    // The second pass. Every product has the bits of the kernel's order, and every
    // logit those of the answer.
    let started = Instant::now();
    let mut checked = Checked::new(&mut products, || Ok(()));
    let mut through = session.through(&mut checked);
    for (position, before) in logits.iter().enumerate() {
        let again = match position {
            0 => through.prefill(&prompt),
            step => through.step(expected[step - 1]),
        };
        let other = unlike(before, &again.expect("within the bounds"));
        assert!(other.is_none(), "position {position}: {}", other.unwrap());
    }
    assert_eq!(logits.len(), 1 + steps);
    let (all, all_equal, all_worst) = (checked.count, checked.equal, checked.worst);
    if let Some(first) = &checked.first_unequal {
        panic!("{all_equal} of {all} products with equal bits, the first: {first}");
    }
    assert_eq!((all, all_equal), (7400, 7400));
    let second = started.elapsed();
    // Four matrices of the last layer for 36 tokens, and the first token's query in the
    // 27 other layers.
    assert_eq!(session.products_without_a_logit(prompt.len()), 171);

    println!("granite-4.0-350m, products by {name}");
    println!("  answer:         {:?}", output.text);
    println!("  arrange, check: {fill_time:.2?}, {check_time:.2?}");
    println!("  first token:    {equal} of {count} products with equal bits");
    println!("  largest error:  {worst:.4} of its bound");
    println!("  logits:         {off:.6} from the reference, {difference:.6} from the CPU");
    println!("  smallest lead:  {lead:.3}");
    println!("  launches:       {launches}, {} bytes", products.read);
    println!("  prompt and {steps} steps in {seconds:.2} s");
    println!("  second pass:    {all_equal} of {all} products with equal bits, in {second:.2?}");
    println!("  largest error:  {all_worst:.4} of its bound");
    if let Some(peak) = peak_resident_bytes() {
        println!("  peak resident:  {} MiB", peak >> 20);
    }
}

/// The stand-in for `mv_panel` on the CPU.
#[test]
#[ignore = "needs the Granite checkpoint (SMALLAIOS_GRANITE_DIR)"]
fn answers_from_panels_on_the_cpu() {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    answers_from_panels("the stand-in", |copy| HostKernel::new(copy, threads));
}

/// What may be wrong with one launch and still give numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fault {
    Zeros,
    /// The last quarter of the columns.
    FewerColumns,
    /// The vector of the launch four before it, whose memory it has again.
    OldVector,
}

struct Faulty<'a> {
    kernel: HostKernel<'a>,
    fault: Option<(usize, Fault)>,
    launches: usize,
    vectors: std::collections::VecDeque<Vec<f32>>,
    /// Whether the launch got anything else than it should.
    is_wrong: &'a mut bool,
}

impl Launcher for Faulty<'_> {
    fn launch(
        &mut self,
        launch: Launch,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        let mut vector = input.to_vec();
        self.launches += 1;
        let fault = self.fault.filter(|(number, _)| *number == self.launches);
        match fault {
            Some((_, Fault::OldVector)) => {
                let old = &self.vectors[0];
                let length = old.len().min(vector.len());
                vector[..length].copy_from_slice(&old[..length]);
            }
            Some((_, Fault::FewerColumns)) => vector[input.len() / 4 * 3..].fill(0.0),
            _ => {}
        }
        *self.is_wrong |= vector != input;
        self.kernel.launch(launch, &vector, output)?;
        if let Some((_, Fault::Zeros)) = fault {
            output.fill(0.0);
            *self.is_wrong = true;
        }
        self.vectors.push_back(input.to_vec());
        if self.vectors.len() > 4 {
            self.vectors.pop_front();
        }
        Ok(())
    }
}

/// One wrong product hardly ever changes the words of the answer. The logits, of
/// all 8 positions, must show it: that is what step 10 tells about products that
/// nobody compares.
#[test]
#[ignore = "needs the Granite checkpoint (SMALLAIOS_GRANITE_DIR), and takes minutes"]
fn one_wrong_product_of_the_answer_shows_in_the_logits() {
    let mut session = CpuDecoderSession::open(model_dir()).expect("open checkpoint");
    let layout = session.panel_layout().unwrap();
    let mut copy = vec![0u8; layout.bytes()];
    layout
        .fill(session.weights(), &mut copy, &mut || true)
        .expect("fill");
    let reference = Json::parse(REFERENCE).unwrap();
    let prompt = ids(reference.get("prompt_ids").unwrap());
    let expected = ids(reference.get("generated_ids").unwrap());
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let steps = &expected[..expected.len() - 1];
    // Always the reference's words, so that later positions stay comparable.
    fn rows(decoder: &mut dyn DecoderStep, prompt: &[u32], steps: &[u32]) -> Vec<Vec<f32>> {
        decoder.reset();
        let mut rows = vec![decoder.prefill(prompt).unwrap()];
        rows.extend(steps.iter().map(|token| decoder.step(*token).unwrap()));
        rows
    }
    let cpu = rows(&mut session, &prompt, steps);
    let mut distances = |fault| {
        let mut is_wrong = false;
        let launcher = Faulty {
            kernel: HostKernel::new(&copy, threads),
            fault,
            launches: 0,
            vectors: Default::default(),
            is_wrong: &mut is_wrong,
        };
        let mut products = PanelProducts::new(&layout, launcher);
        let ours = rows(&mut session.through(&mut products), &prompt, steps);
        assert_eq!(products.launches, 7520);
        let words = ours.iter().map(|row| best(row).0 as u32);
        let same = words.eq(expected.iter().copied());
        let far: Vec<f32> = ours.iter().zip(&cpu).map(|(a, b)| farthest(a, b)).collect();
        (is_wrong, same, far)
    };
    let largest = |far: &[f32]| far.iter().copied().fold(0.0, f32::max);
    let (_, same, far) = distances(None);
    assert!(same && largest(&far) < USUAL_DISTANCE / 4.0, "{far:?}");
    println!("no fault: {far:?}");

    let (mut nearest, mut same_words, mut runs) = (f32::INFINITY, 0, 0);
    let mut random = 0x9e37_79b9u32;
    for part in [1..6233, 6233..7521usize] {
        for fault in [Fault::Zeros, Fault::FewerColumns, Fault::OldVector] {
            let mut left = 6;
            while left > 0 {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let number = part.start + 4 + (random >> 8) as usize % (part.len() - 4);
                let (is_wrong, same, far) = distances(Some((number, fault)));
                // Several matrices in a row have the same vector.
                if !is_wrong {
                    continue;
                }
                left -= 1;
                runs += 1;
                same_words += usize::from(same);
                nearest = nearest.min(largest(&far));
                println!("{fault:?} in launch {number}: words the same {same}, {far:?}");
                assert!(largest(&far) > USUAL_DISTANCE);
            }
        }
    }
    println!("{same_words} of {runs} with the same words, the nearest logits {nearest}");
}

/// The kernel itself. Not under a small `ulimit -v`: the driver reserves tens
/// of GB of addresses, but no memory for them.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs the Granite checkpoint, an NVIDIA GPU and SMALLAIOS_KERNELS"]
fn answers_from_panels_on_the_gpu_of_this_pc() {
    let kernels = std::env::var_os("SMALLAIOS_KERNELS")
        .expect("set SMALLAIOS_KERNELS to the kernels for this PC's GPU, a .cubin file");
    answers_from_panels("mv_panel on this PC's GPU", |copy| {
        pc_gpu::Gpu::new(kernels.as_ref(), copy)
    });
}
