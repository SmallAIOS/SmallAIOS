// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for the shader units of the Orin's GPU:
//! part of `gpu_test.rs`, for steps 8 to 10. The channel that starts them is in
//! `gpu_test_copy.rs`.
//!
//! A launch is found through the kernel's page tables: the descriptor, then the
//! code and the constant bank that it names, then what the bank names. The three
//! kernels are told apart by the first word of their invented code, which
//! `scripts/test-orin-gpu.sh` makes. So the addresses are compared with real
//! ones. What is strict about the order is in the model in
//! `smallaios_arch_nvidia`.

#![cfg(all(feature = "cooling-test", feature = "orin-gpu", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use smallaios_arch_nvidia::tegra234::matrix::Case;

use crate::cooling::{counter, frequency};
use crate::cooling_test::has_parts;
use crate::gpu_test::change_byte;
use crate::gpu_test_copy::{weights as weights_memory, Host};
use crate::uart;

const THREADS: u64 = 1024;
/// The first word of the code of `vector_add`, of `write_last`, and of
/// `mv_panel`.
const ADD: u32 = 0x5add_0001;
const LAST: u32 = 0x1a57_0001;
const PRODUCT: u32 = 0x3a78_0001;
/// The launches of step 8.
const BEFORE: u32 = 201;
/// Products of case 1, which case 2 begins with.
const FIRST_PRODUCTS: u32 = 41;

/// Of a matrix. The largest one of step 9 has 6272 rows, and takes 0.7 s here
/// instead of milliseconds: all 41 products were right, and took longer than the
/// step may. The minute of case 2 has still fewer, so that the ring goes round.
/// Under a stage's looks no launch may take long, so its matrices are as small.
pub fn most_rows(case: Case) -> u32 {
    #[cfg(feature = "rates-test")]
    if crate::rates_test::is_staged() {
        return 128;
    }
    match case {
        Case::Minute => 128,
        Case::Products | Case::Window => 512,
    }
}
/// What the tiny model of `onnx-rt/tests/fixtures/granite-tiny` answers, and how it
/// ends.
#[cfg(feature = "llm")]
pub const TINY_ANSWER: (&[u32], smallaios_onnx_rt::llm::FinishReason) = (
    &[5, 58, 28, 27, 27, 27, 27, 27],
    smallaios_onnx_rt::llm::FinishReason::MaxTokens,
);

/// Step 10 with that model: products of the compared token, and of the answer. Its
/// 15 matrices take a launch each, and the last one is the head.
const COMPARED: u32 = 15;
/// The product that goes wrong in the first part, and in the answer: in the middle
/// of the prompt's 46 tokens.
const WRONG_COMPARED: u32 = FIRST_PRODUCTS + 4;
const WRONG_ANSWER: u32 = FIRST_PRODUCTS + COMPARED + 30;
/// The same product in the second pass over the answer, whose 53 tokens take 15 each.
/// The first 45 do so without the head.
const WRONG_CHECKED: u32 = WRONG_ANSWER + 53 * COMPARED - 45;
/// The first of the second word: the prompt had 45 tokens without the head.
const SECOND_WORD: u32 = FIRST_PRODUCTS + COMPARED + 46 * 14 + 1 + 1;
/// In the last of the 7 steps, a matrix whose vector is not that of the launch
/// before it. Its words stay right with the old one, and only the logits change: the
/// second pass must notice.
const WRONG_STEP: u32 = SECOND_WORD + 6 * COMPARED + 13;

/// Of case 2, instead of 60.
pub const MATRIX_SECONDS: u64 = 12;

