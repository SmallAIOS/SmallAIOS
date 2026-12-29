// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for the PMU, FECS and GPCCS of the
//! Orin's GPU and for the programs in them: part of `gpu_test.rs`, for step 5.
//!
//! The program closes the PMU while it starts and while it works on a command:
//! an access is refused then and leaves an error flag. It writes each line of
//! its log only when the one before was read, and its first message after the
//! last. Commands and messages go through the kernel's memory, found with the
//! kernel's page tables. A second start or a wrong order panics.

#![cfg(all(feature = "cooling-test", feature = "orin-gpu", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use smallaios_arch_nvidia::tegra234::region::SIZE;

use crate::cooling::{counter, frequency};
use crate::cooling_test::has_parts;
use crate::uart;

/// Whether the PMU was started, and when.
static STARTED: AtomicBool = AtomicBool::new(false);
static STARTED_AT: AtomicU64 = AtomicU64::new(0);

/// Whether a flag asks for this fault of the programs.
fn wrong(what: &str) -> bool {
    has_parts("gpu-pmu@", what)
}

/// The same, once the PMU was started.
pub fn since_start(what: &str) -> bool {
    STARTED.load(Relaxed) && wrong(what)
}

/// The same, some seconds after the start: in the watch, or after it.
pub fn later(what: &str, seconds: u64) -> bool {
    since_start(what) && counter().wrapping_sub(STARTED_AT.load(Relaxed)) >= seconds * frequency()
}

const LINES: [&[u8]; 5] = [
    b"stand-in program: line 1\0",
    b"stand-in program: line 2, longer than the one before\0",
    b"stand-in program: line 3\0",
    b"stand-in program: line 4, across the end of the ring, or it should be\0",
    b"stand-in program: line 5, the last\0",
];
const RING: usize = 0x3f0;
const RING_AT: usize = 0xfc00;
const REFUSED: u32 = 0xbadf_5620;

/// Milliseconds: until the PMU opens, how long it is closed for a command, and
/// until its answer.
const OPENS: u64 = 30;
const CLOSED: u64 = 3;
const ANSWERS: u64 = 8;

/// Registers that keep what is written, and what is in them before.
const KEPT: [(u32, u32); 13] = [
    (0x17_e2b4, 0x10_0000),
    (0x10_0800, 4),
    (0x00_4c20, 4),
    (0x50_01d0, 0),
    (0x50_0c10, 0),
    (0x50_0c14, 0),
    (0x50_0c18, 0),
    (0x50_0c1c, 0),
    (0x50_4608, 0),
    (0x50_4e08, 0),
    (0x50_5608, 0),
    (0x50_5e08, 0),
    (0x10_0c80, 0x0800_0000),
];

pub struct Programs {
    region: u64,
    kept: [(u32, u32); KEPT.len()],
    /// Counts of the timer.
    started: Option<u64>,
    command_came: Option<u64>,
    root: u32,
    told: [u32; 2],
    ring: [u8; RING],
    place: usize,
    lines: usize,
    /// It has written where it may not.
    strayed: bool,
    written: usize,
    read: usize,
    commands: [u32; 2],
    messages: [u32; 2],
    init_sent: bool,
    done: u32,
    bus_errors: u32,
    gpccs_started: bool,
    fecs_started: bool,
    ready: u32,
    data: u32,
}

impl Programs {
    pub fn new(region: u64) -> Self {
        // So that a line goes across the end.
        let log_from = RING - 120;
        Self {
            region,
            kept: KEPT,
            started: None,
            command_came: None,
            root: 0,
            told: [0; 2],
            ring: [0; RING],
            place: 0,
            lines: 0,
            strayed: false,
            written: log_from,
            read: log_from,
            commands: [0; 2],
            messages: [0; 2],
            init_sent: false,
            done: 0,
            bus_errors: 0,
            gpccs_started: false,
            fecs_started: false,
            ready: 0,
            data: 0,
        }
    }

    fn since(start: Option<u64>) -> Option<u64> {
        start.map(|start| counter().wrapping_sub(start) * 1000 / frequency())
    }

