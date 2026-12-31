// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for the graphics engine of the Orin's
//! GPU and for FECS in it: part of `gpu_test.rs`, for step 7. The engine's
//! runlist and channel are in `gpu_test_copy.rs`.
//!
//! FECS gets the address of an instance block, and finds header, image and
//! patches through the kernel's page tables, as it writes the image. So the
//! addresses are compared with real ones. What is strict about the order is in
//! the model in `smallaios_arch_nvidia`.
//!
//! The number of all writes from the lists and a sum over them are printed when
//! FECS is asked to save, and the script compares them with its netlist file.

#![cfg(all(feature = "cooling-test", feature = "orin-gpu", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::cooling_test::has_parts;
use crate::gpu_test_copy::Host;
use crate::gpu_test_launch;
use crate::uart;

/// Whether step 7 is among the steps, and whether it has written something.
static WANTED: AtomicBool = AtomicBool::new(false);
static BEGUN: AtomicBool = AtomicBool::new(false);

pub fn step_limit(limit: u32) {
    WANTED.store(limit >= 7, Relaxed);
}

pub fn is_wanted() -> bool {
    WANTED.load(Relaxed)
}

/// Whether a flag asks for this fault of the context.
pub fn wrong(what: &str) -> bool {
    has_parts("gpu-context@", what)
}

/// The same, once step 7 has changed something.
pub fn since_begin(what: &str) -> bool {
    BEGUN.load(Relaxed) && wrong(what)
}

/// Registers that keep what is written, and what our board said about them.
const KEPT: [(u32, u32); 12] = [
    (0x40_4170, 0),
    (0x40_0088, 0xfe06_bfe7),
    (0x40_0080, 0x0030_03d2),
    (0x40_64c0, 0x8040_0280),
    (0x41_980c, 0x10),
    (0x41_be08, 0x24),
    (0x41_9bd8, 0x33f),
    (0x41_9ba4, 0x003d_07eb),
    (0x41_9c04, 0x6f0),
    (0x40_9614, 0x110),
    (0x41_a614, 0xa20),
    (0x40_9b00, 0),
];

const MARKS: [(u64, u32); 5] = [
    (0xfc, 0x600d_c0de),
    (0x100, 0xdead_ce11),
    (0x1fc, 0xface_b00c),
    (0x200, 0x0baf_f1ed),
    (0x2fc, 0xca5c_aded),
];
const IMAGE_BYTES: u64 = 0x7_d500;

pub struct Engine {
    kept: [(u32, u32); KEPT.len()],
    answer: u32,
    error: u32,
    argument: u32,
    /// The image that was bound.
    image: u64,
    /// The first list goes to its registers, between the bind and this.
    in_registers: bool,
    writes: u32,
    sum: u32,
    bundles: u32,
    hangs: bool,
}

impl Engine {
    pub const fn new() -> Self {
        Self {
            kept: KEPT,
            answer: 0x7_d500,
            error: 0,
            argument: 0,
            image: 0,
            in_registers: false,
            writes: 0,
            sum: 0,
            bundles: 0,
            hangs: false,
        }
    }

    /// A register, or `None` if it is none of these.
    pub fn read(&self, offset: u32) -> Option<u32> {
        if !is_wanted() {
            return None;
        }
        if offset == 0x40_4170 && wrong("no-answer") {
            return Some(0xbadf_1201);
        }
        if let Some((_, value)) = self.kept.iter().find(|(known, _)| *known == offset) {
            // The front end's power is there at once.
            let asked = u32::from(offset == 0x40_4170) << 4;
            return Some(value & !asked);
        }
        let begun = BEGUN.load(Relaxed);
        Some(match offset {
            0x2_2430 => 2,
            0x2_2434 => 4,
            0x50_4728 => 0x0781_eb60,
            0x50_472c => 0x1174,
            0x40_013c => 0x0079_01d3,
            0x40_4000 | 0x40_0704 | 0x40_4490 | 0x40_4600 | 0x40_5840 | 0x40_5a14 | 0x40_6018
            | 0x40_8030 => 0x8000_0000,
            0x40_4194 => 0x0100_0700,
            0x50_43f0 => 0x8440_7ffe,
            0x40_9800 if begun => self.answer,
            0x40_9818 if begun => self.error,
            0x40_0700 if begun => 5 * u32::from(self.hangs || gpu_test_launch::hangs()),
            0x40_0100 if Host::class_is_refused() => 1 << 20,
            0x40_0110 if Host::class_is_refused() => 4,
            0x41_a100 | 0x40_9100 if begun => 0x60,
            _ => return None,
        })
    }