static STARTED: AtomicU32 = AtomicU32::new(0);
static HANGS: AtomicBool = AtomicBool::new(false);
/// A result that comes late: where, what, and after how many more flushes.
static LATE_PLACE: AtomicU64 = AtomicU64::new(0);
static LATE_VALUE: AtomicU32 = AtomicU32::new(0);
static LATE_FLUSHES: AtomicU32 = AtomicU32::new(0);
/// Products after case 1 whose matrix is in the GPU's own memory: those of the
/// minute, or the load of a stage that raises a rate. Those of step 10 are
/// counted without them.
static OF_LOAD: AtomicU32 = AtomicU32::new(0);
/// Where the window with weights begins for the GPU.
const WINDOW: u64 = 0x4000_0000;
/// The vector of the last matrix product.
static LAST_INPUT: AtomicU64 = AtomicU64::new(0);

/// Whether a flag asks for this fault of the kernels.
fn wrong(what: &str) -> bool {
    has_parts("gpu-vector@", what)
}

/// The same for a matrix product.
fn wrong_product(what: &str) -> bool {
    has_parts("gpu-matrix@", what)
}

/// And for one of step 10.
fn wrong_answer(what: &str) -> bool {
    has_parts("gpu-answer@", what)
}

/// A kernel runs, and will not end.
pub fn hangs() -> bool {
    HANGS.load(Relaxed)
}

/// Whether the temperature monitor must read a chip that is too hot.
pub fn is_hot() -> bool {
    hangs()
        && (wrong("hot")
            || wrong_product("hot")
            || wrong_answer("hot")
            || wrong_answer("checked-hot"))
}

/// Step 9 has started its first matrix product.
#[cfg(feature = "rates-test")]
pub fn matrix_begun() -> bool {
    STARTED.load(Relaxed) > BEFORE
}

/// After the first launches the log would only repeat itself.
pub fn is_quiet() -> bool {
    STARTED.load(Relaxed) >= 2
}

/// The CPU asks for the caches to be written to memory.
pub fn flushed() {
    let left = LATE_FLUSHES.load(Relaxed);
    if left == 0 {
        return;
    }
    LATE_FLUSHES.store(left - 1, Relaxed);
    if left == 1 {
        Host::put(LATE_PLACE.load(Relaxed), LATE_VALUE.load(Relaxed));
        uart::puts("[test] the late result is there\n");
    }
}

/// The CPU's own part of the answer fails, at the first matrix after
/// [`WRONG_ANSWER`].
#[cfg(feature = "llm")]
pub fn cpu_fails() -> Result<(), smallaios_onnx_rt::llm::DecoderError> {
    let is_there = STARTED.load(Relaxed) >= BEFORE + WRONG_ANSWER;
    if is_there && wrong_answer("cpu-fails") {
        return Err(smallaios_onnx_rt::llm::DecoderError::Backend(
            "made to fail".into(),
        ));
    }
    Ok(())
}

/// Whether the logits of the answer's last position get lost.
#[cfg(feature = "llm")]
pub fn few_logits() -> bool {
    wrong_answer("few-logits")
}

/// The value of some bits, first and last, of a descriptor.
fn bits(descriptor: u64, first: u64, last: u64) -> u64 {
    (first..=last).rev().fold(0, |value, bit| {
        let word = Host::get(descriptor + bit / 32 * 4);
        value << 1 | u64::from(word >> (bit % 32) & 1)
    })
}

/// So many rounds of x -> x * 0x9e3779b1 + 1.
fn after_rounds(x: u32, mut rounds: u32) -> u32 {
    let (mut x, mut factor, mut addend) = (x, 0x9e37_79b1u32, 1u32);
    while rounds > 0 {
        if rounds & 1 == 1 {
            x = x.wrapping_mul(factor).wrapping_add(addend);
        }
        addend = addend.wrapping_mul(factor).wrapping_add(addend);
        factor = factor.wrapping_mul(factor);
        rounds >>= 1;
    }
    x
}

