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
//! | `gpu-no-room` | UEFI is asked for the GPU's memory where there is none |
//! | `gpu-guard@W` | one byte of a guard band changes in step 2: `start`, `before`, `after`, `end` |
//! | `gpu-wpr-region` | protected memory inside the GPU's own |
//! | `gpu-table`, `gpu-clock-stopped` | the device table has another reset number for the graphics engine; that engine's clock is stopped |
//! | `gpu-page` | the memory unit keeps another address than it was given |
//! | `gpu-stuck` | GPC 0 never comes out of its reset |
//! | `gpu-refused`, `gpu-flags-stay` | one write of the second list is refused; and its flag cannot be cleared |
//! | `gpu-panic` | the kernel panics in the middle of the second list |
//! | `gpu-busy` | the graphics engine never becomes idle |
//! | `gpu-wpr-small` | the protected memory is smaller than the image for ACR |
//! | `gpu-acr@W` | step 4: `no-core` and `pmu-held` before the start; `scrub-stuck`, `boot-fails`, `boot-stuck`, `false-pass`, `halt-stuck`; `signature`: ACR refuses the PMU's program; `flush-stuck` and `cache-stuck` after the start; `pmu-runs`: ACR has started the PMU's program; `hot`: ACR does not stop, and the chip gets too hot; `guard` and `panic` at the start |
//! | `gpu-pmu@W` | step 5: `locked`: the PMU's program never opens it; `no-init`: it sends no first message; `command-stays`: it never takes a command; `result`: it says that it failed; `halted` after the first command; `fecs-98` and `fecs-stuck`: FECS is never ready, with and without an error word; `hot`, `fast-clock`, `guard` and `panic` at the PMU's start; in the watch: `closes`: the PMU closes itself for good; `late-guard`; `gpccs-halts`, which is only told; `hot-later`: too hot after the watch |
//! | `gpu-copy@W` | step 6: `reset`: the PBDMA says that its engine was not reset; `no-mark`, `no-copy`, `wrong-byte`, `band` and `guard` of the copy; `old`: the GPU does not see what is only in the CPU's caches; `stuck`: the channel never leaves; `hot`: too hot during the copy |
//! | `gpu-context@W` | step 7: `no-answer`: the front end's power register does not answer; `bind`: FECS refuses the bind; `save`: it does not answer the save; `no-marks`: it says that it saved, and did not; `bundle`: the engine hangs at bundle 1000, in list 28; `ready`: the second mark does not come; `class`: nor does it, and the engine reports a class error; `stuck`: the channel never leaves; `guard`: a guard band changes; `hot`: too hot from the first change on |
//! | `gpu-vector@W` | step 8, at launch 57 of 201: `wrong-number`: one bit of a result is wrong; `late-result`: one result comes after the mark; `hang`: the kernel never ends; `hot`: nor does it, and the chip gets too hot |
//! | `gpu-matrix@W` | step 9, at product 3 of 41: `wrong-row`: one result has the other sign; `bits-only`: the lowest bit of one is wrong, which is only told; `old-input`: the vector is that of the product before; `beside`: something is written behind the results; `late-result`: one comes after the mark; `no-results`: none comes; `hang` and `hot` as in step 8. In the minute of case 2, at a place used for the third time: `minute-input`: the vector is that of the launch before; `minute-hang`. `weights`: with the last product of case 3 a byte of its weights changes; `weights-guard`: a guard band behind them |
//! | `gpu-answer@W` | step 10, with `llm-tiny`, in the fourth product of the token that is compared: `wrong-row`, `old-input`, and `bits-only`, which is only told. In the middle of the prompt: `hang`, `hot`, `no-results`, `late-result`, `beside` as in step 9; `no-row`: one row has no result; `no-number`: one is no number; `weights`: a byte behind the model's weights changes. `wrong-word`: from the second word of the answer on every sign is wrong. `few-logits`: those of the answer's last position are not kept |
//! | `gpu-memory-fast` | the memory clock reads 3199 MHz, which is only told |
//! | `gpu-probe@W` | the probe after step 6: `silent`: no register of its own answers, and each leaves an error flag; `flags-stay`: nor can the flag be cleared; `hot`: too hot meanwhile |
//!
//! From the reset of the graphics engine on, every other write to it counts as
//! one of a register list. Their number and a sum over addresses and values are
//! printed when the kernel waits for the engine to be idle, and the script
//! compares them with its netlist file. Those of step 5 go to
//! `gpu_test_pmu.rs`, those of step 6 to `gpu_test_copy.rs`, and those of step
//! 7 to `gpu_test_context.rs`, and the launches of steps 8 to 10 to
//! `gpu_test_launch.rs`. The same is done with what goes into the memories of
//! the GSP before ACR is started there.
//!
//! The firmware files are stand-ins, made by `scripts/test-orin-gpu.sh`, and
//! their list is `gpu_test_firmware.list`.
//!
//! Without a GPU node in the device tree none of it is reached.

