// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for the Orin's power controller and
//! fan, and makes things go wrong on request.
//!
//! QEMU has neither device, so these live in ordinary memory. The device
//! tree given to QEMU chooses what happens, in `/smallaios-test`:
//!
//! ```text
//! flags = "silent", "fast";
//! ```
//!
//! | Flag | Effect |
//! |---|---|
//! | `silent`, `slow`, `refuses` | the BPMP never answers, answers after 3 s, answers with an error |
//! | `bad-readback` | the fan's register does not take the value |
//! | `unmapped` | a page is checked that is not mapped |
//! | `no-timer`, `stay-in-uefi` | pretend that step failed |
//! | `off-returns`, `audit-stuck` | the power-off call returns; the audit record never ends |
//! | `fast` | the 60 s countdown takes 5 s |
//! | `work`, `long-work` | pieces of work, one after another, 6 s each or endless |
//! | `stuck`, `late`, `deaf` | work that never reaches a boundary, or after 32 s, or ignores the answer |
//! | `limits` | the board test of the limits, shortened |
//! | `brk@P`, `panic@P`, `hvc@P` | fail that way at point P, see [`point`] |

//!
//! `temperatures = "40000", "refuse", "silent", "86000";` in the same node are
//! the answers to one temperature request after another. The last one stays.
//! Without it the chip has 40.25 °C.

#![cfg(all(feature = "cooling-test", target_os = "uefi"))]

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::tegra234::bpmp::{
    Channel, Page, ACK, ESTABLISHED, MESSAGE, READ_COUNT, STATE, SYNC, WRITE_COUNT,
};
use smallaios_kernel::tegra234::fan::Pwm;

use crate::{interrupts, mmio, uart};

/// Whether the device tree sets this flag.
pub fn has(flag: &str) -> bool {
    has_parts(flag, "")
}

fn has_parts(first: &str, second: &str) -> bool {
    crate::cooling::device_tree()
        .and_then(|fdt| fdt.by_path("/smallaios-test")?.property("flags"))
        .is_some_and(|flags| {
            flags.split(|&b| b == 0).any(|f| {
                f.strip_prefix(first.as_bytes())
                    .is_some_and(|rest| rest == second.as_bytes())
            })
        })
}

/// Fail here if a flag asks for it. Points: `before-fan`, `after-fan`,
/// `in-report` (while a fault is being printed), `in-fatal` (after that).
pub fn point(name: &str) {
    if has_parts("panic@", name) {
        panic!("asked for by the device tree");
    }
    // SAFETY: both end in a handler that does not return.
    unsafe {
        if has_parts("brk@", name) {
            core::arch::asm!("brk #0x5A");
        }
        if has_parts("hvc@", name) {
            core::arch::asm!("hvc #0x5A");
        }
    }
}

const WORDS: usize = 64;
static SEND: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];
static RECEIVE: [AtomicU32; WORDS] = [const { AtomicU32::new(0) }; WORDS];
static FAN: AtomicU32 = AtomicU32::new(0);
static OPENED: AtomicU64 = AtomicU64::new(0);

pub fn open(verbose: bool) -> Result<(FakeBpmp, Fan), &'static str> {
    // The checks run on real addresses: the console's page, and one where
    // QEMU has nothing.
    const CONSOLE: u64 = 0x0900_0000;
    const NOTHING: u64 = 1 << 47;
    let address = if has("unmapped") { NOTHING } else { CONSOLE };
    if verbose {
        uart::puts("[test] A stand-in answers for the BPMP and the fan\n");
        // What the board's firmware left: counters in use.
        for page in [&SEND, &RECEIVE] {
            page[WRITE_COUNT / 4].store(0x2AA, Relaxed);
            page[READ_COUNT / 4].store(0x2AA, Relaxed);
        }
        OPENED.store(interrupts::vcounter(), Relaxed);
    }
    mmio::check_device_page(address)?;
    Ok((FakeBpmp, Fan))
}

/// How often the temperature was asked for.
static ASKED: AtomicU32 = AtomicU32::new(0);