/// Do what a launch with the descriptor at `place` does.
pub fn start(instance: u64, place: u64) {
    let launch = STARTED.fetch_add(1, Relaxed) + 1;
    assert!(!hangs(), "a launch while one runs");
    let see = |place, write| Host::walk(instance, place, write);
    // The chip may write to the descriptor.
    let descriptor = see(place, true);
    let bits = |first, last| bits(descriptor, first, last);
    let shape = [bits(384, 415), bits(592, 607)];
    let code = Host::get(see(bits(1536, 1584), false));
    let bank = bits(1024, 1072);
    let word = |at: u64| Host::get(see(bank + at, false));
    let long = |at: u64| u64::from(word(at + 4)) << 32 | u64::from(word(at));
    if launch <= 2 {
        uart::puts("[test] launch ");
        uart::put_dec(u64::from(launch));
        uart::puts(", bank at 0x");
        uart::put_hex(see(bank, false));
        uart::puts("\n");
    }
    if code == PRODUCT {
        let words = [0x160, 0x168, 0x170].map(long);
        product(
            &see,
            launch - BEFORE,
            shape,
            words,
            [0x178, 0x17c].map(word),
        );
        return;
    }
    assert_eq!(shape, [4, 256], "not 1024 threads");
    if launch == 57 && (wrong("hang") || wrong("hot")) {
        HANGS.store(true, Relaxed);
        return;
    }
    let output = match code {
        ADD => long(0x170),
        LAST => long(0x160),
        _ => panic!("code that is no kernel"),
    };
    for i in 0..THREADS {
        let mut value = if code == ADD {
            assert_eq!(u64::from(word(0x178)), THREADS);
            let input = |at| f32::from_bits(Host::get(see(long(at) + 4 * i, false)));
            (input(0x160) + input(0x168)).to_bits()
        } else {
            after_rounds(i as u32, word(0x168))
        };
        let result = see(output + 4 * i, true);
        if (launch, i) == (57, 1000) && wrong("wrong-number") {
            value ^= 1;
        }
        if (launch, i) == (57, 0) && wrong("late-result") {
            // The three flushes of a launch, and the first of the second look.
            comes_late(result, value, 4);
            continue;
        }
        Host::put(result, value);
    }
}

fn comes_late(place: u64, value: u32, flushes: u32) {
    LATE_PLACE.store(place, Relaxed);
    LATE_VALUE.store(value, Relaxed);
    LATE_FLUSHES.store(flushes, Relaxed);
}

/// The shader's fused multiply-add is this CPU's.
fn fused(a: f32, b: f32, c: f32) -> f32 {
    let sum: f32;
    // SAFETY: only these registers.
    unsafe {
        core::arch::asm!("fmadd {0:s}, {1:s}, {2:s}, {3:s}", out(vreg) sum, in(vreg) a,
            in(vreg) b, in(vreg) c, options(pure, nomem, nostack, preserves_flags));
    }
    sum
}