    fn is_closed(&self) -> bool {
        // Without that it would be done before the chip is found to be hot.
        let never = wrong("locked") || wrong("hot");
        let starts = Self::since(self.started).is_some_and(|ms| ms < OPENS || never);
        let works = Self::since(self.command_came).is_some_and(|ms| ms < CLOSED);
        starts || works || later("closes", 4)
    }

    /// Memory of the kernel, at an address that the kernel gave to the GPU.
    fn memory(&self, address: u64) -> *mut u32 {
        let end = self.region + SIZE;
        assert!((self.region..end - 4).contains(&address) && address.is_multiple_of(4));
        address as *mut u32
    }

    fn get(&self, address: u64) -> u32 {
        // SAFETY: looked at in `memory`: the GPU's own.
        unsafe { self.memory(address).read_volatile() }
    }

    fn put(&self, address: u64, value: u32) {
        // SAFETY: as above, and the GPU may write there.
        unsafe { self.memory(address).write_volatile(value) }
    }

    /// Where the page tables say that the surface is.
    fn surface(&self) -> u64 {
        // The last of five tables is the last page of them.
        let last = (u64::from(self.root >> 4) << 12) + 4 * 4096;
        u64::from(self.get(last)) >> 8 << 12
    }

    fn message(&mut self, words: &[u32]) {
        let place = self.surface() + 0x1_0200 + 64 * u64::from(self.messages[0]);
        for (at, word) in (0..).zip(words) {
            self.put(place + 4 * at, *word);
        }
        self.messages[0] = (self.messages[0] + 1) % 16;
    }

    /// What the program has done by now.
    fn go_on(&mut self) {
        if !self.strayed && later("late-guard", 4) {
            self.strayed = true;
            // SAFETY: the first byte of the second guard.
            unsafe { crate::gpu_test::change_byte(self.region + SIZE) };
        }
        if self.is_closed() || self.started.is_none() {
            return;
        }
        if self.read == self.written {
            if let Some(line) = LINES.get(self.lines) {
                for byte in *line {
                    self.ring[self.written] = *byte;
                    self.written = (self.written + 1) % RING;
                }
                self.lines += 1;
            } else if !self.init_sent && !wrong("no-init") {
                self.init_sent = true;
                // Unit 1 and 64 bytes; queue 1 at byte 22; a heap of 2048
                // bytes at byte 38.
                let mut init = [0; 16];
                init[1] = 0x4001;
                init[5] = 1 << 16;
                init[9] = 2048 << 16;
                self.message(&init);
            }
        }
        let came = Self::since(self.command_came);
        if came.is_some_and(|ms| ms >= ANSWERS) && !wrong("command-stays") {
            self.command_came = None;
            let slot = self.commands[1];
            self.commands[1] = self.commands[0];
            self.done += 1;
            let content = self.surface() + 0x8200 + 2048 * u64::from(slot) + 20;
            let kind = self.get(content) & 0xffff;
            self.put(content, kind | u32::from(wrong("result")) << 24);
            self.message(&[0, 0x2c0a | self.done << 24]);
        }
    }

