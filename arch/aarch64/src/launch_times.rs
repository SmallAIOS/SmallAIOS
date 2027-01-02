// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Stage S0 of OpenSpec `orin-llm-speed-v1`: where the time of an answer goes.
//! This file has the half that is the CPU's: a time for each kind of operator
//! around the GPU's products, and the rates of the memory and of the core beside
//! each answer. The parts of a launch are measured in `arch/nvidia`.
//!
//! It asks one question, the memory's rate, and changes nothing. Without the
//! feature `launch-times` it is not in the kernel.

#![cfg(all(
    feature = "launch-times",
    not(feature = "contained"),
    target_os = "uefi"
))]

extern crate alloc;

use alloc::string::String;
use core::cell::RefCell;
use core::fmt::Write;

use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::tegra234::bpmp::Request;
use smallaios_kernel::tegra234::gpu::CLK_EMC;
use smallaios_onnx_rt::llm::report::{Speed, WorkTimes};
use smallaios_onnx_rt::llm::{DecoderError, DecoderStep};

use crate::heat;
use crate::interrupts::vcounter;

/// Additions in one round of the loop, and rounds. At 1984 MHz about 65 us.
const IN_A_ROUND: u64 = 16;
const ROUNDS: u64 = 8192;
/// The shortest of so many counts: an interrupt makes one longer.
const TRIES: usize = 8;
/// Kinds of work in one line: the serial port is slow.
const IN_A_LINE: usize = 6;

/// The core's rate in kHz, if it does one addition a cycle when each needs the
/// result of the one before. The cores of the Orin do; QEMU has no such rate.
fn core_khz() -> u64 {
    let once = || {
        let start = vcounter();
        // SAFETY: registers only, and it ends after so many rounds.
        unsafe {
            core::arch::asm!(
                "2:",
                ".rept 16",
                "add {sum}, {sum}, #1",
                ".endr",
                "subs {left}, {left}, #1",
                "b.ne 2b",
                sum = inout(reg) 0u64 => _,
                left = inout(reg) ROUNDS => _,
                options(nomem, nostack)
            );
        }
        vcounter().wrapping_sub(start)
    };
    let least = (0..TRIES).map(|_| once()).min().unwrap_or(0).max(1);
    IN_A_ROUND * ROUNDS * (read_cntfrq() / 1000) / least
}

/// The rates right after an answer, before anything else takes time.
pub struct Rates {
    memory: Option<u64>,
    core_khz: u64,
}

impl Rates {
    pub fn now() -> Self {
        let memory = heat::ask_for_gpu(Request::ClockRate(CLK_EMC));
        Self {
            memory: memory
                .ok()
                .map(|[low, high]| u64::from(high) << 32 | u64::from(low)),
            core_khz: core_khz(),
        }
    }

    /// One line. `whose`: the answer that they stand beside.
    pub fn line(&self, whose: &str) -> String {
        let mut line = alloc::format!("Rates right after {whose} answer: memory ");
        let _ = match self.memory {
            Some(hertz) => write!(line, "{hertz} Hz"),
            None => write!(line, "not told"),
        };
        let _ = write!(
            line,
            ", this CPU core {} kHz by a loop of additions",
            self.core_khz
        );
        line
    }
}

/// Says whether a pass is the prompt's or a step's.
pub struct Phases<'a> {
    pub decoder: &'a mut dyn DecoderStep,
    pub times: &'a RefCell<WorkTimes>,
}

impl DecoderStep for Phases<'_> {
    fn prefill(&mut self, tokens: &[u32]) -> Result<alloc::vec::Vec<f32>, DecoderError> {
        self.times.borrow_mut().belongs_to(false);
        self.decoder.prefill(tokens)
    }

    fn step(&mut self, token: u32) -> Result<alloc::vec::Vec<f32>, DecoderError> {
        self.times.borrow_mut().belongs_to(true);
        self.decoder.step(token)
    }

    fn reset(&mut self) {
        self.decoder.reset();
    }
}

/// Tell each kind of work, and whether they add up. `tell` takes one line and lets
/// somebody look after the GPU's PMU.
pub fn tell(times: &WorkTimes, speed: &Speed, tell: &mut dyn FnMut(&str)) {
    let whole = speed.prompt_ticks + speed.step_ticks;
    let mut line = String::new();
    let mut count = 0;
    for kind in times.each(speed.ticks_per_second) {
        if count == IN_A_LINE {
            tell(&line);
            count = 0;
        }
        if count == 0 {
            line.clear();
            line.push_str("the answer's work, ms for the prompt + for the steps:");
        }
        let _ = write!(line, "{} {kind}", if count == 0 { "" } else { "," });
        count += 1;
    }
    if count > 0 {
        tell(&line);
    }
    line.clear();
    let _ = write!(
        line,
        "{}: {} ms of {} ms for the prompt and the steps",
        if times.adds_up(whole) {
            "All of that work together"
        } else {
            "NOTE: THE KINDS OF WORK DO NOT ADD UP within 5 %, do not plan with them"
        },
        speed.milliseconds(times.sum()),
        speed.milliseconds(whole)
    );
    tell(&line);
}
