// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Answer a prompt with the model `model` left in memory (OpenSpec
//! `orin-baremetal-llm-cpu-v1`).
//!
//! Runs once after boot, on one core, in the main flow. If the stage file asks
//! for more cores (`cores.rs`), the same question is then answered once more
//! on all of them, and the logits of the two answers are compared. All of it, loading
//! included, is one piece of work for the work gate. Its monitor, which the
//! runtime calls before every operator, also prints the heartbeat and keeps
//! the panel going.
//!
//! The runtime gets a stack of its own. UEFI's is small, and nothing would
//! notice if it overflowed. This one is checked before every operator.
//!
//! If the GPU steps may go up to the one in which this model answers once more
//! (`gpu_answer.rs`), it stays in memory for that, with its answer.

#![cfg(all(feature = "llm", target_os = "uefi"))]

extern crate alloc;

use alloc::alloc::{alloc, dealloc, Layout};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;
use core::ffi::c_void;
use core::fmt::Write;
use core::sync::atomic::{AtomicI32, AtomicU64, Ordering::Relaxed};

use smallaios_kernel::mem::{global::global_allocator, PAGE_SIZE_4K};
use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::screen::talk::Voice;
use smallaios_kernel::work_gate::{self, Reason};
use smallaios_onnx_rt::llm::report::{Foreign, Rate, Speed};
use smallaios_onnx_rt::llm::{
    ChatMessage, ChatRole, DecoderError, DecoderStep, FinishReason, GenerationConfig,
    GenerationLoop, PromptTemplate, SamplingParams, TemplateKind, Tokenizer,
};
use smallaios_onnx_rt::model_loader::{CpuDecoderSession, GraniteConfig};

use crate::interrupts::vcounter;
use crate::{heat, model, tick, uart};

/// The prompt whose answer is recorded in
/// `onnx-rt/tests/fixtures/granite-4.0-350m/reference.json`.
const PROMPT: &str = "What is the capital of France?";
/// Longest prompt, in tokens, with what the chat format adds. An own prompt
/// is cut to fit.
const MAX_PROMPT: usize = 512;
/// Longest answer, in tokens.
const MAX_TOKENS: usize = 128;
/// Longest `tokenizer.json`. That of Granite has 7 MB.
const MAX_TOKENIZER: usize = 16 * 1024 * 1024;

const STACK: Layout = match Layout::from_size_align(1024 * 1024, PAGE_SIZE_4K) {
    Ok(layout) => layout,
    Err(_) => panic!(),
};
/// What the unused part of the stack holds.
const UNUSED: u64 = 0x5AFE_57AC_5AFE_57AC;
/// This many words at its end must stay unused.
const MARGIN: usize = 4096 / 8;

/// Lowest address of the stack while it is in use, or 0.
static STACK_END: AtomicU64 = AtomicU64::new(0);
/// When the monitor last returned, and its longest absence since.
static LAST_SEEN: AtomicU64 = AtomicU64::new(0);
static LONGEST: AtomicU64 = AtomicU64::new(0);
/// Highest temperature seen, in thousandths of a degree.
static HOTTEST: AtomicI32 = AtomicI32::new(i32::MIN);

/// Text for the console, for `write!`.
pub(crate) struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        uart::puts(text);
        Ok(())
    }
}

/// A line of this module.
macro_rules! say_llm {
    ($($arg:tt)*) => {{
        uart::puts("[llm]  ");
        let _ = writeln!(crate::llm::Console, $($arg)*);
    }};
}
#[cfg(feature = "orin-gpu")]
pub(crate) use say_llm;
use say_llm as say;

/// On the screen, if there is a live panel.
pub(crate) fn show(voice: Voice, text: &str) {
    #[cfg(feature = "boot-screen")]
    crate::live_panel::talk(voice, text);
    #[cfg(not(feature = "boot-screen"))]
    let _ = (voice, text);
}

