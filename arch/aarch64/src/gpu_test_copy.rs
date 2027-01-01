// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for the host and the copy engine of the
//! Orin's GPU: part of `gpu_test.rs`, for step 6. In step 7 the same host serves
//! the graphics engine's runlist, and `gpu_test_context.rs` has that engine.
//!
//! It finds the channel through the runlist in the kernel's memory, walks the
//! kernel's page tables, reads the commands and does what they say. So the
//! addresses are compared with real ones, which the model in
//! `smallaios_arch_nvidia` cannot do. What is strict about the order is there.
//!
//! QEMU has no caches. What the GPU would see of memory that was not cleaned is
//! chosen by a flag.

#![cfg(all(feature = "cooling-test", feature = "orin-gpu", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::cooling::counter;
use crate::cooling_test::has_parts;
use crate::gpu_test::change_byte;
use crate::gpu_test_context;
use crate::gpu_test_launch;
use crate::uart;

/// Whether step 6 has made its first change.
static BEGUN: AtomicBool = AtomicBool::new(false);

/// What the GPU may be given: first address, and the one after the last, of its
/// memory, of the high memory, and of the weights' high memory.
static MEMORY: [[AtomicU64; 2]; 3] = [const { [const { AtomicU64::new(0) }; 2] }; 3];

/// The weights' high memory with its guards, or zeros.
pub fn weights() -> (u64, u64) {
    let [start, end] = &MEMORY[2];
    (start.load(Relaxed), end.load(Relaxed))
}

pub fn remember(spans: [Option<(u64, u64)>; 3]) {
    for (place, span) in MEMORY.iter().zip(spans) {
        let (start, end) = span.unwrap_or_default();
        place[0].store(start, Relaxed);
        place[1].store(end, Relaxed);
    }
}

/// Whether a flag asks for this fault of the copy.
fn wrong(what: &str) -> bool {
    has_parts("gpu-copy@", what)
}

/// The same, once step 6 has changed something.
pub fn since_begin(what: &str) -> bool {
    BEGUN.load(Relaxed) && wrong(what)
}

/// The device table of our board, as it was printed on 2026-12-29: two graphics
/// engines, the second with a runlist of its own, four copy engines, and a
/// device without an engine.
const DEVICES: [u32; 20] = [
    0x8000_0040,
    0xc040_000c,
    0x00c0_0000,
    0x8001_0040,
    0xc040_0001,
    0x00c0_0c00,
    0x9300_000f,
    0xc010_4002,
    0x00c0_0001,
    0x9301_0010,
    0xc010_4003,
    0x00c0_0002,
    0x9302_0011,
    0xc010_4004,
    0x00c0_0400,
    0x9303_0012,
    0xc010_4005,
    0x00c0_0800,
    0x9400_0002,
    0x0011_0000,
];
/// Its size and rows.
pub fn device_row(offset: u32) -> Option<u32> {
    let row = offset.checked_sub(0x2_2800)? / 4;
    DEVICES.get(row as usize).copied()
}
pub const DEVICE_ROWS: u32 = (DEVICES.len() as u32) << 20 | 2;

/// The bits of the copy engines in 0x600, of ours, and of graphics engine 1.
const RESETS: u32 = 0x3c;
const OURS: u32 = 1 << 4;
const SECOND_GRAPHICS: u32 = 1 << 1;

/// Registers of our runlist, PBDMA and channel, and of the copy engine.
const L: u32 = 0xc0_0400;
const P: u32 = 0x4_1000;
const C: u32 = 0xc2_2004;
const CE: u32 = 0x10_4500;
/// The same of the graphics engine.
const L0: u32 = 0xc0_0000;
const P0: u32 = 0x4_0000;
const C0: u32 = 0xc2_0004;