    /// A register, or `None` if it is none of these.
    pub fn read(&mut self, offset: u32) -> Option<u32> {
        if let Some((_, value)) = self.kept.iter().find(|(known, _)| *known == offset) {
            // The memory unit has room, and has done all.
            return Some(value | if offset == 0x10_0c80 { 0x10_8000 } else { 0 });
        }
        self.go_on();
        let started = self.started.is_some();
        Some(match offset {
            0x1100 => self.bus_errors,
            0x4c7c => 2,
            // As on our board: TPCs 0 and 2, and 1 and 3.
            0x50_0c30 => 5,
            0x50_0c34 => 0xa,
            0x50_0c50 => 3,
            0x40_9800 => self.ready,
            0x40_9818 => 0x98 * u32::from(self.fecs_started && wrong("fecs-98")),
            0x41_a100 => 0x10 * u32::from(later("gpccs-halts", 4)),
            0x40_9280 if self.done == 2 => 0xaf88,
            0x10_b65c if started => 3,
            0x10_a0f4 if started => 0x1_8733 | u32::from(self.is_closed()) << 13,
            0x10_a040 | 0x10_a044 if !started => self.told[usize::from(offset == 0x10_a044)],
            0x10_b388 if !started => 0x10,
            0x10_a000..0x10_c000 if !started => return None,
            0x10_a000..0x10_c000 if self.is_closed() => {
                self.bus_errors = 4;
                REFUSED
            }
            0x10_b388 => 0x10 * u32::from(self.done == 1 && wrong("halted")),
            0x10_a108 => 256 << 9 | 256,
            0x10_a1c4 => {
                let at = self.place;
                self.place += 4;
                match at.checked_sub(RING_AT) {
                    Some(at) if at < RING => {
                        u32::from_le_bytes(core::array::from_fn(|i| self.ring[at + i]))
                    }
                    Some(0x3f8) => RING as u32,
                    Some(0x3fc) => 0xf007_ba11,
                    _ => 0,
                }
            }
            0x10_a81c => self.written as u32,
            0x10_a83c => self.read as u32,
            0x10_a804 => self.commands[0],
            0x10_a824 => self.commands[1],
            0x10_a4c8 => self.messages[0],
            0x10_a4cc => self.messages[1],
            0x10_a008 => 0xc0,
            0x10_b528 | 0x10_b52c => 0xd0,
            _ => return None,
        })
    }

    /// Returns whether this register is one of these.
    pub fn write(&mut self, offset: u32, value: u32) -> bool {
        if let Some((_, kept)) = self.kept.iter_mut().find(|(known, _)| *known == offset) {
            *kept = value;
            return true;
        }
        self.go_on();
        let started = self.started.is_some();
        if started && matches!(offset, 0x10_a000..0x10_c000) && self.is_closed() {
            self.bus_errors = 4;
            return true;
        }
        match offset {
            0x1100 => self.bus_errors &= !value,
            0x10_0cb8 => self.root = value,
            0x10_a040 | 0x10_a044 => self.told[usize::from(offset == 0x10_a044)] = value,
            0x10_b388 => self.start(),
            0x10_a1c0 => self.place = value as usize & 0xffff,
            0x10_a83c => self.read = value as usize,
            0x10_a4cc => self.messages[1] = value,
            0x10_a804 => {
                assert!(self.init_sent && self.command_came.is_none());
                self.commands[0] = value;
                self.command_came = Some(counter());
            }
            0x41_a130 => {
                assert_eq!(self.done, 2, "GPCCS is not loaded");
                self.gpccs_started = true;
            }
            0x40_9130 => {
                assert!(self.gpccs_started && !self.fecs_started);
                self.fecs_started = true;
                self.ready = u32::from(!wrong("fecs-98") && !wrong("fecs-stuck"));
            }
            0x40_9800 => self.ready = value,
            0x40_9500 => self.data = value,
            0x40_9504 if (value, self.data) == (0x10, 0) => self.ready = 0x7_d500,
            0x40_9504 => assert_eq!((value, self.data), (0x21, 0x3fff_ffff)),
            0x40_9804 | 0x40_9818 | 0x40_9b00 => {}
            _ => return false,
        }
        true
    }

    fn start(&mut self) {
        assert!(self.started.is_none(), "the PMU is started twice");
        uart::puts("[test] PMU started\n");
        self.started = Some(counter());
        STARTED_AT.store(counter(), Relaxed);
        STARTED.store(true, Relaxed);
        let told = u64::from(self.told[0]) | u64::from(self.told[1] ^ 0x8060_0000) << 32;
        assert_eq!(self.get(told).to_le_bytes(), *b"MRVN");
        self.surface();
        if wrong("guard") {
            // SAFETY: the first byte of the second guard.
            unsafe { crate::gpu_test::change_byte(self.region + SIZE) };
        }
        if wrong("panic") {
            panic!("asked for by the test");
        }
    }
}
