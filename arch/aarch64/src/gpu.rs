// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The Orin's GPU, for `smallaios_arch_nvidia::tegra234` (OpenSpec
//! `orin-ga10b-compute-v1`): this file is the board, the steps are there.
//!
//! From step 3 on it also needs firmware files and memory of its own, which
//! `gpu_prepare.rs` gets while UEFI still runs, and from step 8 on our own
//! kernels: `gpu_kernels.rs`. In step 10 a language model answers with it:
//! `gpu_answer.rs`.
//!
//! Nothing here touches the GPU unless the file `\gpu\step.txt` beside the
//! kernel holds a number above 0.

#![cfg(all(feature = "orin-gpu", target_os = "uefi"))]

use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use smallaios_arch_nvidia::tegra234::access::Powered;
use smallaios_arch_nvidia::tegra234::answer::Model;
use smallaios_arch_nvidia::tegra234::image::Image;
use smallaios_arch_nvidia::tegra234::matrix;
use smallaios_arch_nvidia::tegra234::region::{High, Ours, Region, Window};
use smallaios_arch_nvidia::tegra234::steps::{ask_for_power_cut, MAX_LIMIT_FILE};
use smallaios_arch_nvidia::tegra234::{self, Board, Choice, End, Memory};
use smallaios_kernel::fdt::Fdt;
use smallaios_kernel::tegra234::bpmp::{Error, Request};
use smallaios_kernel::work_gate::{self, Reason, Work};

use crate::cooling::{self, counter, frequency};
#[cfg(feature = "llm")]
use crate::gpu_answer;
use crate::uefi::{BootServices, Handle, Status, SystemTable};
use crate::uefi_files::{CallError, Opened};
use crate::{boot_uefi, cache, gpu_kernels, gpu_prepare, gpu_window, heat, platform, tick, uart};

#[cfg(feature = "cooling-test")]
pub(crate) use crate::gpu_test as hardware;
#[cfg(not(feature = "cooling-test"))]
pub(crate) use orin as hardware;

/// How long to wait for the temperature monitor to accept work.
const PATIENCE_SECONDS: u64 = 30;

/// The highest step the person at the board permits.
static LIMIT: AtomicU32 = AtomicU32::new(0);

/// Whether a step has changed what only a power cycle can undo. Stays set:
/// after a crash nobody can say whether the GPU was left alone.
static CHANGED: AtomicBool = AtomicBool::new(false);

/// Whether the step in which a model answers is permitted.
#[cfg(feature = "llm")]
pub(crate) fn wants_answer() -> bool {
    LIMIT.load(Relaxed) >= tegra234::ANSWER_STEP
}

/// Whether a fatal error must switch the board off, for [`cooling::end_fatal`].
pub fn is_changed() -> bool {
    CHANGED.load(Relaxed)
}

/// Text for the console, for `write!`.
struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        uart::puts(text);
        Ok(())
    }
}

pub(crate) fn say(line: fmt::Arguments<'_>) {
    let _ = writeln!(Console, "[gpu]  {line}");
}

pub(crate) fn say_next(line: fmt::Arguments<'_>) {
    let _ = writeln!(Console, ">> [gpu]  {line}");
}

/// Read a small file in `\gpu`, up to a full buffer. Returns its length.
///
/// # Safety
/// As for [`read_limit`].
pub(crate) unsafe fn read_small(
    services: &BootServices,
    image: Handle,
    name: &str,
    buffer: &mut [u8],
) -> Result<usize, CallError> {
    // SAFETY: as the caller promises.
    unsafe {
        let file = Opened::root(services, image)?
            .open("gpu")
            .and_then(|directory| directory.open(name))
            .map_err(|status| ("opening it", status))?;
        // A read may stop early: go on until the end or a full buffer.
        let mut length = 0;
        while length < buffer.len() {
            match file.read(&mut buffer[length..])? {
                0 => break,
                more => length += more,
            }
        }
        Ok(length)
    }
}