/// What our board said about both runlists and PBDMAs, where it is not 0, by the
/// names of the copy engine's.
const COPY: [(u32, u32); 10] = [
    (L, 0x410),
    (L + 0x04, 0xc2_200b),
    (L + 0x08, 0x1_0000),
    (L + 0x10, 0x8004_1002),
    (L + 0x54, 0xef8a),
    (L + 0x108, 0x300),
    (L + 0x200, 0x0579_04b6),
    (L + 0x220, 0x803f_ffff),
    (L + 0x300, 0x7ff),
    (P + 0x15c, 0x05b5_01bc),
];
const GRAPHICS: [(u32, u32); 14] = [
    (L, 0x410),
    (L + 0x04, 0xc2_000b),
    (L + 0x10, 0x8004_0000),
    (L + 0x14, 0x8004_0801),
    (L + 0x28, 0x64),
    (L + 0x54, 0xef8a),
    (L + 0x108, 0x300),
    (L + 0x200, 0x02f1_06d0),
    (L + 0x220, 0x803f_ffff),
    (L + 0x300, 0x7ff),
    (P + 0x15c, 0x02d5_06ed),
    (P + 0xc0, 0x5_2aec),
    (P + 0xc8, 0x43_0380),
    (P + 0xd0, 0x47_3fdc),
];

/// The compute class was refused.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Registers that keep what is written, and what is in them before.
const KEPT: [(u32, u32); 13] = [
    (L + 0x28, 0),
    (L + 0x300, 0x7ff),
    (L + 0x94, 0),
    (L + 0x80, 0),
    (L + 0x84, 0),
    (CE + 0x14, 0),
    (CE + 0x1c, 0),
    (0x1714, 0),
    (P + 0xac, 0),
    (P + 0xc0, 0),
    (P + 0xc8, 0),
    (P + 0xd0, 0),
    (P + 0xd8, 0),
];
/// Events, which go when they are written back. Two are there at the start, as
/// a cold start may leave them. Our board had none.
const EVENTS: [(u32, u32); 4] = [
    (P + 0x108, 1 << 24),
    (P + 0x148, 0),
    (L + 0x100, 0x330),
    (0x10_0e60, 0),
];

const BLOCK_BYTES: usize = 0x1_0000;
/// The source as it was when the GPU got the list.
static mut EARLIER: [u32; BLOCK_BYTES / 4] = [0; BLOCK_BYTES / 4];

pub struct Host {
    kept: [(u32, u32); KEPT.len()],
    events: [(u32, u32); EVENTS.len()],
    engines: u32,
    user: u64,
    instance: u64,
    enabled: bool,
    /// The channel is on its PBDMA and engine.
    loaded: bool,
    get: u32,
    stage: u32,
    /// Step 8: where the GPU sees the descriptor of the next launch.
    descriptor: u64,
    /// Step 7: the graphics engine's runlist.
    graphics: bool,
}

impl Host {
    pub const fn new() -> Self {
        Self {
            kept: KEPT,
            events: EVENTS,
            engines: 0,
            user: 0,
            instance: 0,
            enabled: false,
            loaded: false,
            get: 0,
            stage: 0,
            descriptor: 0,
            graphics: false,
        }
    }

    pub fn class_is_refused() -> bool {
        REFUSED.load(Relaxed)
    }

    /// The registers of the runlist, PBDMA and channel that serve now, by the
    /// names of this file. The host serves the graphics engine from the first
    /// look at the number for its doorbell on.
    fn own(&mut self, offset: u32) -> u32 {
        assert!(
            !matches!(offset, 0xc0_0c00..0xc0_1000),
            "the runlist of graphics engine 1"
        );
        if !self.graphics && offset == L0 + 8 && gpu_test_context::is_wanted() {
            assert!(!self.loaded && !self.enabled);
            let bar2 = self.kept(0x1714);
            *self = Self {
                engines: self.engines,
                graphics: true,
                ..Self::new()
            };
            for (_, bits) in &mut self.events {
                *bits = 0;
            }
            for (register, value) in &mut self.kept {
                let of_board = GRAPHICS.iter().find(|(known, _)| known == register);
                *value = of_board.map_or(0, |(_, value)| *value);
            }
            self.write(0x1714, bar2);
        }
        match offset {
            _ if !self.graphics => offset,
            L0..0xc0_0400 => offset - L0 + L,
            P0..0x4_1000 => offset - P0 + P,
            C0 => C,
            0xc0_0400..0xc0_0800 | 0x4_1000..0x4_2000 | C => panic!("the copy engine's"),
            _ => offset,
        }
    }

    /// A new value of 0x600.
    pub fn engines(&mut self, value: u32) {
        assert_eq!(value & SECOND_GRAPHICS, 0, "graphics engine 1");
        if value & RESETS != 0 {
            BEGUN.store(true, Relaxed);
        }
        self.engines = value;
        // An engine in reset holds nothing.
        self.loaded &= value & OURS != 0 || wrong("stuck");
    }

