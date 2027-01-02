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
//! | `tach-unmapped`, `tach-dead`, `tach-refused` | the fan's speed signal is on a page that is in use, reads all ones, gets no clock |
//! | `tach-keeps` | the speed signal shows the last good length even without pulses |
//! | `slow-ops` | operators of 3 s |
//! | `tach-far` | its page needs more new page tables |
//! | `screen-fails`, `screen-slow`, `screen-hold` | with `boot-screen`: graphics calls fail after a few, take 300 ms each; 4 s to look at the picture |
//! | `screen-uncached` | display memory is mapped as uncached, as on the Orin; without it the live panel must refuse |
//! | `screen-one-page` | as well, but one page in the middle is read-only |
//! | `screen-bad-write` | a write to the screen faults, 4 s after the timer started |
//! | `llm-tiny`, `llm-slow` | with `llm`: the prompt of the tiny test model; 20 ms more before every operator |
//! | `llm-stack` | with `llm`: the stack for the model has reached its last page |
//! | `gpu-…` | with `orin-gpu`: see `gpu_test.rs` |
//! | `rate-…`, `ina-…`, `power…` and more | with `rates-test`: see `rates_test.rs` |
//! | `pcie-…` | with `pcie-probe-test`: see `pcie_test.rs` |
//! | `brk@P`, `panic@P`, `hvc@P` | fail that way at point P, see [`point`] |

//!
//! `temperatures = "40000", "refuse", "silent", "86000";` in the same node are
//! the answers to one temperature request after another. The last one stays.
//! Without it the chip has 40.25 °C.

#![cfg(all(feature = "cooling-test", target_os = "uefi"))]

use core::sync::atomic::{
    AtomicPtr, AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};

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

pub fn has_parts(first: &str, second: &str) -> bool {
    flags().is_some_and(|flags| {
        flags.split(|&b| b == 0).any(|f| {
            f.strip_prefix(first.as_bytes())
                .is_some_and(|rest| rest == second.as_bytes())
        })
    })
}

/// What follows `prefix` in the flag that begins with it.
#[cfg(feature = "rates-test")]
pub fn value_of(prefix: &str) -> Option<&'static str> {
    flags()?
        .split(|&b| b == 0)
        .find_map(|flag| core::str::from_utf8(flag.strip_prefix(prefix.as_bytes())?).ok())
}

/// The flags in the device tree. Looked for once: that takes most of a
/// millisecond, and the pretended GPU asks with each access to a register.
fn flags() -> Option<&'static [u8]> {
    static PLACE: AtomicPtr<u8> = AtomicPtr::new(core::ptr::null_mut());
    static LENGTH: AtomicUsize = AtomicUsize::new(0);
    let place = PLACE.load(Acquire);
    if !place.is_null() {
        // SAFETY: both are from the slice below, and the device tree stays.
        return Some(unsafe { core::slice::from_raw_parts(place, LENGTH.load(Relaxed)) });
    }
    let found = crate::cooling::device_tree()?
        .by_path("/smallaios-test")?
        .property("flags")?;
    LENGTH.store(found.len(), Relaxed);
    PLACE.store(found.as_ptr().cast_mut(), Release);
    Some(found)
}

/// Fail here if a flag asks for it. Points: `before-fan`, `after-fan`,
/// `in-report` (while a fault is being printed), `in-fatal` (after that),
/// `panel` (4 s after the timer started, between writes to the screen),
/// `panel-late` (10 s, when a stopped fan is known).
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

/// The speed signal's page, for the page tables only: QEMU has flash memory
/// there and its firmware does not map it, like on the board.
const TACH_PAGE: u64 = 0x039C_0000;
/// Far from anything. QEMU has nothing there, so it is mapped but not read.
const FAR: u64 = 0x20_0000_0000;

pub fn open_tach() -> Result<Tach, &'static str> {
    const CONSOLE: u64 = 0x0900_0000;
    let page = if has("tach-unmapped") {
        TACH.as_ptr() as u64
    } else if has("tach-far") {
        FAR
    } else {
        TACH_PAGE
    };
    uart::puts("[test] speed signal, before: ");
    uart::puts(mmio::check_device_page(page).err().unwrap_or("ok"));
    uart::puts("\n");
    // SAFETY: nothing in QEMU changes when flash memory is read.
    let tables = unsafe { crate::one_page::map_like(page, CONSOLE)? };
    if page != FAR {
        // SAFETY: as above.
        unsafe { core::ptr::read_volatile(page as *const u32) };
        uart::puts("[test] speed signal, read\n");
    }
    uart::puts("[test] speed signal, mapped, new tables: ");
    uart::put_dec(tables as u64);
    uart::puts("\n");
    TACH_OPENED.store(interrupts::vcounter(), Relaxed);
    Ok(Tach)
}

/// Window setting and overflow flag of the stand-in.
static TACH: AtomicU32 = AtomicU32::new(0);
static TACH_OPENED: AtomicU64 = AtomicU64::new(0);
static TACH_COUNTS_FROM: AtomicU64 = AtomicU64::new(0);
static TACH_READS: AtomicU32 = AtomicU32::new(0);

/// `speeds = "5000", "0";` in the test node: turns per minute, one for each
/// second. The last one stays. One result in five is twice too high, as seen
/// on boards of this family.
pub struct Tach;