#![cfg(all(feature = "cooling-test", feature = "orin-gpu", target_os = "uefi"))]

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use smallaios_arch_nvidia::tegra234::access::Registers;
use smallaios_arch_nvidia::tegra234::region::{High, Region, Window, SIZE};
use smallaios_arch_nvidia::tegra234::regs::{self, WINDOW_SIZE};
use smallaios_arch_nvidia::tegra234::window::{BLOCK, BLOCKS};

use crate::boot_uefi::heap_region;
use crate::cooling::{counter, frequency};
use crate::cooling_test::{has, has_parts};
use crate::gpu_test_context::{self, Engine};
use crate::gpu_test_copy::{self, device_row, Host};
use crate::gpu_test_launch;
use crate::gpu_test_pmu::{later, since_start, Programs};
use crate::mmio::check_device_page;
use crate::{cache, gpu_window, uart};

/// The watch after steps 5 to 8: long enough for one look in between.
pub const WATCH_SECONDS: u64 = 12;

/// What was switched on, by bit: power, GPUSYS, FUSE, a GPC.
static ON: AtomicU32 = AtomicU32::new(0);
const POWER: u32 = 1;
const GPUSYS: u32 = 2;
const GPC: u32 = 8;

/// The rate of a GPC clock. The preset is the one of our board.
static GPC_HZ: AtomicU32 = AtomicU32::new(918_000_000);

/// Whether the GPU's power was asked for.
static ASKED: AtomicBool = AtomicBool::new(false);
/// Whether the state of the GPU's power domain was asked for.
#[cfg(feature = "rates-test")]
static STATE_ASKED: AtomicBool = AtomicBool::new(false);

/// Whether the GPU's power was asked for.
#[cfg(feature = "rates-test")]
pub fn power_asked() -> bool {
    ASKED.load(Relaxed)
}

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
        // `gpu-power-off`: the domain reads "off" until its power is asked
        // for. Without the flag it reads "on" from the start, as the board's.
        #[cfg(feature = "rates-test")]
        (66, _)
            if first == 2
                && has("gpu-power-off")
                && !ASKED.load(Relaxed)
                && !(has("gpu-power-on-later") && STATE_ASKED.swap(true, Relaxed)) =>
        {
            0
        }
        (66, _) => 1,
        (22, 6) => u32::from(clock == 31),
        (22, 1) if has("gpu-fast") && ON.load(Relaxed) & GPC != 0 => 918_000_000,
        (22, 1) if since_start("fast-clock") && matches!(clock, 41 | 236) => 409_000_000,
        (22, 1) if matches!(clock, 41 | 236) => GPC_HZ.load(Relaxed),
        (22, 1) if clock == 31 && has("gpu-memory-fast") => 3_199_000_000,
        // Our board's, in the logs of steps 7 and 8.
        (22, 1) if clock == 304 => 918_000_000,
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

pub const FIRMWARE_LIST: &str = include_str!("gpu_test_firmware.list");