    // Memory. The kernel gave these addresses to the GPU.

    fn place(address: u64) -> *mut u32 {
        let inside = MEMORY.iter().any(|[start, end]| {
            (start.load(Relaxed)..end.load(Relaxed).max(4) - 3).contains(&address)
        });
        assert!(inside && address.is_multiple_of(4), "not the GPU's memory");
        address as *mut u32
    }

    pub fn get(address: u64) -> u32 {
        // SAFETY: looked at in `place`: the GPU's own.
        unsafe { Self::place(address).read_volatile() }
    }

    pub fn put(address: u64, value: u32) {
        // SAFETY: as above, and the GPU may write there.
        unsafe { Self::place(address).write_volatile(value) }
    }

    fn long(address: u64) -> u64 {
        u64::from(Self::get(address + 4)) << 32 | u64::from(Self::get(address))
    }

    /// Through the page tables that an instance block names: five levels, each
    /// with its lowest bit, entries, and bytes of one.
    pub fn walk(instance: u64, place: u64, write: bool) -> u64 {
        let mut table = Self::long(instance + 0x200) >> 12 << 12;
        for (shift, entries, bytes) in [
            (47, 4, 8),
            (38, 512, 8),
            (29, 512, 8),
            (21, 256, 16),
            (12, 512, 8),
        ] {
            let number = place >> shift & (entries - 1);
            let entry = Self::long(table + number * bytes + bytes - 8);
            assert_eq!(entry & 0b110, 0b110, "nothing is shown there");
            table = (entry >> 8 & 0x1ff_ffff) << 12;
            if shift == 12 {
                assert!(entry & 1 == 1 && !(write && entry & 0x40 != 0));
            }
        }
        table | place & 0xfff
    }

    fn kept(&self, offset: u32) -> u32 {
        let found = self.kept.iter().find(|(known, _)| *known == offset);
        found.map_or(0, |(_, value)| *value)
    }

    fn raise(&mut self, offset: u32, bits: u32) {
        for (_, value) in self.events.iter_mut().filter(|(known, _)| *known == offset) {
            *value |= bits;
        }
    }

    /// A register, or `None` if it is none of these.
    pub fn read(&mut self, offset: u32) -> Option<u32> {
        let offset = self.own(offset);
        if let Some((_, value)) = self.events.iter().find(|(known, _)| *known == offset) {
            return Some(*value);
        }
        if self.kept.iter().any(|(known, _)| *known == offset) {
            return Some(self.kept(offset));
        }
        let of_board: &[_] = if self.graphics { &GRAPHICS } else { &COPY };
        let of_board = of_board.iter().find(|(known, _)| *known == offset);
        let of_board = of_board.map_or(0, |(_, value)| *value);
        let group = if self.loaded { 0x1_2001 } else { of_board };
        Some(match offset {
            0x2_24fc => DEVICE_ROWS,
            0x2_2444 => 4,
            0x1710 => 3,
            0x10_4000..0x10_5000 => {
                assert_ne!(self.engines & OURS, 0, "the copy engine is in reset");
                match offset {
                    0x10_4028 => 3,
                    0x10_4100..=0x10_4114 => 0xf,
                    _ if (CE..CE + 0x80).contains(&offset) => 0,
                    _ => panic!("not our copy engine"),
                }
            }
            C => (u32::from(self.enabled) << 1) | (0xc0 * u32::from(self.loaded)),
            _ if offset == P + 0x15c || offset == L + 0x200 => group,
            _ if (L..L + 0x400).contains(&offset) => of_board,
            // The graphics engine's runlist, only for the probe.
            0xc0_0004 => 0xc2_000b,
            0xc0_0010 => 0x8004_0000,
            _ => return None,
        })
    }

    /// Returns whether this register is one of these.
    pub fn write(&mut self, offset: u32, value: u32) -> bool {
        let offset = self.own(offset);
        if let Some((_, bits)) = self.events.iter_mut().find(|(known, _)| *known == offset) {
            *bits &= !value;
            return true;
        }
        if let Some((_, kept)) = self.kept.iter_mut().find(|(known, _)| *known == offset) {
            *kept = value;
            return true;
        }
        match offset {
            // Which page tables are to be forgotten: not those of the PMU.
            0x10_0cb8 | 0x10_0cbc => return BEGUN.load(Relaxed),
            0xbb_0090 => self.ring(value),
            C => self.enabled = value & 1 == 0 && value & 2 != 0,
            _ if offset == L + 0x88 => self.submit(value),
            _ if offset == L + 0x98 => {
                let stays = if self.graphics {
                    gpu_test_context::wrong("stuck") || gpu_test_launch::hangs()
                } else {
                    wrong("stuck")
                };
                if self.loaded && !stays {
                    self.loaded = false;
                    self.save();
                }
            }
            _ => return false,
        }
        true
    }