/// Read the step file. Without one, or with anything wrong, the limit stays 0.
/// With 3 or more in it, get ready for that, or fall back to 2.
///
/// # Safety
/// Boot services must be running, `image` and `system_table` be UEFI's, and
/// the console must no longer use UEFI.
pub unsafe fn read_limit(image: Handle, system_table: *const SystemTable) {
    say_next(format_args!("Looking for \\gpu\\step.txt"));
    uart::flush();
    let mut buffer = [0; MAX_LIMIT_FILE + 1];
    // SAFETY: as the caller promises.
    let read = unsafe {
        let services = &*(*system_table).boot_services;
        read_small(services, image, "step.txt", &mut buffer)
    };
    let length = match read {
        Ok(length) => length,
        Err((_, Status::NOT_FOUND)) => {
            say(format_args!(
                "No \\gpu\\step.txt: step limit 0, the GPU stays untouched"
            ));
            return;
        }
        Err((what, status)) => {
            say(format_args!(
                "\\gpu\\step.txt: {what} failed, status={:#x}: step limit 0, the GPU stays \
                 untouched",
                status.0
            ));
            return;
        }
    };
    match tegra234::parse_limit(&buffer[..length]) {
        Ok(0) => say(format_args!("Step limit 0, the GPU stays untouched")),
        Ok(limit) => {
            say(format_args!("Step limit {limit}, from \\gpu\\step.txt"));
            // SAFETY: as the caller promises.
            let limit = unsafe { gpu_prepare::before_exit(image, system_table, limit) };
            LIMIT.store(limit, Relaxed);
        }
        Err(why) => say(format_args!(
            "\\gpu\\step.txt: {why}: step limit 0, the GPU stays untouched"
        )),
    }
}

/// How many of the GPU's steps `\gpu\step.txt` permits in this boot.
#[cfg(feature = "orin-rates")]
pub(crate) fn permitted_steps() -> u32 {
    LIMIT.load(Relaxed)
}

/// Do the permitted steps. Call once, with the fan and the timer running.
/// Returns, unless something wrote where it should not or a step failed after
/// it had changed the GPU: then the board is switched off. After steps
/// 5 to 10 it does not return either: closed programs run on the GPU until
/// somebody cuts the power, and the board does nothing but cool and say so.
pub fn run() {
    let limit = LIMIT.swap(0, Relaxed);
    if limit == 0 {
        return;
    }
    #[cfg(feature = "orin-rates")]
    if !crate::rates::may_work() {
        say(format_args!(
            "Not started, the GPU stays untouched: a stage fell back or stopped in this boot"
        ));
        return;
    }
    // A stage that asked for two of the GPU's units ends the steps early, or
    // does not let the GPU start at all.
    #[cfg(feature = "orin-rates")]
    let limit = crate::rates::gpu_steps(limit);
    #[cfg(feature = "orin-rates")]
    if limit == 0 {
        return;
    }
    let start = counter();
    let work = loop {
        // Looks at the temperature first.
        match work_gate::begin() {
            Ok(work) => break work,
            Err(why) if counter().wrapping_sub(start) >= PATIENCE_SECONDS * frequency() => {
                say(format_args!(
                    "Not started, the GPU stays untouched: no work is accepted, {why}"
                ));
                return;
            }
            Err(_) => idle(),
        }
        tick::heartbeat_if_due();
    };
    #[cfg(feature = "cooling-test")]
    crate::gpu_test::try_partial_window(LIKE);
    #[cfg(feature = "cooling-test")]
    crate::gpu_test::stack_begins();
    let mut board = Orin {
        work,
        region: gpu_prepare::take_region(),
        high: gpu_prepare::take_high(),
        window: gpu_kernels::take_window(),
        #[cfg(feature = "llm")]
        model: gpu_answer::take(limit >= tegra234::ANSWER_STEP),
    };
    #[cfg(feature = "cooling-test")]
    crate::gpu_test::show_memory(
        board.region.as_ref(),
        board.high.as_ref(),
        board.window.as_ref(),
        limit,
    );
    let end = tegra234::run(&mut board, limit);
    // A stage that changed a rate ends here, whatever follows: the rates
    // before are asked for. Steps that failed are a wrong result to it: a
    // wrong token, a product or a logit with other bits, a launch without an
    // end.
    #[cfg(feature = "orin-rates")]
    crate::rates::after_gpu_steps(
        matches!(end, End::SwitchOff(_)).then_some("the GPU's steps did not end well"),
    );
    #[cfg(feature = "cooling-test")]
    crate::gpu_test::stack_ends();
    match end {
        End::RunOn => {}
        End::SwitchOff(why) => cooling::power_off(why),
        End::CutThePower => loop {
            if let Err(why) = ask_for_power_cut(&mut board) {
                cooling::power_off(why);
            }
        },
    }
}