/// Before every operator, and between the steps of loading.
fn monitor() {
    LONGEST.fetch_max(vcounter().wrapping_sub(LAST_SEEN.load(Relaxed)), Relaxed);
    let end = STACK_END.load(Relaxed) as *const u64;
    // SAFETY: the stack is there as long as its address is.
    if !end.is_null() && (0..MARGIN).any(|i| unsafe { end.add(i).read_volatile() } != UNUSED) {
        // What lies below it may be damaged already.
        panic!("the stack for the language model is too small");
    }
    heat::poll();
    if let Some(now) = heat::millidegrees() {
        HOTTEST.fetch_max(now, Relaxed);
    }
    tick::heartbeat_if_due();
    #[cfg(feature = "cooling-test")]
    if crate::cooling_test::has("llm-slow") {
        crate::cooling::wait(read_cntfrq() / 50);
    }
    LAST_SEEN.store(vcounter(), Relaxed);
}

/// The longest time without the monitor since the last call of this.
pub(crate) fn longest_absence() -> u64 {
    LAST_SEEN.store(vcounter(), Relaxed);
    LONGEST.swap(0, Relaxed)
}

/// Measures the decoder it passes calls on to.
pub(crate) struct Measured<'a, D> {
    pub decoder: &'a mut D,
    pub speed: Speed,
    /// The logits after the prompt and after each step, if somebody wants them:
    /// the first [`MOST_LOGITS`].
    pub logits: Option<Vec<Vec<f32>>>,
}

/// As many as the recorded answers have, of Granite and of the tiny model: each
/// takes 0.4 MB with Granite.
const MOST_LOGITS: usize = 8;

impl<D> Measured<'_, D> {
    fn keep(&mut self, result: &Result<Vec<f32>, DecoderError>) {
        if let (Some(all), Ok(logits)) = (&mut self.logits, result) {
            if all.len() < MOST_LOGITS {
                all.push(logits.clone());
            }
        }
    }
}

impl<D: DecoderStep> DecoderStep for Measured<'_, D> {
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        let start = vcounter();
        let result = self.decoder.prefill(tokens);
        self.speed.prompt_ticks += vcounter().wrapping_sub(start);
        self.speed.prompt_tokens += tokens.len() as u64;
        self.keep(&result);
        result
    }

    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
        let start = vcounter();
        let result = self.decoder.step(token);
        self.speed.step_ticks += vcounter().wrapping_sub(start);
        self.speed.steps += 1;
        self.keep(&result);
        result
    }

    fn reset(&mut self) {
        self.decoder.reset();
    }
}

/// A model that has answered, and what it needs to do so again.
#[cfg(all(feature = "orin-gpu", not(feature = "contained")))]
pub(crate) struct Kept {
    pub tokenizer: Tokenizer,
    pub session: CpuDecoderSession,
    pub prompt: Vec<u32>,
    pub config: GenerationConfig,
    /// What it has said on the CPU, and the logits from which it took each token.
    pub tokens: Vec<u32>,
    pub finish: FinishReason,
    pub logits: Vec<Vec<f32>>,
    pub speed: Speed,
}

#[cfg(all(feature = "orin-gpu", not(feature = "contained")))]
static mut KEPT: Option<Kept> = None;

/// The model, once. None unless it stays for the GPU.
#[cfg(all(feature = "orin-gpu", not(feature = "contained")))]
pub(crate) fn take_kept() -> Option<Kept> {
    let kept = &raw mut KEPT;
    // SAFETY: one core, and `answer` has ended long before.
    unsafe { (*kept).take() }
}

#[cfg(all(feature = "orin-gpu", not(feature = "contained")))]
fn wants_answer() -> bool {
    crate::gpu::wants_answer()
}
#[cfg(not(all(feature = "orin-gpu", not(feature = "contained"))))]
const fn wants_answer() -> bool {
    false
}

enum Failure {
    Refused(Reason),
    Stopped(Reason),
    NoMemory { needed: usize, free: usize },
    Other(alloc::string::String),
}

impl From<DecoderError> for Failure {
    fn from(error: DecoderError) -> Self {
        match error {
            DecoderError::Refused(reason) => Self::Refused(reason),
            DecoderError::Stopped(reason) => Self::Stopped(reason),
            other => Self::Other(alloc::format!("{other}")),
        }
    }
}

fn free_bytes() -> usize {
    // SAFETY: one core, and no interrupt handler uses the heap.
    unsafe { global_allocator().buddy() }.free_pages() * PAGE_SIZE_4K
}