impl smallaios_kernel::tegra234::tach::Tach for Tach {
    fn read(&mut self) -> u32 {
        const OVERFLOW: u32 = 1 << 24;
        if has("tach-dead") {
            return u32::MAX;
        }
        let script = crate::cooling::device_tree()
            .and_then(|fdt| fdt.by_path("/smallaios-test")?.property("speeds"))
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .unwrap_or("5000");
        let second = interrupts::vcounter().wrapping_sub(TACH_OPENED.load(Relaxed)) / read_cntfrq();
        let mut words = script.split('\0').filter(|word| !word.is_empty());
        let last = words.clone().next_back().unwrap_or("0");
        let word = words.nth(second as usize).unwrap_or(last);
        let rpm = word.parse::<u32>().unwrap_or(0);
        let now = interrupts::vcounter();
        if rpm == 0 {
            // The counter overflows about half a second after the last pulse
            // or after the flag was cleared, and the flag stays until then.
            // Nobody knows what the length shows meanwhile.
            if now.wrapping_sub(TACH_COUNTS_FROM.load(Relaxed)) > read_cntfrq() * 519 / 1000 {
                TACH.fetch_or(OVERFLOW, Relaxed);
            }
            let length = if has("tach-keeps") { 12_125 } else { 0x7_FFFF };
            return TACH.load(Relaxed) | length;
        }
        TACH_COUNTS_FROM.store(now, Relaxed);
        let rpm = if TACH_READS.fetch_add(1, Relaxed) % 5 == 4 {
            rpm * 2
        } else {
            rpm
        };
        // Two pulses for each turn and each measurement.
        TACH.load(Relaxed) | (60 * 1_010_526 / rpm - 1)
    }
    fn write(&mut self, value: u32) {
        if value & 1 << 24 != 0 {
            TACH_COUNTS_FROM.store(interrupts::vcounter(), Relaxed);
        }
        let overflow = TACH.load(Relaxed) & !value & 1 << 24;
        TACH.store(value & 0b11 << 25 | overflow, Relaxed);
    }
}

pub type Bpmp = FakeBpmp;
pub struct FakeBpmp;

/// Whether a request is about the speed signal's clock or reset.
fn is_tach(number: u32, first: u32, second: u32) -> bool {
    match number {
        22 => first & 0xFF_FFFF == 152,
        _ => second == 95,
    }
}

impl FakeBpmp {
    /// What the BPMP does when its doorbell rings.
    fn step(&self) {
        let slow = has("slow")
            && interrupts::vcounter().wrapping_sub(OPENED.load(Relaxed)) < 3 * read_cntfrq();
        if has("silent") || slow {
            return;
        }
        #[cfg(feature = "orin-gpu")]
        if crate::gpu_test::since_power("gpu-mute") {
            return;
        }
        #[cfg(feature = "rates-test")]
        if crate::rates_test::is_busy() {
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
        // The stages that read rates and power, with answers of many words.
        #[cfg(feature = "rates-test")]
        if crate::rates_test::takes_long(&word) {
            return;
        }
        #[cfg(feature = "rates-test")]
        if let Some(answer) = crate::rates_test::answer(&word) {
            if let Some((error, data)) = answer {
                RECEIVE[MESSAGE / 4].store(error as u32, Relaxed);
                for (i, value) in data.into_iter().enumerate() {
                    RECEIVE[MESSAGE / 4 + 2 + i].store(value, Relaxed);
                }
                RECEIVE[WRITE_COUNT / 4].fetch_add(1, Relaxed);
            }
            // Taken, whether it is answered or not.
            SEND[READ_COUNT / 4].store(sent, Relaxed);
            return;
        }
        let (error, low): (i32, u32) = match (word(0), word(2)) {
            _ if has("refuses") => (-22, 0),
            #[cfg(feature = "orin-gpu")]
            (27, _) if crate::gpu_test::since_power("gpu-blind") => (-22, 0),
            #[cfg(feature = "orin-gpu")]
            (27, 1) if crate::gpu_test::is_hot() => (0, 96_000),
            (27, 1) if word(3) == 8 => match temperature() {
                Some(answer) => answer,
                None => {
                    // Taken, and never answered.
                    SEND[READ_COUNT / 4].store(sent, Relaxed);
                    return;
                }
            },
            (0, challenge) => (0, challenge << 1),
            (22 | 20, _) if has("tach-refused") && is_tach(word(0), word(2), word(3)) => (-22, 0),
            (20, 3) if matches!(word(3), 70 | 95) => (0, 0),
            (22, 0x0700_0098) => (0, 0),
            (22, 0x0200_0098) if word(4) == 1_010_526 => (0, 1_010_526),
            (22, 0x0100_0098) => (0, 1_010_526),
            (22, 0x0700_006B) => (0, 0),
            (22, 0x0200_006B) if word(4) == 19_200_000 => (0, 19_200_000),
            (22, 0x0100_006B) => (0, 19_200_000),
            #[cfg(feature = "pcie-probe-test")]
            (number, first) if crate::pcie_test::answer(number, first, word(3)).is_some() => {
                match crate::pcie_test::answer(number, first, word(3)).flatten() {
                    Some(answer) => answer,
                    None => {
                        // Taken, and never answered.
                        SEND[READ_COUNT / 4].store(sent, Relaxed);
                        return;
                    }
                }
            }
            #[cfg(feature = "orin-gpu")]
            (number, first) => {
                match crate::gpu_test::answer(number, first, word(3), word(4)) {
                    Some(Some(answer)) => answer,
                    Some(None) => {
                        // Taken, and never answered.
                        SEND[READ_COUNT / 4].store(sent, Relaxed);
                        return;
                    }
                    None => (-38, 0),
                }
            }
            #[cfg(not(feature = "orin-gpu"))]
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