/// Sleep until the next interrupt, a millisecond at most.
fn idle() {
    // SAFETY: the timer ticks, and waiting has no other effect.
    unsafe { core::arch::asm!("wfi", options(nomem, nostack, preserves_flags)) };
}

struct Orin {
    work: Work<'static>,
    region: Option<Region>,
    high: Option<High>,
    window: Option<Window>,
    #[cfg(feature = "llm")]
    model: Option<&'static mut gpu_answer::Answering>,
}

/// A device page in use, to map the window like it.
const LIKE: u64 = platform::UART_BASE as u64;

impl Board for Orin {
    type Registers = hardware::Gpu;
    #[cfg(feature = "cooling-test")]
    const WATCH_SECONDS: u64 = crate::gpu_test::WATCH_SECONDS;
    #[cfg(not(feature = "cooling-test"))]
    const WATCH_SECONDS: u64 = smallaios_arch_nvidia::tegra234::steps::WATCH_SECONDS;

    #[cfg(not(feature = "cooling-test"))]
    fn most_rows(&self) -> u32 {
        matrix::MOST_ROWS
    }
    #[cfg(feature = "cooling-test")]
    fn most_rows(&self) -> u32 {
        crate::gpu_test_launch::most_rows(self.matrix_case())
    }

    #[cfg(not(feature = "cooling-test"))]
    fn matrix_seconds(&self) -> u64 {
        matrix::MINUTE_SECONDS
    }
    #[cfg(feature = "cooling-test")]
    fn matrix_seconds(&self) -> u64 {
        crate::gpu_test_launch::MATRIX_SECONDS
    }