/// Memory for the weights of case 3 of step 9, and of step 10: 45 matrices of 512 rows instead of
/// 7680, for the time that they take here, and both guard bands.
pub const WINDOW_ASK: u64 = (45 << 20) + (128 << 10);

/// Where the GPU's memory must end. QEMU has nothing below 1 GiB that UEFI
/// could give away.
pub fn region_below() -> u64 {
    if has("gpu-no-room") {
        0x4000_0000
    } else {
        regs::REGION_BELOW
    }
}

/// The GPU's memory, for `gpu-wpr-region`.
static REGION: AtomicU64 = AtomicU64::new(0);

/// UEFI's stack is all there is, with 128 KiB, and before `gpu::run` about 7 KiB
/// of them are in use. So many bytes below that get a pattern.
const PAINTED: u64 = 96 * 1024;
const PATTERN: u64 = 0x5AFE_57AC_5AFE_57AC;
static STACK_TOP: AtomicU64 = AtomicU64::new(0);

/// Fill the free stack with a pattern, so that [`stack_ends`] sees every frame,
/// also of a function that touches no register and calls nothing.
#[inline(never)]
pub fn stack_begins() {
    let local = 0u64;
    let top = &raw const local as u64;
    STACK_TOP.store(top, Relaxed);
    // Not the frame of this function, nor what a call from it may use.
    for place in (top - PAINTED..top - 1024).step_by(8) {
        // SAFETY: within UEFI's stack, below everything that is in use. An
        // interrupt uses it, too, but has ended when this goes on.
        unsafe { core::ptr::write_volatile(place as *mut u64, PATTERN) };
    }
}

/// Tell how deep the stack was at most since [`stack_begins`], interrupts
/// included.
#[inline(never)]
pub fn stack_ends() {
    let top = STACK_TOP.load(Relaxed);
    let mut places = (top - PAINTED..top).step_by(8);
    // SAFETY: as above, and only read.
    let is_used =
        |place: &u64| unsafe { core::ptr::read_volatile(*place as *const u64) } != PATTERN;
    let deepest = places.find(is_used).unwrap_or(top);
    uart::puts("[test] stack for the GPU steps, KiB: ");
    uart::put_dec((top - deepest).div_ceil(1024));
    uart::puts("\n");
}

/// Print what the script compares with the GPU's memory: where this kernel's
/// image, stack, page tables and device tree are. The heap, the files and the
/// screen have lines of their own.
pub fn show_memory(
    region: Option<&Region>,
    high: Option<&High>,
    window: Option<&Window>,
    limit: u32,
) {
    gpu_test_context::step_limit(limit);
    let Some(region) = region else { return };
    gpu_test_copy::remember([
        Some(region.span()),
        high.map(High::span),
        window.map(Window::span),
    ]);
    REGION.store(region.base(), Relaxed);
    try_cache();
    extern "C" {
        /// The first byte of the image, from the linker.
        static __ImageBase: u8;
    }
    let image = &raw const __ImageBase;
    // SAFETY: the header of our own image: where its second part begins, and
    // in there the size of the whole.
    let size = unsafe {
        let second = image.add(0x3C).cast::<u32>().read_unaligned() as usize;
        image.add(second + 0x50).cast::<u32>().read_unaligned()
    };
    let tables: u64;
    // SAFETY: reading this register has no side effects.
    unsafe {
        core::arch::asm!("mrs {}, ttbr0_el1", out(reg) tables, options(nomem, nostack, preserves_flags))
    };
    let local = 0u8;
    let tree = crate::cooling::device_tree().map_or(0, |_| {
        // SAFETY: written once, before anything else ran.
        unsafe { crate::boot_uefi::DTB_PTR as u64 }
    });
    for (name, address) in [
        ("image", image as u64),
        ("image-end", image as u64 + u64::from(size)),
        ("stack", &raw const local as u64),
        ("tables", tables & 0xFFFF_FFFF_F000),
        ("tree", tree),
    ] {
        uart::puts("[test] in use: ");
        uart::puts(name);
        uart::puts(" 0x");
        uart::put_hex(address);
        uart::puts("\n");
    }
}