    fn submit(&mut self, entries: u32) {
        if entries == 0 {
            assert!(!self.loaded && !self.enabled);
            return;
        }
        assert_eq!((entries, self.instance), (2, 0), "a second submit");
        let list =
            u64::from(self.kept(L + 0x84)) << 32 | u64::from(self.kept(L + 0x80) >> 12 << 12);
        let word = |i: u64| Self::get(list + 4 * i);
        assert_eq!([word(0), word(1), word(2)], [0x8003_0001, 1, 1]);
        self.user = u64::from(word(5)) << 32 | u64::from(word(4) >> 9 << 9);
        self.instance = u64::from(word(7)) << 32 | u64::from(word(6) >> 12 << 12);
        // Where the engine saves itself, through BAR2.
        let bar2 = u64::from(self.kept(0x1714) & 0x0fff_ffff) << 12;
        let buffer = u64::from(Self::get(self.instance + 0x220))
            | u64::from(Self::get(self.instance + 0x224)) << 32;
        Self::walk(bar2, buffer, true);
        if self.graphics {
            uart::puts("[test] the GPU has the list of the graphics engine, found the image at 0x");
            uart::put_hex(Self::walk(self.instance, 0x810_0000, true));
            uart::puts("\n");
            return;
        }
        let earlier = &raw mut EARLIER;
        for (i, at) in (0..BLOCK_BYTES / 4).zip((0x45_0000..).step_by(4)) {
            let word = Self::get(Self::walk(self.instance, at, false));
            // SAFETY: one core, and only the copy reads it, later.
            unsafe { (*earlier)[i] = word };
        }
        uart::puts("[test] the GPU has the list, found the channel and its source at 0x");
        uart::put_hex(Self::walk(self.instance, 0x45_0000, false));
        uart::puts("\n");
    }

    fn ring(&mut self, token: u32) {
        assert_eq!(token, if self.graphics { 1 } else { 0x1_0001 });
        assert!(self.enabled);
        self.loaded = true;
        if !gpu_test_launch::is_quiet() {
            uart::puts("[test] doorbell ");
            uart::put_dec(u64::from(self.stage));
            uart::puts("\n");
        }
        let put = Self::get(self.user + 0x8c);
        // The ring has 512 entries, and is used again.
        assert_eq!(put, (self.stage + 1) % 512);
        if wrong("reset") {
            // The engine was not reset, it says.
            self.raise(P + 0x108, 1 << 24);
            return;
        }
        if !self.graphics && self.stage == 0 && (wrong("no-mark") || wrong("hot")) {
            return;
        }
        let ring = u64::from(Self::get(self.instance + 0x48))
            | u64::from(Self::get(self.instance + 0x4c) & 0xff) << 32;
        while self.get != put {
            let at = Self::walk(self.instance, ring + 8 * u64::from(self.get), false);
            let entry = Self::long(at);
            self.commands(entry & 0xff_ffff_fffc, entry >> 42 & 0x1f_ffff);
            self.get = (self.get + 1) % 512;
        }
        Self::put(self.user + 0x88, self.get);
        self.stage += 1;
    }