/// The next answer from the script: a temperature, an error, or nothing.
fn temperature() -> Option<(i32, u32)> {
    let script = crate::cooling::device_tree()
        .and_then(|fdt| fdt.by_path("/smallaios-test")?.property("temperatures"))
        .and_then(|bytes| core::str::from_utf8(bytes).ok())
        .unwrap_or("40250");
    let asked = ASKED.fetch_add(1, Relaxed) as usize;
    let mut words = script.split('\0').filter(|word| !word.is_empty());
    let last = words.clone().next_back()?;
    match words.nth(asked).unwrap_or(last) {
        "silent" => None,
        "refuse" => Some((-22, 0)),
        number => Some((0, number.parse::<i32>().unwrap_or(0) as u32)),
    }
}

pub type Bpmp = FakeBpmp;
pub struct FakeBpmp;

impl FakeBpmp {
    /// What the BPMP does when its doorbell rings.
    fn step(&self) {
        let slow = has("slow")
            && interrupts::vcounter().wrapping_sub(OPENED.load(Relaxed)) < 3 * read_cntfrq();
        if has("silent") || slow {
            return;
        }
        let ours = RECEIVE[STATE / 4].load(Relaxed);
        let next = match (ours, SEND[STATE / 4].load(Relaxed)) {
            (_, SYNC) => ACK,
            (SYNC, ACK) | (ACK, ACK | ESTABLISHED) => ESTABLISHED,
            _ => ours,
        };
        if next != ours {
            if ours != ACK {
                RECEIVE[WRITE_COUNT / 4].store(0, Relaxed);
                SEND[READ_COUNT / 4].store(0, Relaxed);
            }
            RECEIVE[STATE / 4].store(next, Relaxed);
            return;
        }
        let sent = SEND[WRITE_COUNT / 4].load(Relaxed);
        if ours != ESTABLISHED || sent == SEND[READ_COUNT / 4].load(Relaxed) {
            return;
        }
        let word = |i: usize| SEND[MESSAGE / 4 + i].load(Relaxed);
        let (error, low): (i32, u32) = match (word(0), word(2)) {
            _ if has("refuses") => (-22, 0),
            (27, 1) if word(3) == 8 => match temperature() {
                Some(answer) => answer,
                None => {
                    // Taken, and never answered.
                    SEND[READ_COUNT / 4].store(sent, Relaxed);
                    return;
                }
            },
            (0, challenge) => (0, challenge << 1),
            (20, 3) if word(3) == 70 => (0, 0),
            (22, 0x0700_006B) => (0, 0),
            (22, 0x0200_006B) if word(4) == 19_200_000 => (0, 19_200_000),
            (22, 0x0100_006B) => (0, 19_200_000),
            _ => (-38, 0),
        };
        RECEIVE[MESSAGE / 4].store(error as u32, Relaxed);
        RECEIVE[MESSAGE / 4 + 2].store(low, Relaxed);
        RECEIVE[MESSAGE / 4 + 3].store(0, Relaxed);
        SEND[READ_COUNT / 4].store(sent, Relaxed);
        RECEIVE[WRITE_COUNT / 4].fetch_add(1, Relaxed);
    }
}

impl Channel for FakeBpmp {
    fn read(&mut self, page: Page, offset: usize) -> u32 {
        match page {
            Page::Send => SEND[offset / 4].load(Relaxed),
            Page::Receive => RECEIVE[offset / 4].load(Relaxed),
        }
    }
    fn write(&mut self, page: Page, offset: usize, value: u32) {
        match page {
            Page::Send => SEND[offset / 4].store(value, Relaxed),
            Page::Receive => RECEIVE[offset / 4].store(value, Relaxed),
        }
    }
    fn barrier(&mut self) {}
    fn ring(&mut self) {}
    /// The client looks at the clock in every waiting loop, so that is when
    /// the other side gets its turn.
    fn now(&mut self) -> u64 {
        self.step();
        interrupts::vcounter()
    }
}

/// Prints every write, for the log checker.
pub struct Fan;

impl Pwm for Fan {
    fn read(&mut self) -> u32 {
        FAN.load(Relaxed)
    }
    fn write(&mut self, value: u32) {
        if !has("bad-readback") {
            FAN.store(value, Relaxed);
        }
        // On a line of its own even inside a fault report.
        uart::puts("\n[test] fan register <- 0x");
        uart::put_hex(value as u64);
        uart::puts("\n");
    }
}