    fn device_tree(&self) -> Option<Fdt<'_>> {
        cooling::device_tree()
    }

    fn ask(&mut self, request: Request) -> Result<[u32; 2], Error> {
        heat::ask_for_gpu(request)
    }

    fn boundary(&mut self) -> Result<(), Reason> {
        // Runs the temperature monitor.
        let result = self.work.boundary();
        tick::heartbeat_if_due();
        result
    }

    fn may_begin(&mut self) -> Result<(), Reason> {
        work_gate::begin().map(drop)
    }

    #[cfg(feature = "orin-rates")]
    fn reads_units(&self) -> bool {
        crate::rates::reads_units()
    }

    #[cfg(feature = "orin-rates")]
    fn units_in_force(&mut self, tpcs_off: Option<u32>, fbps_off: Option<u32>) {
        crate::rates::units_shown(tpcs_off, fbps_off);
    }

    #[cfg(feature = "orin-rates")]
    fn minute(&mut self, begins: bool) {
        crate::rates::minute(begins);
    }

    #[cfg(feature = "orin-rates")]
    fn raise_with(launch: &mut dyn FnMut() -> Result<(), &'static str>) {
        crate::rates::raise_with(launch);
    }

    fn changes_now(&mut self) {
        CHANGED.store(true, Relaxed);
    }

    fn look_at_window(&mut self) -> Result<bool, &'static str> {
        // SAFETY: the kernel runs on UEFI's tables, mapped one to one.
        unsafe { gpu_window::is_mapped(hardware::window(), LIKE) }
    }

    fn map_window(&mut self, _: &Powered) -> Result<hardware::Gpu, &'static str> {
        // SAFETY: as above. Step 1 found the GPU's node at this address, the
        // GPU has power, and the serial port is in use.
        let written = unsafe { gpu_window::map(hardware::window(), LIKE)? };
        say(format_args!(
            "window: {}",
            if written {
                "8 entries added"
            } else {
                "was mapped already"
            }
        ));
        #[cfg(feature = "cooling-test")]
        crate::gpu_test::damage_guard(self.region.as_ref());
        Ok(hardware::Gpu::new())
    }

    fn memory(&self, index: usize) -> Option<Memory> {
        let region = self.region.iter().map(|region| {
            let (start, end) = region.span();
            let name = "the GPU's memory and its guards";
            Memory { name, start, end }
        });
        // By UEFI's types. The heap and the page tables are in what was free
        // or served the firmware's drivers; the kernel and a model are the
        // loader's, and so are the GPU's firmware files and its memory, which
        // UEFI may list as one with its neighbours. The kernel uses nothing
        // else.
        let map = boot_uefi::final_memory_map().filter_map(|(kind, start, pages)| {
            let name = match kind {
                1 => "kernel code",
                2 => "kernel data, model or firmware files",
                3 | 4 => "UEFI's, with our stack and page tables",
                7 => "free memory with the heap",
                _ => return None,
            };
            let end = start.saturating_add(pages.saturating_mul(4096));
            Some(Memory { name, start, end })
        });
        let high = self.high.iter().map(|high| {
            let (start, end) = high.span();
            let name = "the GPU's high memory and its guards";
            Memory { name, start, end }
        });
        let window = self.window.iter().map(|window| {
            let (start, end) = window.span();
            let name = "the weights' high memory and its guards";
            Memory { name, start, end }
        });
        region.chain(high).chain(window).chain(map).nth(index)
    }

    fn region(&mut self) -> Option<&mut Region> {
        self.region.as_mut()
    }

    fn choice(&self) -> Choice {
        gpu_prepare::choice()
    }

    fn high(&mut self) -> Option<&mut High> {
        self.high.as_mut()
    }

    fn matrix_case(&self) -> matrix::Case {
        gpu_kernels::matrix_case()
    }

    fn window(&mut self) -> Option<&mut Window> {
        self.window.as_mut()
    }

    #[cfg(feature = "llm")]
    fn model_bytes(&self) -> Option<usize> {
        self.model.as_ref().map(|model| model.bytes())
    }

    #[cfg(feature = "llm")]
    fn model(&mut self) -> Option<&'static mut dyn Model> {
        Some(self.model.take()?)
    }

    /// This kernel has no language model.
    #[cfg(not(feature = "llm"))]
    fn model_bytes(&self) -> Option<usize> {
        None
    }

    #[cfg(not(feature = "llm"))]
    fn model(&mut self) -> Option<&'static mut dyn Model> {
        None
    }

    fn clean_and_invalidate(&mut self, memory: Ours) {
        // SAFETY: only `Region`, `High` and `Window` make an `Ours`, of memory that
        // UEFI gave us for the GPU and that the kernel reads itself: so it is mapped.
        unsafe { cache::clean_and_invalidate(memory.start(), memory.length()) };
    }

    fn firmware(&self, name: &str) -> Option<&'static [u8]> {
        gpu_prepare::firmware(name)
    }

    fn kernels(&self) -> Option<Image<'static>> {
        gpu_kernels::kernels()
    }

    fn now(&mut self) -> u64 {
        counter()
    }

    fn frequency(&self) -> u64 {
        frequency()
    }

    fn idle(&mut self) {
        idle();
    }

    fn say(&mut self, line: fmt::Arguments<'_>) {
        say(line);
    }

    fn say_next(&mut self, line: fmt::Arguments<'_>) {
        say_next(line);
    }

    fn flush(&mut self) {
        uart::flush();
    }
}

/// The real registers.
#[cfg(not(feature = "cooling-test"))]
pub(crate) mod orin {
    use smallaios_arch_nvidia::tegra234::{access::Registers, firmware, regs};

    pub use smallaios_arch_nvidia::tegra234::region::WINDOW_ASK;

    pub fn window() -> u64 {
        regs::WINDOW_BASE
    }

    pub const FIRMWARE_LIST: &str = firmware::LIST;

    /// Nothing of the GPU's memory lies at or above this address.
    pub const fn region_below() -> u64 {
        regs::REGION_BELOW
    }

    /// Made only by `map_window`, after the MMU agreed.
    pub struct Gpu(());

    impl Gpu {
        pub(super) fn new() -> Self {
            Self(())
        }
    }

    /// Finish the access, so that one that stops the chip does so before the
    /// next line on serial.
    fn finish() {
        // SAFETY: a barrier has no other effect.
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
    }

    impl Registers for Gpu {
        fn read(&mut self, offset: u32) -> u32 {
            let address = regs::WINDOW_BASE + u64::from(offset);
            // SAFETY: a listed register inside the mapped window of a powered
            // GPU: `Window` in `smallaios_arch_nvidia` sees to that.
            let value = unsafe { core::ptr::read_volatile(address as *const u32) };
            finish();
            value
        }
        fn write(&mut self, offset: u32, value: u32) {
            let address = regs::WINDOW_BASE + u64::from(offset);
            // SAFETY: as above, and listed for writing.
            unsafe { core::ptr::write_volatile(address as *mut u32, value) };
            finish();
        }
    }
}