/// QEMU has no caches, so this shows only that the instructions are allowed,
/// reach no page that is not mapped, and change nothing.
fn try_cache() {
    let bytes: [u8; 1000] = core::array::from_fn(|i| i as u8);
    let bytes = core::hint::black_box(bytes);
    let (start, length) = (&raw const bytes as u64, bytes.len() as u64);
    // SAFETY: a variable of ours, from an address in the middle of a line.
    unsafe {
        cache::clean(start + 1, length - 2);
        cache::clean_and_invalidate(start + 1, length - 2);
        cache::clean(start, 0);
    }
    let same = core::hint::black_box(&bytes)
        .iter()
        .enumerate()
        .all(|(i, byte)| *byte == i as u8);
    uart::puts(if same {
        "[test] cache maintenance: content the same\n"
    } else {
        "[test] cache maintenance: CONTENT CHANGED\n"
    });
}

/// Called after memory was cleaned and invalidated.
pub fn show_cleaned(start: u64, length: u64) {
    if length == 64 || gpu_test_launch::is_quiet() {
        // Step 6 looks at one line again and again, step 8 at everything.
        return;
    }
    uart::puts("[test] cleaned and invalidated 0x");
    uart::put_hex(start);
    uart::puts(", bytes ");
    uart::put_dec(length);
    uart::puts("\n");
}

/// Change one byte in a guard band, if a flag says so.
pub fn damage_guard(region: Option<&Region>) {
    let Some(region) = region else { return };
    let (start, end) = region.span();
    for (name, address) in [
        ("start", start),
        ("before", region.base() - 1),
        ("after", region.base() + SIZE),
        ("end", end - 1),
    ] {
        if has_parts("gpu-guard@", name) {
            // SAFETY: a guard band is the GPU's alone.
            unsafe { change_byte(address) };
        }
    }
}

/// # Safety
/// The byte must be in the memory of the GPU or its guards.
pub unsafe fn change_byte(address: u64) {
    // SAFETY: as the caller promises.
    unsafe {
        let byte = address as *mut u8;
        byte.write_volatile(byte.read_volatile() ^ 1);
    }
    uart::puts("[test] changed a byte at 0x");
    uart::put_hex(address);
    uart::puts("\n");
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

/// The registers that keep what is written, and what UEFI left in them.
static KEPT: [(u32, AtomicU32); 7] = [
    (ENGINES, AtomicU32::new(0x1000)),
    (GPCS_RESET, AtomicU32::new(1)),
    (0x1140, AtomicU32::new(0)),
    (0x10_0C10, AtomicU32::new(0)),
    (0x10_0CC8, AtomicU32::new(0)),
    (0x10_0CCC, AtomicU32::new(0)),
    (0x40_0500, AtomicU32::new(0)),
];
const ENGINES: u32 = 0x600;
const GPCS_RESET: u32 = 0x41_A610;

fn kept(offset: u32) -> Option<&'static AtomicU32> {
    KEPT.iter()
        .find(|(known, _)| *known == offset)
        .map(|(_, value)| value)
}

/// Writes of the register lists, a sum over them, and the refused address.
static LIST_WRITES: AtomicU32 = AtomicU32::new(0);
static LIST_SUM: AtomicU32 = AtomicU32::new(0);
static REFUSED: AtomicU32 = AtomicU32::new(0);

fn list_write(offset: u32, value: u32) {
    let sum = [offset, value]
        .into_iter()
        .fold(LIST_SUM.load(Relaxed), |sum, word| {
            (sum ^ word).wrapping_mul(0x0100_0193)
        });
    LIST_SUM.store(sum, Relaxed);
    let before = LIST_WRITES.fetch_add(1, Relaxed);
    if before == 200 && (has("gpu-refused") || has("gpu-flags-stay")) {
        REFUSED.store(offset, Relaxed);
    }
    if before == 200 && has("gpu-panic") {
        panic!("asked for by the test");
    }
}

