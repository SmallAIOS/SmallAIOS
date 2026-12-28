// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for the Orin's GPU, beside
//! `cooling_test.rs`, and is told what goes wrong by the same flags:
//!
//! | Flag | Effect |
//! |---|---|
//! | `gpu-refuse@R`, `gpu-silent@R` | the power controller refuses request R or never answers it: `state`, `power`, `gpusys`, `fuse`, `gpc`, `rate` |
//! | `gpu-rate-needs-on` | the rate of a GPC clock is refused as long as the clock is off |
//! | `gpu-mute` | from the request for GPU power on, the power controller takes and answers nothing at all |
//! | `gpu-blind` | from then on it refuses to tell the temperature |
//! | `gpu-no-units` | the units of the GPC read 0xbadf1201 |
//! | `gpu-fast` | the GPC clock reads back 918 MHz |
//! | `gpu-chip`, `gpu-badf`, `gpu-ones` | another chip; a fuse that reads 0xbadf1201; all bits set |
//! | `gpu-ring-stuck`, `gpu-ring-fails` | the register ring never finishes, or does not connect |
//! | `gpu-no-wpr`, `gpu-wpr-heap` | no protected memory; protected memory inside the heap |
//! | `gpu-window-empty`, `gpu-window-partial` | the window is where QEMU's firmware maps nothing, or only the last five blocks |
//!
//! Without a GPU node in the device tree none of it is reached.

#![cfg(all(feature = "cooling-test", feature = "orin-gpu", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use smallaios_arch_nvidia::tegra234::access::Registers;
use smallaios_arch_nvidia::tegra234::regs::{self, WINDOW_SIZE};
use smallaios_arch_nvidia::tegra234::window::{BLOCK, BLOCKS};

use crate::boot_uefi::heap_region;
use crate::cooling_test::{has, has_parts};
use crate::mmio::check_device_page;
use crate::{gpu_window, uart};

/// What was switched on, by bit: power, GPUSYS, FUSE, a GPC.
static ON: AtomicU32 = AtomicU32::new(0);
const POWER: u32 = 1;
const GPUSYS: u32 = 2;
const GPC: u32 = 8;

/// The rate of a GPC clock. The preset is the one of our board.
static GPC_HZ: AtomicU32 = AtomicU32::new(918_000_000);

/// Whether the GPU's power was asked for.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether the power controller has this fault by now.
pub fn since_power(flag: &str) -> bool {
    ASKED.load(Relaxed) && has(flag)
}

/// The power controller's answer to a request about the GPU: `None` for all
/// others, `Some(None)` for silence.
pub fn answer(number: u32, first: u32, second: u32, third: u32) -> Option<Option<(i32, u32)>> {
    let clock = first & 0xFF_FFFF;
    let (name, bit) = match (number, first >> 24, clock) {
        (66, 0, 2) => ("state", 0),
        (66, 0, 1) => ("power", POWER),
        (22, 7, 304) => ("gpusys", GPUSYS),
        (22, 7, 40) => ("fuse", 4),
        (22, 7, 41 | 236) => ("gpc", GPC),
        (22, 2, 41 | 236) => ("rate", 0),
        (22, 1 | 3 | 6, 304 | 41 | 236 | 40 | 31) => ("", 0),
        _ => return None,
    };
    if number == 66 && second != 35 {
        return None;
    }
    if name == "power" {
        ASKED.store(true, Relaxed);
    }
    if since_power("gpu-mute") || has_parts("gpu-silent@", name) {
        return Some(None);
    }
    let waits = name == "rate" && ON.load(Relaxed) & GPC == 0 && has("gpu-rate-needs-on");
    if waits || has_parts("gpu-refuse@", name) {
        return Some(Some((-22, 0)));
    }
    ON.fetch_or(bit, Relaxed);
    if bit == GPC {
        uart::puts("[test] GPC clock switched on at ");
        uart::put_dec(u64::from(GPC_HZ.load(Relaxed)));
        uart::puts(" Hz\n");
    }
    let low = match (number, first >> 24) {
        (66, _) => 1,
        (22, 6) => u32::from(clock == 31),
        (22, 1) if has("gpu-fast") && ON.load(Relaxed) & GPC != 0 => 918_000_000,
        (22, 1) if matches!(clock, 41 | 236) => GPC_HZ.load(Relaxed),
        (22, 1) => 204_000_000,
        (22, 2) => {
            GPC_HZ.store(third, Relaxed);
            third
        }
        _ => third,
    };
    Some(Some((0, low)))
}

