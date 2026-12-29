// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for the shader units of the Orin's GPU:
//! part of `gpu_test.rs`, for step 8. The channel that starts them is in
//! `gpu_test_copy.rs`.
//!
//! A launch is found through the kernel's page tables: the descriptor, then the
//! code and the constant bank that it names, then what the bank names. The two
//! kernels are told apart by the first word of their invented code, which
//! `scripts/test-orin-gpu.sh` makes. So the addresses are compared with real
//! ones. What is strict about the order is in the model in
//! `smallaios_arch_nvidia`.

#![cfg(all(feature = "cooling-test", feature = "orin-gpu", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::cooling_test::has_parts;
use crate::gpu_test_copy::Host;
use crate::uart;

const THREADS: u64 = 1024;
/// The first word of the code of `vector_add`, and of `write_last`.
const ADD: u32 = 0x5add_0001;
const LAST: u32 = 0x1a57_0001;

static STARTED: AtomicU32 = AtomicU32::new(0);
static HANGS: AtomicBool = AtomicBool::new(false);
/// A result that comes late: where, what, and after how many more flushes.
static LATE_PLACE: AtomicU64 = AtomicU64::new(0);
static LATE_VALUE: AtomicU32 = AtomicU32::new(0);
static LATE_FLUSHES: AtomicU32 = AtomicU32::new(0);

/// Whether a flag asks for this fault of the kernels.
fn wrong(what: &str) -> bool {
    has_parts("gpu-vector@", what)
}

/// A kernel runs, and will not end.
pub fn hangs() -> bool {
    HANGS.load(Relaxed)
}

/// Whether the temperature monitor must read a chip that is too hot.
pub fn is_hot() -> bool {
    hangs() && wrong("hot")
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
    assert_eq!(shape, [4, 256], "not 1024 threads");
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
            LATE_PLACE.store(result, Relaxed);
            LATE_VALUE.store(value, Relaxed);
            // The three flushes of a launch, and the first of the second look.
            LATE_FLUSHES.store(4, Relaxed);
            continue;
        }
        Host::put(result, value);
    }
}