fn show_list_writes() {
    static SHOWN: AtomicBool = AtomicBool::new(false);
    if !SHOWN.swap(true, Relaxed) {
        uart::puts("[test] list writes: ");
        uart::put_dec(u64::from(LIST_WRITES.load(Relaxed)));
        uart::puts(", sum ");
        uart::put_dec(u64::from(LIST_SUM.load(Relaxed)));
        uart::puts("\n");
    }
}

/// Whether a flag asks for this fault of the GSP or of ACR.
fn acr(what: &str) -> bool {
    has_parts("gpu-acr@", what)
}

/// The GSP: its mailboxes, where the next word goes in each memory, a sum over
/// all that was written there, and how often its core was started.
static MAILBOXES: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static PLACES: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static GSP_SUM: AtomicU32 = AtomicU32::new(0);
static GSP_WORDS: AtomicU32 = AtomicU32::new(0);
static STARTS: AtomicU32 = AtomicU32::new(0);
static GSP_RESET: AtomicBool = AtomicBool::new(false);

/// Whether the probe has begun.
static PROBED: AtomicBool = AtomicBool::new(false);

/// Whether a flag asks for this fault, once the probe has begun.
fn probe(what: &str) -> bool {
    PROBED.load(Relaxed) && has_parts("gpu-probe@", what)
}

/// What a register of the probe's own reads if that is not zero.
fn probe_read(offset: u32) -> Option<u32> {
    // Step 7 reads some of these, and then there is no probe.
    if gpu_test_context::is_wanted() {
        return None;
    }
    let lists = [
        regs::PROBE_CHIP,
        regs::PROBE_BEFORE_WRITES,
        regs::PROBE_ERROR_WORDS,
        regs::PROBE_ENGINE_REPORT,
        regs::PROBE_GPC_REPORT,
        regs::PROBE_SM_REPORT,
        regs::PROBE_DOUBTFUL,
    ];
    let mut rows = lists
        .into_iter()
        .flatten()
        .flat_map(|register| (0..).map_while(|row| register.row(row)));
    if !rows.any(|row| row.offset() == offset) {
        return None;
    }
    if !PROBED.swap(true, Relaxed) {
        uart::puts("[test] the probe has begun\n");
    }
    if probe("hot") {
        // Long enough for the temperature monitor to look.
        let start = counter();
        while counter().wrapping_sub(start) < frequency() / 50 {}
    }
    (probe("silent") || probe("flags-stay")).then(|| {
        REFUSED.store(offset, Relaxed);
        0xBADF_1201
    })
}

/// Whether the temperature monitor must read a chip that is too hot.
pub fn is_hot() -> bool {
    (STARTS.load(Relaxed) > 0 && acr("hot"))
        || since_start("hot")
        || later("hot-later", 20)
        || gpu_test_copy::since_begin("hot")
        || gpu_test_context::since_begin("hot")
        || gpu_test_launch::is_hot()
        || probe("hot")
}

fn gsp_read(offset: u32) -> Option<u32> {
    let started = STARTS.load(Relaxed) > 0;
    Some(match offset {
        0x82_0AFC => u32::from(!acr("no-core")),
        0x10_A3C0 => u32::from(acr("pmu-held")),
        0x07_0000 => u32::from(started && acr("flush-stuck")),
        0x07_0010 => 2 * u32::from(acr("cache-stuck")),
        // As on our board, before ACR and after it.
        0x10_A0F4 => 0x1_A733 | u32::from(!started) << 12,
        0x10_B65C => 3 * u32::from(started && acr("pmu-runs")),
        0x11_00F4 if GSP_RESET.load(Relaxed) && acr("scrub-stuck") => 0x1000,
        0x11_0108 => 256 << 9 | 256,
        0x11_0040 if started => 0x0B * u32::from(acr("signature")),
        0x11_0044 if started && acr("signature") => 13,
        0x11_0040 => MAILBOXES[0].load(Relaxed),
        0x11_0044 => MAILBOXES[1].load(Relaxed),
        0x11_01C0 => PLACES[1].load(Relaxed),
        0x11_165C if !started => 0,
        0x11_165C if acr("boot-fails") => 2,
        0x11_165C if acr("boot-stuck") => 1,
        // Its last two bits are those of a pass.
        0x11_165C if acr("false-pass") => 0xBADF_0003,
        0x11_165C => 3,
        0x11_1388 if started && (acr("halt-stuck") || acr("hot")) => 0,
        0x11_1388 => 0x10,
        _ => return None,
    })
}