/// Heap that an answer needs. The runtime cannot report a failed allocation,
/// it panics, so this is asked before anything is allocated.
///
/// The factor for the tokenizer is measured, not proven. A file made for it
/// can need more, and then the kernel ends with a panic. Its checksum was
/// right, so it comes from whoever made the model directory.
///
/// `None` if the configuration makes no sense.
fn heap_needed(tokenizer: usize, config: &GraniteConfig) -> Option<usize> {
    // Allocations are rounded up to a power of two pages.
    const ROUNDING: usize = 2;
    let positions = config.max_position_embeddings;
    // Sine and cosine as `f32`, first as bytes of the graph, then as tensors.
    let rotary = positions.checked_mul(config.head_dim)?.checked_mul(4 * 2)?;
    // Keys and values as `f32`. A step holds the old cache and the new one.
    let cache = config
        .num_hidden_layers
        .checked_mul(config.num_key_value_heads)?
        .checked_mul(config.head_dim)?
        .checked_mul((MAX_PROMPT + MAX_TOKENS).min(positions) * 4 * 2 * 2)?;
    // Its strings, their tables, and the text taken apart. With Granite 350M
    // the whole answer took 9 times the tokenizer's size, all else included.
    // The last part is for activations and everything else.
    tokenizer
        .checked_mul(12)?
        .checked_add(rotary.checked_add(cache)?.checked_mul(ROUNDING)?)?
        .checked_add(48 * 1024 * 1024)
}

/// The conversation, and the longest answer to it.
fn messages() -> (Vec<ChatMessage>, usize) {
    // Some editors end lines with two characters.
    let own = model::prompt().map(|(text, _)| text.replace("\r\n", "\n"));
    let own = own.as_deref();
    // The recorded conversation of the tiny test model, which knows only a
    // few characters and 64 positions.
    #[cfg(feature = "cooling-test")]
    if crate::cooling_test::has("llm-tiny") {
        return (
            vec![
                ChatMessage::new(ChatRole::System, "be brief."),
                ChatMessage::new(ChatRole::User, own.unwrap_or("hi there")),
            ],
            8,
        );
    }
    let prompt = own.unwrap_or(PROMPT);
    (vec![ChatMessage::new(ChatRole::User, prompt)], MAX_TOKENS)
}