/// A matrix times a vector. The matrix lies in panels of 32 rows: four columns
/// of the first row, then of the next one. A fault hits the third product.
fn product(
    see: &dyn Fn(u64, bool) -> u64,
    number: u32,
    [blocks, threads]: [u64; 2],
    [weights, input, output]: [u64; 3],
    [rows, cols]: [u32; 2],
) {
    let start = counter();
    assert_eq!((blocks * threads, threads), (u64::from(rows), 128));
    let is_load = number > FIRST_PRODUCTS && weights < WINDOW;
    let number = if is_load {
        OF_LOAD.fetch_add(1, Relaxed);
        number
    } else {
        number - OF_LOAD.load(Relaxed)
    };
    #[cfg(feature = "rates-test")]
    let wrong_load = is_load && crate::rates_test::load().is_err();
    #[cfg(not(feature = "rates-test"))]
    let wrong_load = false;
    let wrong = |what| number == 3 && wrong_product(what);
    // Launch 201 + 41 + 310 of the boot: its place is used for the third time.
    let in_minute = |what| number == FIRST_PRODUCTS + 310 && wrong_product(what);
    let in_compared = |what| !is_load && number == WRONG_COMPARED && wrong_answer(what);
    let in_answer = |what| !is_load && number == WRONG_ANSWER && wrong_answer(what);
    let in_checked = |what| !is_load && number == WRONG_CHECKED && wrong_answer(what);
    if wrong("hang")
        || wrong("hot")
        || in_minute("minute-hang")
        || in_answer("hang")
        || in_answer("hot")
        || in_checked("checked-hang")
        || in_checked("checked-hot")
    {
        HANGS.store(true, Relaxed);
        return;
    }
    let before = LAST_INPUT.swap(input, Relaxed);
    let is_old = wrong("old-input")
        || in_minute("minute-input")
        || in_compared("old-input")
        || !is_load && number == WRONG_STEP && wrong_answer("step-input");
    let input = if is_old { before } else { input };
    let (start_of_high, end_of_high) = weights_memory();
    // The first one reads from the region, then come 45 tiles.
    if end_of_high != 0 && number == 46 {
        // SAFETY: the GPU's memory: in the middle of the weights, which nobody
        // reads any more, or the first byte of the guard band behind them.
        unsafe {
            if wrong_product("weights") {
                change_byte(start_of_high + 0x10_0000 + 0x1_0000 + 5);
            }
            if wrong_product("weights-guard") {
                change_byte(end_of_high - 0x1_0000);
            }
        }
    }
    if in_answer("weights") {
        // SAFETY: the GPU's memory: zeros behind the model's weights, which no
        // launch reads.
        unsafe { change_byte(end_of_high - 0x1_0000 - 77) };
    }
    let mut at = weights;
    for first in (0..u64::from(rows)).step_by(32) {
        let mut sums = [[0.0f32; 4]; 32];
        for four in 0..u64::from(cols / 4) {
            let x = see(input + 16 * four, false);
            let x = [0, 4, 8, 12].map(|more| f32::from_bits(Host::get(x + more)));
            // 32 rows are 256 bytes, within one page.
            let mut place = see(at, false);
            at += 256;
            for sums in &mut sums {
                for two in 0..2 {
                    let word = Host::get(place);
                    place += 4;
                    for (half, bits) in [word << 16, word & 0xffff_0000].into_iter().enumerate() {
                        let sum = &mut sums[2 * two + half];
                        *sum = fused(f32::from_bits(bits), x[2 * two + half], *sum);
                    }
                }
            }
        }
        for (row, [a, b, c, d]) in (first..).zip(sums) {
            let mut value = ((a + b) + (c + d)).to_bits();
            let place = see(output + 4 * row, true);
            match row {
                100 if wrong("wrong-row") || wrong_load => value ^= 1 << 31,
                100 if wrong("bits-only") => value ^= 1,
                // The matrices have 16 rows at least, and the rest is zeros.
                3 if in_compared("wrong-row") => value ^= 1 << 31,
                3 if in_compared("bits-only") => value ^= 1,
                3 if in_checked("checked-row") => value ^= 1 << 31,
                3 if in_checked("checked-bits") => value ^= 1,
                3 if in_answer("both-bits") || in_checked("both-bits") => value ^= 1,
                // From the second word on every sign is wrong: numbers, and no fault
                // but in what they say.
                _ if !is_load && number >= SECOND_WORD && wrong_answer("wrong-word") => {
                    value ^= 1 << 31
                }
                3 if in_answer("no-number") => value = 0x7fc0_0000,
                3 if in_answer("no-row") => continue,
                3 if in_answer("late-result") => {
                    comes_late(place, value, 4);
                    continue;
                }
                0 if wrong("late-result") => {
                    // After the three flushes of a launch.
                    comes_late(place, value, 4);
                    continue;
                }
                _ if wrong("no-results") || in_answer("no-results") => continue,
                _ => {}
            }
            Host::put(place, value);
        }
    }
    if wrong("beside") || in_answer("beside") {
        Host::put(see(output + 4 * u64::from(rows), true), 0);
    }
    if number <= 6 {
        uart::puts("[test] product ");
        uart::put_dec(u64::from(number));
        uart::puts(": microseconds in QEMU: ");
        uart::put_dec(counter().wrapping_sub(start) * 1_000_000 / frequency());
        uart::puts("\n");
    }
}