fn gsp_write(offset: u32, value: u32) {
    let port = match offset {
        0x11_0180 | 0x11_0184 => 0,
        _ => 1,
    };
    match offset {
        0x07_0000 | 0x07_0010 => gpu_test_launch::flushed(),
        0x11_03C0 => GSP_RESET.store(true, Relaxed),
        0x11_0040 => MAILBOXES[0].store(value, Relaxed),
        0x11_0044 => MAILBOXES[1].store(value, Relaxed),
        0x11_0180 | 0x11_01C0 => PLACES[port].store(value, Relaxed),
        0x11_0184 | 0x11_01C4 => {
            let place = PLACES[port].fetch_add(4, Relaxed);
            let sum = [offset, place, value]
                .into_iter()
                .fold(GSP_SUM.load(Relaxed), |sum, word| {
                    (sum ^ word).wrapping_mul(0x0100_0193)
                });
            GSP_SUM.store(sum, Relaxed);
            GSP_WORDS.fetch_add(1, Relaxed);
        }
        0x11_1388 => gsp_start(),
        _ => {}
    }
}

fn gsp_start() {
    uart::puts("[test] GSP started, ");
    uart::put_dec(u64::from(STARTS.fetch_add(1, Relaxed)));
    uart::puts(" times before, words ");
    uart::put_dec(u64::from(GSP_WORDS.load(Relaxed)));
    uart::puts(", sum ");
    uart::put_dec(u64::from(GSP_SUM.load(Relaxed)));
    uart::puts("\n");
    let [low, high] = [&MAILBOXES[0], &MAILBOXES[1]].map(|half| u64::from(half.load(Relaxed)));
    let descriptor = high << 32 | low;
    let region = REGION.load(Relaxed);
    if (region..region + SIZE).contains(&descriptor) {
        uart::puts("[test] ACR's descriptor:");
        for i in 0..24 {
            uart::puts(" ");
            // SAFETY: inside the GPU's memory, and the address was just given
            // to the GPU for that.
            let word = unsafe { (descriptor as *const u32).add(i).read_volatile() };
            uart::put_hex(u64::from(word));
        }
        uart::puts("\n");
    }
    if acr("guard") {
        // SAFETY: the first byte of the second guard.
        unsafe { change_byte(region + SIZE) };
    }
    if acr("panic") {
        panic!("asked for by the test");
    }
}

pub struct Gpu(Programs, Host, Engine);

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
        Self(
            Programs::new(REGION.load(Relaxed)),
            Host::new(),
            Engine::new(),
        )
    }
}