    /// Returns whether this register is one of these.
    pub fn write(&mut self, offset: u32, value: u32) -> bool {
        if offset == 0x40_0614 {
            BEGUN.store(true, Relaxed);
        }
        if !BEGUN.load(Relaxed) || !matches!(offset, 0x40_0000..0x60_0000) {
            return false;
        }
        if let Some((_, kept)) = self.kept.iter_mut().find(|(known, _)| *known == offset) {
            *kept = value;
            return true;
        }
        let is_port = matches!(
            offset,
            0x40_0200 | 0x40_0204 | 0x40_020c | 0x40_4488 | 0x40_448c
        );
        self.in_registers &= offset != 0x41_9eb4;
        if is_port || self.in_registers {
            self.writes += 1;
            for word in [offset, value] {
                self.sum = (self.sum ^ word).wrapping_mul(0x0100_0193);
            }
        }
        match offset {
            0x40_0200 => {
                assert!(!self.hangs, "a bundle for an engine that hangs");
                self.bundles += 1;
                self.hangs = self.bundles == 1000 && wrong("bundle");
            }
            0x40_9800 => self.answer = value,
            0x40_9500 => self.argument = value,
            0x40_9504 => self.method(value),
            _ => {}
        }
        true
    }

    fn method(&mut self, method: u32) {
        assert_eq!(self.argument >> 28, 0xb);
        let block = u64::from(self.argument & 0x0fff_ffff) << 12;
        let long =
            |high: u64, low: u64| u64::from(Host::get(high)) << 32 | u64::from(Host::get(low));
        assert_eq!(Host::get(block + 0x20c), 0xcafe_ca11);
        let header = Host::walk(block, long(block + 0x214, block + 0x210) - 4, true);
        let image = Host::walk(block, long(header + 0x78, header + 0x7c), true);
        let patches = Host::walk(block, long(header + 0x18, header + 0x14), true);
        match method {
            3 => {
                assert_eq!((self.image, self.answer & 0x30), (0, 0));
                assert_eq!(Host::get(patches), 0x40_800c, "no patches");
                assert_eq!(Host::get(image + 0x10), 34);
                self.image = image;
                uart::puts("[test] FECS has bound the image at 0x");
                uart::put_hex(image);
                uart::puts("\n");
                if wrong("bind") {
                    self.answer |= 0x20;
                    self.error = 7;
                    return;
                }
                self.answer |= 0x10;
                self.in_registers = true;
            }
            9 => {
                assert_eq!((self.image, self.answer & 3), (image, 0));
                uart::puts("[test] writes of the first context's lists: ");
                uart::put_dec(u64::from(self.writes));
                uart::puts(", sum ");
                uart::put_dec(u64::from(self.sum));
                uart::puts("\n");
                if wrong("save") {
                    return;
                }
                for at in (0x20..0x300).chain(0x300..IMAGE_BYTES).step_by(4) {
                    if at != 0x60 {
                        Host::put(image + at, at as u32 ^ 0x5a5a_0000);
                    }
                }
                for (at, mark) in MARKS {
                    Host::put(image + at, if wrong("no-marks") { 0 } else { mark });
                }
                self.answer |= 1;
                self.kept[KEPT.len() - 1].1 = self.argument;
            }
            _ => panic!("FECS does not know this method"),
        }
    }
}