    fn commands(&mut self, start: u64, words: u64) {
        let word = |i: u64| Self::get(Self::walk(self.instance, start + 4 * i, false));
        // What the methods from 0x5c, 0x240 and 0x400 on were given.
        let (mut mark, mut own_mark, mut copy) = ([0; 5], [0; 3], [0; 8]);
        let mut last = [0; 5];
        let mut i = 0;
        while i < words {
            let header = word(i);
            assert_eq!(header >> 29, 1, "not a command");
            let (channel, count) = (header >> 13 & 7, header >> 16 & 0x1fff);
            for n in 0..count {
                let value = word(i + 1 + u64::from(n));
                let method = ((header & 0xfff) + n) * 4;
                let slot = |first: u32| ((method - first) / 4) as usize;
                match (channel, method) {
                    (1, _) if self.graphics => match method {
                        0x5c..=0x6c => {
                            mark[slot(0x5c)] = value;
                            if method == 0x6c {
                                self.mark(u64::from(mark[1]) << 32 | u64::from(mark[0]), mark[2]);
                            }
                        }
                        0 => {
                            assert_eq!(value, 0xc7c0);
                            let image = Self::walk(self.instance, 0x810_0000, true);
                            assert_eq!(Self::get(image + 0xfc), 0x600d_c0de);
                            if gpu_test_context::wrong("class") {
                                REFUSED.store(true, Relaxed);
                            }
                        }
                        0x158..=0x168 => {
                            last[slot(0x158)] = value;
                            let stays_out = gpu_test_context::wrong("ready")
                                || gpu_test_context::wrong("hot")
                                || gpu_test_launch::hangs()
                                || Self::class_is_refused();
                            if method == 0x168 && !stays_out {
                                let place = u64::from(last[3]) << 32 | u64::from(last[2]);
                                self.mark(place, last[0]);
                                if value == 0 {
                                    // Four words, with the time.
                                    let time = counter();
                                    self.mark(place + 8, time as u32);
                                    self.mark(place + 12, (time >> 32) as u32);
                                }
                            }
                            if method == 0x168 && gpu_test_context::wrong("guard") {
                                // SAFETY: the last byte of the second guard.
                                unsafe { change_byte(MEMORY[0][1].load(Relaxed) - 1) };
                            }
                        }
                        0x2b4 => self.descriptor = u64::from(value) << 8,
                        0x2c0 => {
                            assert_eq!(value, 3);
                            gpu_test_launch::start(self.instance, self.descriptor);
                        }
                        0x110 | 0x21c | 0x2a0 | 0x2a4 | 0x7b0 | 0x7b4 => {}
                        _ => panic!("another method of the compute class"),
                    },
                    (0, 0x5c..=0x6c) => {
                        mark[slot(0x5c)] = value;
                        if method == 0x6c {
                            self.mark(u64::from(mark[1]) << 32 | u64::from(mark[0]), mark[2]);
                        }
                    }
                    (4, 0) => assert_eq!(value, 0xc7b5),
                    (4, 0x240..=0x248) => own_mark[slot(0x240)] = value,
                    (4, 0x400..=0x41c) => copy[slot(0x400)] = value,
                    (4, 0x300) => {
                        assert_eq!((copy[6], copy[7]), (0x1_0000, 1));
                        assert_eq!(value & 0x3000, 0);
                        let long = |i| u64::from(copy[i]) << 32 | u64::from(copy[i + 1]);
                        self.copy(long(0), long(2));
                        if value & 0x18 == 8 {
                            let place = u64::from(own_mark[0]) << 32 | u64::from(own_mark[1]);
                            self.mark(place, own_mark[2]);
                        }
                    }
                    _ => panic!("another method"),
                }
            }
            i += 1 + u64::from(count);
        }
    }

    fn mark(&self, place: u64, number: u32) {
        Self::put(Self::walk(self.instance, place, true), number);
    }

    fn copy(&self, from: u64, to: u64) {
        if wrong("no-copy") {
            return;
        }
        let earlier = &raw const EARLIER;
        for i in 0..BLOCK_BYTES / 4 {
            let at = 4 * i as u64;
            let word = if wrong("old") {
                // SAFETY: written by the submit, long before.
                unsafe { (*earlier)[i] }
            } else {
                Self::get(Self::walk(self.instance, from + at, false))
            };
            Self::put(Self::walk(self.instance, to + at, true), word);
        }
        let target = Self::walk(self.instance, to, true);
        let end = MEMORY[0][1].load(Relaxed);
        for (what, address) in [
            ("wrong-byte", target + 0x1234),
            ("band", target + BLOCK_BYTES as u64 + 5),
            ("guard", end - 1),
        ] {
            if wrong(what) {
                // SAFETY: the GPU's memory, or its second guard.
                unsafe { change_byte(address) };
            }
        }
    }

    /// What the chip writes when the channel is taken off.
    fn save(&self) {
        for at in [0x08, 0x48, 0x1fc] {
            Self::put(self.instance + at, 0x1234_5678);
        }
        for word in [16, 17, 18, 19, 22, 23, 24] {
            Self::put(self.user + word * 4, 0x41_0000 + word as u32);
        }
    }
}