impl Registers for Gpu {
    fn read(&mut self, offset: u32) -> u32 {
        must_be_awake(offset);
        let ring = has("gpu-ring-stuck");
        if let Some(value) = probe_read(offset) {
            return value;
        }
        if let Some(value) = kept(offset) {
            let wrong = u32::from(offset == 0x10_0CC8 && has("gpu-page"));
            return value.load(Relaxed) ^ wrong;
        }
        if offset == 0x2_2804 && has("gpu-table") {
            return 0xC000_000B;
        }
        if let Some(value) = self.2.read(offset) {
            return value;
        }
        if let Some(value) = self.1.read(offset).or_else(|| device_row(offset)) {
            return value;
        }
        if let Some(value) = self.0.read(offset) {
            return value;
        }
        if let Some(value) = gsp_read(offset) {
            return value;
        }
        match offset {
            0 if has("gpu-chip") => 0xB7A0_00A1,
            0 => 0xB7B0_00A1,
            0x82_0410 if has("gpu-badf") => 0xBADF_1201,
            0x82_0410 if has("gpu-ones") => u32::MAX,
            0x82_0434 | 0x82_0410 | 0x82_05EC => 1,
            0x82_0C1C => 2,
            // Read only in the stage that reads the units in force: no TPC
            // off, one FBP off.
            #[cfg(feature = "rates-test")]
            0x82_0C38 => crate::rates_test::tpcs_off(),
            #[cfg(feature = "rates-test")]
            0x82_0D38 => 2,
            0x12_004C => 4 * u32::from(ring),
            0x12_0050 => u32::from(!has("gpu-ring-fails")),
            0x12_0058 => u32::from(ring || has("gpu-ring-fails")),
            0x50_2608 if has("gpu-no-units") => 0xBADF_1201,
            0x50_2608 => 4,
            0x1F_A81C | 0x1F_A820 if has("gpu-no-wpr") => 0,
            0x1F_A81C | 0x1F_A820 => {
                let start = if has("gpu-wpr-heap") {
                    heap_region().map_or(0, |heap| (heap.base + heap.size / 2) >> 12)
                } else if has("gpu-wpr-region") {
                    REGION.load(Relaxed) >> 12
                } else {
                    0x47_F000
                };
                let size = if has("gpu-wpr-small") { 0x20 } else { 0x7E0 };
                (start as u32 + if offset == 0x1F_A820 { size } else { 0 }) << 4
            }
            0x02_0200 if has("gpu-clock-stopped") => 2,
            0x12_006C => 2,
            0x10_0EC0 => 0x4100_1402,
            0x12_005C => u32::from(REFUSED.load(Relaxed) != 0),
            0x12_4120 => REFUSED.load(Relaxed),
            0x12_412C => 0xBAD0_0F01,
            // The fences read whatever they like.
            0x12_21FC | 0x12_41FC => u32::MAX,
            0x50_2610 => u32::from(!has("gpu-stuck")),
            0x40_0700 => {
                show_list_writes();
                u32::from(has("gpu-busy"))
            }
            _ => 0,
        }
    }

    fn write(&mut self, offset: u32, value: u32) {
        must_be_awake(offset);
        if let Some(register) = kept(offset) {
            register.store(value, Relaxed);
            if offset == ENGINES {
                self.1.engines(value);
            }
        } else if self.2.write(offset, value) {
            // One of step 7's.
        } else if self.1.write(offset, value) {
            // One of step 6's.
        } else if self.0.write(offset, value) {
            // One of step 5's.
        } else if (0x40_0000..0x50_0000).contains(&offset) {
            list_write(offset, value);
        } else if (0x11_0000..0x11_2000).contains(&offset)
            || matches!(offset, 0x07_0000 | 0x07_0010)
        {
            gsp_write(offset, value);
        } else if (offset, value) == (0x12_004C, 2)
            && !has("gpu-flags-stay")
            && !probe("flags-stay")
        {
            REFUSED.store(0, Relaxed);
        }
    }
}

/// The real chip would stop here without a word.
fn must_be_awake(offset: u32) {
    let needed = match offset {
        0x40_0000..0x60_0000 => POWER | GPUSYS | GPC,
        _ => POWER | GPUSYS,
    };
    let runs = |register, bit| kept(register).is_some_and(|v| v.load(Relaxed) & bit != 0);
    let held = needed & GPC != 0
        && !matches!(offset, GPCS_RESET | 0x50_2610)
        && !(runs(ENGINES, 1 << 12) && runs(GPCS_RESET, 1));
    if held {
        uart::puts("[test] GPU REGISTER WITHOUT POWER OR CLOCK: IN RESET\n");
        panic!("the chip would stop");
    }
    if ON.load(Relaxed) & needed != needed {
        uart::puts("[test] GPU REGISTER WITHOUT POWER OR CLOCK\n");
        panic!("the chip would stop");
    }
}