fn answer() -> Result<(), Failure> {
    let files = model::files();
    let find = |name| {
        let (_, bytes) = files.iter().find(|(n, _)| *n == name)?;
        core::str::from_utf8(bytes).ok()
    };
    let text = |name, most| {
        let text = find(name)
            .ok_or_else(|| Failure::Other(alloc::format!("no {name}, or it is not text")))?;
        if text.len() > most {
            return Err(Failure::Other(alloc::format!(
                "{name} has {} bytes, more than {most}",
                text.len()
            )));
        }
        Ok(text)
    };
    let config = text("config.json", CpuDecoderSession::MAX_DESCRIPTION)?;
    let tokenizer = text("tokenizer.json", MAX_TOKENIZER)?;
    let sizes =
        GraniteConfig::from_json(config).map_err(|e| Failure::Other(alloc::format!("{e}")))?;
    let needed = heap_needed(tokenizer.len(), &sizes)
        .ok_or_else(|| Failure::Other("config.json has impossible sizes".into()))?;
    let free = free_bytes();
    if free < needed {
        return Err(Failure::NoMemory { needed, free });
    }

    let work = work_gate::begin().map_err(Failure::Refused)?;
    let boundary = || work.boundary().map_err(Failure::Stopped);
    // Loading asks this again and again whether to go on. If not, the reason
    // is here, and its own error says no more than that.
    let stopped = Cell::new(None);
    let mut go_on = || {
        stopped.set(work.boundary().err());
        stopped.get().is_none()
    };
    let failed = |why| match stopped.get() {
        Some(reason) => Failure::Stopped(reason),
        None => Failure::Other(why),
    };
    let start = vcounter();
    let tokenizer = Tokenizer::from_json_watched(tokenizer, &mut go_on)
        .map_err(|e| failed(alloc::format!("{e}")))?;
    boundary()?;
    let read = vcounter();
    let mut session = CpuDecoderSession::from_files_watched(config, files, &mut go_on)
        .map_err(|e| failed(alloc::format!("{e}")))?
        .with_prefill_chunk(sizes.prefill_chunk());
    boundary()?;
    let speed = Speed {
        ticks_per_second: read_cntfrq(),
        ..Speed::default()
    };
    say!(
        "Tokenizer read in {} ms, model in {} ms",
        speed.milliseconds(read.wrapping_sub(start)),
        speed.milliseconds(vcounter().wrapping_sub(read))
    );
    say!(
        "Heap in use after loading: {} MiB",
        (free - free_bytes()).div_ceil(1 << 20)
    );
    let loading = longest_absence();

    let (mut messages, max_tokens) = messages();
    let template = PromptTemplate::builtin(TemplateKind::Granite);
    let mut prompt = template.encode(&tokenizer, &messages);
    // Some of the model's positions must be left for the answer.
    let most = MAX_PROMPT.min(session.max_positions() / 4 * 3);
    let mut cut = model::prompt().is_some_and(|(_, cut)| cut);
    while prompt.len() > most {
        boundary()?;
        let Some(last) = messages.last_mut().filter(|m| !m.content.is_empty()) else {
            break;
        };
        let shorter = last.content.floor_char_boundary(last.content.len() / 4 * 3);
        last.content.truncate(shorter);
        cut = true;
        prompt = template.encode(&tokenizer, &messages);
    }
    if let Some(last) = messages.last() {
        say!("Prompt: {}", Foreign(&last.content));
        if cut {
            say!(
                "The prompt was too long: only its first {} bytes are used",
                last.content.len()
            );
        }
        show(Voice::Kernel, "> ");
        show(Voice::Kernel, &last.content);
        show(Voice::Kernel, "\n");
    }
    say!("Prompt tokens: {prompt:?}");
    if prompt.len() > MAX_PROMPT {
        return Err(Failure::Other(alloc::format!(
            "the prompt has {} tokens, more than {MAX_PROMPT}",
            prompt.len()
        )));
    }
    uart::answer_begins();
    let config = GenerationConfig {
        max_tokens,
        eos_token_ids: session.eos_token_id().into_iter().collect(),
        stop_sequences: Vec::new(),
        sampling: SamplingParams::greedy(),
    };
    // `sum`: the stage file says `cores 1`, so the sum of this answer's
    // logits is printed, to be compared with boots on more cores.
    #[cfg(feature = "more-cores")]
    let (again, sum) = (crate::cores::asked() > 1, crate::cores::asked_for_one());
    #[cfg(not(feature = "more-cores"))]
    let (again, sum) = (false, false);
    let mut measured = Measured {
        decoder: &mut session,
        speed,
        logits: (wants_answer() || again || sum).then(Vec::new),
    };
    let output = GenerationLoop::new(&mut measured, &tokenizer).generate(
        &prompt,
        &config,
        &mut |piece| {
            uart::answer(piece);
            show(Voice::Model, piece);
            true
        },
    )?;
    let speed = measured.speed;
    let logits = measured.logits.take();
    // Used by the answer on more cores and by the GPU's, if either is built.
    let _ = &logits;
    say!(
        "End of answer: {}",
        match output.finish_reason {
            FinishReason::Stop => "the model ended it",
            FinishReason::MaxTokens => "length limit",
            FinishReason::StopSequence | FinishReason::Cancelled => "stopped",
        }
    );
    // Heartbeats may have cut it into many lines.
    uart::answer_begins();
    uart::answer(&output.text);
    say!("Answer tokens: {:?}", output.tokens);
    say!(
        "Prompt: {} tokens in {} ms, {} tokens/s",
        speed.prompt_tokens,
        speed.prompt_ms(),
        Rate(speed.prompt_rate())
    );
    say!(
        "Answer: {} tokens, {} steps in {} ms, {} tokens/s, on 1 core",
        output.completion_tokens,
        speed.steps,
        speed.step_ms(),
        Rate(speed.step_rate())
    );
    say!(
        "Longest time between two checks: {} ms while loading, {} ms while answering",
        speed.milliseconds(loading),
        speed.milliseconds(longest_absence())
    );
    show(
        Voice::Kernel,
        &alloc::format!(
            "\n{} tokens/s, on 1 core. The prompt took {}.{} s",
            Rate(speed.step_rate()),
            speed.prompt_ms() / 1000,
            speed.prompt_ms() % 1000 / 100
        ),
    );
    #[cfg(feature = "more-cores")]
    if sum {
        let sum = sha256_of(logits.as_deref().unwrap_or(&[]), &work);
        say!("Logits sha256 on 1 core: {sum}");
    }
    #[cfg(not(feature = "more-cores"))]
    let _ = sum;
    #[cfg(feature = "more-cores")]
    if again {
        let first = First {
            tokens: &output.tokens,
            logits: logits.as_deref().unwrap_or(&[]),
            speed,
        };
        let asked = (&prompt[..], &config);
        if let Err(failure) = on_all_cores(&mut session, &tokenizer, asked, &first, &work) {
            say_end(&failure);
        }
    }
    #[cfg(all(feature = "orin-gpu", not(feature = "contained")))]
    if let Some(logits) = logits.filter(|_| wants_answer()) {
        let kept = Kept {
            tokenizer,
            session,
            prompt,
            config,
            tokens: output.tokens,
            finish: output.finish_reason,
            logits,
            speed,
        };
        // SAFETY: one core, and nothing has a reference to it.
        unsafe { KEPT = Some(kept) };
    }
    Ok(())
}