/// Where the window is. In QEMU's flash memory nothing changes when it is
/// read, and its firmware maps only some of it.
pub fn window() -> u64 {
    if has("gpu-window-empty") {
        0x0200_0000
    } else if has("gpu-window-partial") {
        0x03A0_0000
    } else {
        regs::WINDOW_BASE
    }
}

/// With a window that is partly mapped, ask for it to be mapped: it must be
/// refused, and every block stay as it was.
pub fn try_partial_window(like: u64) {
    if !has("gpu-window-partial") {
        return;
    }
    let state = || {
        core::array::from_fn::<_, BLOCKS, _>(|i| {
            check_device_page(window() + i as u64 * BLOCK).is_ok()
        })
    };
    let before = state();
    // SAFETY: flash memory, which nothing here uses.
    let result = unsafe { gpu_window::map(window(), like) };
    uart::puts("[test] partly mapped window: ");
    uart::put_dec(before.iter().filter(|mapped| **mapped).count() as u64);
    uart::puts(" of 8 mapped before, ");
    uart::puts(if state() == before { "same" } else { "OTHERS" });
    uart::puts(" after, answer: ");
    uart::puts(result.err().unwrap_or("MAPPED"));
    uart::puts("\n");
}

pub struct Gpu(());

impl Gpu {
    pub fn new() -> Self {
        if has("gpu-window-empty") {
            for page in 0..WINDOW_SIZE / 4096 {
                let address = window() + page * 4096;
                // SAFETY: just mapped, and flash memory.
                unsafe { core::ptr::read_volatile(address as *const u32) };
            }
            uart::puts("[test] every page of the window was read\n");
        }
        Self(())
    }
}

impl Registers for Gpu {
    fn read(&mut self, offset: u32) -> u32 {
        must_be_awake(offset);
        let ring = has("gpu-ring-stuck");
        match offset {
            0 if has("gpu-chip") => 0xB7A0_00A1,
            0 => 0xB7B0_00A1,
            0x82_0410 if has("gpu-badf") => 0xBADF_1201,
            0x82_0410 if has("gpu-ones") => u32::MAX,
            0x82_0434 | 0x82_0410 | 0x82_05EC => 1,
            0x82_0C1C => 2,
            0x12_004C => 4 * u32::from(ring),
            0x12_0050 => u32::from(!has("gpu-ring-fails")),
            0x12_0058 => u32::from(ring || has("gpu-ring-fails")),
            0x50_2608 if has("gpu-no-units") => 0xBADF_1201,
            0x50_2608 => 4,
            0x1F_A81C | 0x1F_A820 if has("gpu-no-wpr") => 0,
            0x1F_A81C | 0x1F_A820 => {
                let start = if has("gpu-wpr-heap") {
                    heap_region().map_or(0, |heap| (heap.base + heap.size / 2) >> 12)
                } else {
                    0x47_F000
                };
                (start as u32 + if offset == 0x1F_A820 { 0x7E0 } else { 0 }) << 4
            }
            _ => 0,
        }
    }

    fn write(&mut self, offset: u32, _: u32) {
        must_be_awake(offset);
    }
}

/// The real chip would stop here without a word.
fn must_be_awake(offset: u32) {
    let needed = match offset {
        0x50_2608 => POWER | GPUSYS | GPC,
        _ => POWER | GPUSYS,
    };
    if ON.load(Relaxed) & needed != needed {
        uart::puts("[test] GPU REGISTER WITHOUT POWER OR CLOCK\n");
        panic!("the chip would stop");
    }
}