/// The answer on one core, for the one on all cores to be compared with.
#[cfg(feature = "more-cores")]
struct First<'a> {
    tokens: &'a [u32],
    logits: &'a [Vec<f32>],
    speed: Speed,
}

/// Tells the other cores' lender at which step the answer is.
#[cfg(feature = "more-cores")]
struct Counted<'a, D> {
    decoder: &'a mut D,
    step: u32,
}

#[cfg(feature = "more-cores")]
impl<D: DecoderStep> DecoderStep for Counted<'_, D> {
    fn prefill(&mut self, tokens: &[u32]) -> Result<Vec<f32>, DecoderError> {
        self.step = 0;
        crate::cores::at_step(0);
        self.decoder.prefill(tokens)
    }

    fn step(&mut self, token: u32) -> Result<Vec<f32>, DecoderError> {
        self.step += 1;
        crate::cores::at_step(self.step);
        self.decoder.step(token)
    }

    fn reset(&mut self) {
        self.decoder.reset();
    }
}

/// The SHA-256 of logits, as text: of every number's four bytes, lowest first.
#[cfg(feature = "more-cores")]
fn sha256_of(logits: &[Vec<f32>], work: &work_gate::Work<'_>) -> alloc::string::String {
    use smallaios_kernel::model_files::Sha256;
    let mut sum = Sha256::default();
    for row in logits {
        for numbers in row.chunks(4096) {
            let mut bytes = [0u8; 4096 * 4];
            for (to, from) in bytes.chunks_exact_mut(4).zip(numbers) {
                to.copy_from_slice(&from.to_le_bytes());
            }
            sum.update(&bytes[..numbers.len() * 4]);
        }
        // The heartbeat goes on. Whether work must stop is asked elsewhere.
        let _ = work.boundary();
    }
    let mut text = alloc::string::String::new();
    for byte in sum.finalize() {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Start the cores that were asked for, answer the same question on all of
/// them, and compare every logit with the answer on one core.
#[cfg(feature = "more-cores")]
fn on_all_cores(
    session: &mut CpuDecoderSession,
    tokenizer: &Tokenizer,
    (prompt, config): (&[u32], &GenerationConfig),
    first: &First<'_>,
    work: &work_gate::Work<'_>,
) -> Result<(), Failure> {
    use crate::cores;
    cores::start(&mut || {
        // Whether work must stop is asked below.
        let _ = work.boundary();
    });
    let count = cores::computing();
    if count < 2 {
        return Ok(());
    }
    work.boundary().map_err(Failure::Stopped)?;
    #[cfg(feature = "cooling-test")]
    if crate::cooling_test::has("smp-all") {
        session.set_parallel_threshold(0);
    }
    cores::announce(session.parallel_threshold());
    // The sum first: it gives way to the heartbeat, which must not land
    // inside the line.
    let sum = sha256_of(first.logits, work);
    say!("Logits sha256 on 1 core: {sum}");

    session.reset();
    session.set_helpers(Some(alloc::sync::Arc::new(cores::Lender)));
    cores::begin_answer();
    longest_absence();
    let mut counted = Counted {
        decoder: session,
        step: 0,
    };
    let mut measured = Measured {
        decoder: &mut counted,
        speed: Speed {
            ticks_per_second: first.speed.ticks_per_second,
            ..Speed::default()
        },
        logits: Some(Vec::new()),
    };
    let result =
        GenerationLoop::new(&mut measured, tokenizer).generate(prompt, config, &mut |_| true);
    let speed = measured.speed;
    let logits = measured.logits.take().unwrap_or_default();
    session.set_helpers(None);
    let output = result?;

    // On how many cores: those that wrote a row of a product of this answer,
    // not those that were started.
    let shared = cores::shared();
    let used = shared.cores();
    let cores_used = alloc::format!("{used} core{}", if used == 1 { "" } else { "s" });
    let on = match shared.alone_at {
        None => alloc::format!("on {cores_used}"),
        Some(step) => alloc::format!("on {cores_used} until step {step}, then on 1 core"),
    };
    say!("Answer tokens on {cores_used}: {:?}", output.tokens);
    say!(
        "Prompt on {cores_used}: {} tokens in {} ms, {} tokens/s",
        speed.prompt_tokens,
        speed.prompt_ms(),
        Rate(speed.prompt_rate())
    );
    say!(
        "Answer: {} tokens, {} steps in {} ms, {} tokens/s, {on}",
        output.completion_tokens,
        speed.steps,
        speed.step_ms(),
        Rate(speed.step_rate())
    );
    say!(
        "Products shared with other cores: {} of {} that are large enough",
        shared.products,
        shared.large
    );
    cores::say_rows();
    if used != count {
        say!("{count} cores were to compute, and {cores_used} did");
    }
    say!(
        "Longest time between two checks on {cores_used}: {} ms",
        speed.milliseconds(longest_absence())
    );
    let sum = sha256_of(&logits, work);
    say!("Logits sha256 on {cores_used}: {sum}");
    let wrong = compare(first, &output.tokens, &logits, &cores_used);
    match &wrong {
        None => say!(
            "Logits: {} positions have the bits of the answer on 1 core",
            logits.len()
        ),
        Some(wrong) => say!("{wrong}"),
    }
    show(
        Voice::Kernel,
        &alloc::format!(
            "\n{} tokens/s, {on} (1 core: {}). The prompt took {}.{} s",
            Rate(speed.step_rate()),
            Rate(first.speed.step_rate()),
            speed.prompt_ms() / 1000,
            speed.prompt_ms() % 1000 / 100
        ),
    );
    if let Some(wrong) = wrong {
        show(Voice::Kernel, "\n");
        show(Voice::Kernel, &wrong);
    }
    Ok(())
}

/// Where the answer on `count`, as in "4 cores", is not the one on one core, in words.
#[cfg(feature = "more-cores")]
fn compare(
    first: &First<'_>,
    tokens: &[u32],
    logits: &[Vec<f32>],
    count: &str,
) -> Option<alloc::string::String> {
    if tokens != first.tokens {
        return Some(alloc::format!(
            "WRONG: the tokens on {count} are not those on 1 core"
        ));
    }
    if logits.len() != first.logits.len() || logits.is_empty() {
        return Some(alloc::format!(
            "WRONG: {} positions of logits on {count}, {} on 1 core",
            logits.len(),
            first.logits.len()
        ));
    }
    for (position, (ours, theirs)) in logits.iter().zip(first.logits).enumerate() {
        if ours.len() != theirs.len() {
            return Some(alloc::format!(
                "WRONG: position {position} has {} logits on {count} and {} on 1 core",
                ours.len(),
                theirs.len()
            ));
        }
        let unequal = ours
            .iter()
            .zip(theirs)
            .position(|(a, b)| a.to_bits() != b.to_bits());
        if let Some(logit) = unequal {
            return Some(alloc::format!(
                "WRONG: logit {logit} at position {position} is {:#010x} on {count} and \
                 {:#010x} on 1 core",
                ours[logit].to_bits(),
                theirs[logit].to_bits()
            ));
        }
    }
    None
}

fn say_end(failure: &Failure) {
    let text = match failure {
        Failure::Refused(reason) => alloc::format!("No answer: refused, {}", reason.name()),
        Failure::Stopped(reason) => {
            alloc::format!("Answer ended early: stopped, {}", reason.name())
        }
        Failure::NoMemory { needed, free } => alloc::format!(
            "No answer: needs {} MiB of heap, {} MiB are free",
            needed >> 20,
            free >> 20
        ),
        Failure::Other(why) => alloc::format!("No answer: {}", Foreign(why)),
    };
    say!("{text}");
    show(Voice::Kernel, "\n");
    show(Voice::Kernel, &text);
}

fn answer_and_say() {
    #[cfg(feature = "cooling-test")]
    if crate::cooling_test::has("llm-stack") {
        // As if the stack had grown to its last page.
        let end = STACK_END.load(Relaxed) as *mut u64;
        // SAFETY: `run` reserved it, and it is unused.
        unsafe { end.add(MARGIN - 1).write_volatile(0) };
    }
    if let Err(failure) = answer() {
        say_end(&failure);
    }
}

/// Call `f` with the stack pointer at `top`.
///
/// # Safety
/// `top` must be the 16-byte aligned upper end of memory that nothing else
/// uses, with room for `f` and for an interrupt, and `argument` what `f` wants.
unsafe fn call_with_stack(top: *mut u8, f: extern "C" fn(*mut c_void), argument: *mut c_void) {
    unsafe {
        core::arch::asm!(
            "mov x21, sp",
            "mov sp, x20",
            "blr {f}",
            "mov sp, x21",
            f = in(reg) f,
            in("x20") top,
            out("x21") _,
            inout("x0") argument => _,
            clobber_abi("C"),
        );
    }
}

extern "C" fn call_work(work: *mut c_void) {
    // SAFETY: `on_own_stack` gives this pointer, and waits.
    let work = unsafe { &mut *work.cast::<&mut dyn FnMut()>() };
    work();
}

/// Do this work on a stack of its own, watched by [`monitor`]. Returns the bytes
/// of the stack that it used, or `None` if there is no memory for one: then
/// nothing was done.
pub(crate) fn on_own_stack(mut work: &mut dyn FnMut()) -> Option<usize> {
    // SAFETY: the size is not zero.
    let stack = unsafe { alloc(STACK) };
    if stack.is_null() {
        return None;
    }
    let words = STACK.size() / 8;
    // SAFETY: just allocated, and aligned to a page.
    unsafe {
        let end = stack as *mut u64;
        for i in 0..words {
            end.add(i).write_volatile(UNUSED);
        }
        STACK_END.store(end as u64, Relaxed);
        longest_absence();
        HOTTEST.store(i32::MIN, Relaxed);
        work_gate::set_monitor(monitor);
        let argument = (&raw mut work).cast();
        call_with_stack(stack.add(STACK.size()), call_work, argument);
        monitor();
        work_gate::set_monitor(heat::poll);
        STACK_END.store(0, Relaxed);
        let unused = (0..words)
            .take_while(|&i| end.add(i).read_volatile() == UNUSED)
            .count();
        dealloc(stack, STACK);
        Some((words - unused) * 8)
    }
}

/// Answer the prompt, if there is a model. Whatever fails, this returns;
/// only running out of memory or stack is fatal.
pub fn run() {
    if model::files().is_empty() {
        uart::puts("[llm]  No model, no answer\n");
        show(
            Voice::Kernel,
            "No model, no answer. The serial port says why",
        );
        return;
    }
    if let Some(why) = model::prompt_refused() {
        let text = alloc::format!("prompt.txt: {why}; the usual question is asked\n");
        show(Voice::Kernel, &text);
    }
    let free = free_bytes();
    let Some(used) = on_own_stack(&mut answer_and_say) else {
        uart::puts("[llm]  No answer: no memory for a stack\n");
        return;
    };
    // SAFETY: as in `free_bytes`.
    let lowest = unsafe { global_allocator().buddy() }.lowest_free_pages() * PAGE_SIZE_4K;
    say!(
        "Most memory used: {} MiB of heap, {} KiB of {} KiB of stack",
        free.saturating_sub(lowest).div_ceil(1 << 20),
        used.div_ceil(1024),
        STACK.size() / 1024
    );
    say_highest_temperature();
}

/// Since the last work on a stack of its own began.
pub(crate) fn say_highest_temperature() {
    match HOTTEST.load(Relaxed) {
        i32::MIN => uart::puts("[llm]  Highest temperature: not known\n"),
        value => {
            let (negative, whole, tenth) = smallaios_kernel::thermal::tenths(value);
            let sign = if negative { "-" } else { "" };
            say!("Highest temperature: {sign}{whole}.{tenth} C");
        }
    }
}
