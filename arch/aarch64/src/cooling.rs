// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Keeps the Orin cooled, or switches it off (OpenSpec
//! `orin-thermal-fan-v1`, task groups 2 and 3).
//!
//! UEFI stops the fan when the kernel takes over. From then on:
//!
//! | Situation | What happens |
//! |---|---|
//! | Still inside UEFI | UEFI runs the fan; touch nothing, accept no work |
//! | Fan runs at full speed | carry on |
//! | Fan does not start | retry for 60 s, then switch off |
//! | No exception handlers, or no timer | no work, switch off after 60 s |
//! | Fan does not turn | work stops, see [`crate::heat`] |
//! | Fatal error, fan runs | full speed once more, sleep |
//! | Fatal error, fan does not run | switch off after 10 s |
//! | Fatal error after a GPU step changed the GPU | switch off at once |
//!
//! Waiting uses the hardware counter, because the timer interrupt may not
//! be running. Nothing here helps if the kernel hangs: that needs a
//! hardware watchdog.
//!
//! Once the timer ticks, [`crate::heat`] watches the temperature and opens
//! the gate for work.
//!
//! All of it applies only if the device tree says `nvidia,tegra234`.

#![cfg(all(feature = "uefi", target_os = "uefi"))]

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use smallaios_kernel::fdt::Fdt;
use smallaios_kernel::tegra234::bpmp::Client;
use smallaios_kernel::tegra234::fan::{self, Pwm, StartError};
use smallaios_kernel::work_gate::{self, Reason};

use crate::boot_uefi::{boot_services_exited, dtb_blob, DTB_PTR};
use crate::{heat, interrupts, uart};

#[cfg(feature = "cooling-test")]
pub(crate) use crate::cooling_test as hardware;
#[cfg(not(feature = "cooling-test"))]
pub(crate) use orin as hardware;

/// Seconds to keep trying before a board that cannot be cooled goes off.
const COUNTDOWN_SECONDS: u64 = 60;
/// Seconds to read a fatal error before the board goes off.
const FATAL_SECONDS: u64 = 10;
/// Longest time to write an audit record before switching off. The limit
/// is 1 s; half of it keeps a power-off from the timer interrupt within 31 s
/// of the last look at the temperature.
const AUDIT_MS: u64 = 500;
/// Time for the console processor to send the last words.
const LAST_WORDS_MS: u64 = 200;
/// What else a power-off may take: a stalled console gets 50 ms, once.
const SLACK_MS: u64 = 200;
const _: () = assert!(
    smallaios_kernel::thermal::MONITOR_SECONDS * 1000 + AUDIT_MS + LAST_WORDS_MS + SLACK_MS
        < 31_000
);
/// Limit for one request to the power controller, channel reset included.
/// The longest one measured on the board took 0.27 ms.
const BPMP_LIMIT_MS: u64 = 100;

/// Whether cooling this board is our job: a Tegra234 without UEFI.
static IN_CHARGE: AtomicBool = AtomicBool::new(false);
/// Whether the fan's register took our setting with its clock running.
/// Only then may anything touch that register.
static FAN_READY: AtomicBool = AtomicBool::new(false);
/// The register value for full speed. Valid once [`FAN_READY`] is set.
static FULL_SPEED: AtomicU32 = AtomicU32::new(0);
/// Counter value when UEFI ended.
static LEFT_UEFI: AtomicU64 = AtomicU64::new(0);
/// Whether firmware calls use `hvc` instead of `smc`.
static PSCI_HVC: AtomicBool = AtomicBool::new(false);

/// Note that UEFI is gone, and with it whoever cooled the board.
///
/// # Safety
/// `dtb` must be null or the device tree UEFI published.
pub unsafe fn take_charge(dtb: *const c_void) {
    LEFT_UEFI.store(counter(), Relaxed);
    let Some(fdt) = unsafe { dtb_blob(dtb) }.and_then(Fdt::new) else {
        return;
    };
    if !fdt
        .root()
        .is_some_and(|root| root.is_compatible("nvidia,tegra234"))
    {
        return;
    }
    let method = fdt
        .by_path("/psci")
        .and_then(|psci| psci.property("method"));
    PSCI_HVC.store(method == Some(b"hvc\0"), Relaxed);
    IN_CHARGE.store(true, Relaxed);
    work_gate::refuse(Reason::NotCooled);
}

/// Start the fan. Returns only if the board is cooled, or if that is not
/// our job. `vectors` says whether a fault would be caught.
pub fn start(vectors: bool) {
    if !boot_services_exited() {
        work_gate::refuse(Reason::FirmwareInCharge);
        uart::puts("[fan]  Left to UEFI, which is still running. No work is accepted\n");
        return;
    }
    if !IN_CHARGE.load(Relaxed) {
        return;
    }
    #[cfg(feature = "cooling-test")]
    crate::cooling_test::point("before-fan");
    #[cfg(feature = "fan-silent-test")]
    uart::puts("[test] BOARD TEST BUILD: pretending that the BPMP is silent\n");
    if !vectors {
        // Without them a wrong register access would hang the board.
        count_down("no exception handlers", || false);
        return;
    }
    if !try_start(true) {
        count_down("the fan did not start", || try_start(false));
    }
    #[cfg(feature = "cooling-test")]
    crate::cooling_test::point("after-fan");
    #[cfg(feature = "fan-board-test")]
    orin::board_test();
}

/// Go on only with a running timer: without it nothing would notice a stuck
/// operator. Then watch the temperature. Returns whether the timer runs.
pub fn after_timer(running: bool) -> bool {
    if !IN_CHARGE.load(Relaxed) {
        return running;
    }
    #[cfg(feature = "cooling-test")]
    let running = running && !crate::cooling_test::has("no-timer");
    if !running {
        count_down("the periodic timer did not start", || false);
    }
    if let Err(why) = heat::begin() {
        count_down(why, || heat::begin().is_ok());
    }
    // The first reading opens the gate, if the board is cool.
    heat::poll();
    heat::check_rotation();
    running
}

/// One attempt. Prints what went wrong only if `verbose`.
fn try_start(verbose: bool) -> bool {
    let (channel, mut pwm) = match hardware::open(verbose) {
        Ok(found) => found,
        Err(reason) => {
            if verbose {
                uart::puts("[fan]  Not started: ");
                uart::puts(reason);
                uart::puts("\n");
            }
            return false;
        }
    };
    let started = match fan::start(&mut Client::new(channel, bpmp_limit()), &mut pwm) {
        Ok(started) => started,
        Err(error) => {
            if verbose {
                show_start_error(error);
            }
            return false;
        }
    };
    FULL_SPEED.store(fan::control(fan::FULL, started.divider), Relaxed);
    FAN_READY.store(true, Relaxed);
    uart::puts("[fan]  Full speed: clock ");
    uart::put_dec(started.clock_hz);
    uart::puts(" Hz, duty 100 %, ");
    uart::put_dec(milliseconds_since(LEFT_UEFI.load(Relaxed)));
    uart::puts(" ms after leaving UEFI\n");
    true
}

fn show_start_error(error: StartError) {
    uart::puts("[fan]  Not started: ");
    match error {
        StartError::Bpmp(what, error) => {
            uart::puts("BPMP, ");
            uart::puts(what);
            uart::puts(": ");
            uart::puts(error.name());
            if let smallaios_kernel::tegra234::bpmp::Error::Refused(code) = error {
                uart::puts(if code < 0 { " -" } else { " " });
                uart::put_dec(code.unsigned_abs() as u64);
            }
        }
        StartError::Rate(rate) => {
            uart::puts("its clock runs at ");
            uart::put_dec(rate);
            uart::puts(" Hz");
        }
        StartError::ReadBack(value) => {
            uart::puts("its register reads back 0x");
            uart::put_hex(value as u64);
        }
    }
    uart::puts("\n");
}

// ─── Switching off ───────────────────────────────────────────────────────────

/// Count down, then switch off. `retry` runs about once a second; if it
/// succeeds, the countdown ends and this returns.
fn count_down(why: &str, mut retry: impl FnMut() -> bool) {
    #[cfg(feature = "cooling-test")]
    let seconds = if hardware::has("fast") {
        5
    } else {
        COUNTDOWN_SECONDS
    };
    #[cfg(not(feature = "cooling-test"))]
    let seconds = COUNTDOWN_SECONDS;

    uart::puts("[power] ");
    uart::puts(why);
    uart::puts(". No work is accepted\n");
    let start = counter();
    for passed in 0..seconds {
        let left = seconds - passed;
        if left.is_multiple_of(10) || left <= 5 {
            uart::puts("[power] The board switches off in ");
            uart::put_dec(left);
            uart::puts(" s\n");
        }
        if retry() {
            uart::puts("[power] Countdown cancelled\n");
            return;
        }
        // Against the start, so that slow retries do not add up.
        while counter().wrapping_sub(start) < (passed + 1) * frequency() {
            core::hint::spin_loop();
        }
    }
    power_off(why)
}

/// The one way this kernel switches the board off by its own decision.
pub fn power_off(why: &str) -> ! {
    ask_for_power_off(why);
    // Still here. Keep it cool as well as we can, and keep saying so.
    #[cfg(feature = "boot-screen")]
    crate::live_panel::stopped(FAN_READY.load(Relaxed));
    loop {
        wait_seconds(10);
        uart::puts("[power] STILL ON: ");
        uart::puts(why);
        uart::puts(". Switch the board off by hand\n");
        if boot_services_exited() && !FAN_READY.load(Relaxed) && interrupts::current_el() == 1 {
            try_start(false);
        }
        if FAN_READY.load(Relaxed) {
            heat::look();
        }
    }
}

/// Everything up to the firmware call. Returns only if that failed. Also
/// used from the timer interrupt: memory, the fan and the console only.
pub fn ask_for_power_off(why: &str) {
    work_gate::refuse(Reason::PoweringOff);
    full_speed_if_ready();
    uart::puts("[power] Switching off: ");
    uart::puts(why);
    uart::puts("\n");
    if !write_audit_record() {
        uart::puts("[power] No audit record written in time\n");
    }
    uart::puts(">> [power] PSCI SYSTEM_OFF\n");
    uart::flush();
    // The console processor still has to send what it took.
    wait(LAST_WORDS_MS * (frequency() / 1000));
    let answer = system_off();
    uart::puts("[power] FAILED: the firmware returned 0x");
    uart::put_hex(answer as u64);
    uart::puts("\n");
}

/// Give an audit record at most [`AUDIT_MS`]. Returns whether there is
/// nothing left to write.
///
/// This kernel has no audit log on the Orin yet. Whatever adds one puts a
/// step here that does a little work and says whether it is done.
fn write_audit_record() -> bool {
    #[cfg(feature = "cooling-test")]
    let step = || !hardware::has("audit-stuck");
    #[cfg(not(feature = "cooling-test"))]
    let step = || true;
    let start = counter();
    while !step() {
        if counter().wrapping_sub(start) >= AUDIT_MS * (frequency() / 1000) {
            return false;
        }
        core::hint::spin_loop();
    }
    true
}

fn system_off() -> i64 {
    #[cfg(feature = "cooling-test")]
    {
        uart::puts("[test] the monitor ran ");
        uart::put_dec(heat::away_ms());
        uart::puts(" ms ago\n");
        if hardware::has("off-returns") {
            return -1;
        }
    }
    interrupts::psci_system_off(PSCI_HVC.load(Relaxed))
}

/// Returns whether the fan was told.
fn full_speed_if_ready() -> bool {
    let ready = FAN_READY.load(Relaxed);
    #[cfg(feature = "cooling-test")]
    let ready = ready && !hardware::has("fan-lost");
    if ready {
        hardware::Fan.write(FULL_SPEED.load(Relaxed));
    }
    ready
}

// ─── Fatal errors ────────────────────────────────────────────────────────────

/// How often [`end_fatal`] was entered.
static FATAL_DEPTH: AtomicU32 = AtomicU32::new(0);
/// Set once the fan got its last order.
static FAN_TOLD: AtomicBool = AtomicBool::new(false);

/// The end of every fatal error, after its report is on the console: leave
/// the board cooled, or off.
///
/// If something here fails too, the handlers come back in, and each time
/// less is attempted.
pub fn end_fatal() -> ! {
    interrupts::irq_mask();
    crate::tick::stop();
    if !IN_CHARGE.load(Relaxed) {
        #[cfg(feature = "orin-net")]
        crate::orin_net::cut_off();
        #[cfg(feature = "boot-screen")]
        crate::live_panel::stopped(false);
        crate::halt_loop();
    }
    // Plain load and store: one core, interrupts masked.
    let depth = FATAL_DEPTH.load(Relaxed);
    FATAL_DEPTH.store(depth.saturating_add(1), Relaxed);
    match depth {
        // Should this fail as well, the next round tries only the last call.
        #[cfg(feature = "orin-gpu")]
        0 if crate::gpu::is_changed() => {
            uart::puts("\n");
            ask_for_power_off("a fatal error after the GPU was changed");
            uart::puts("[power] STILL ON. Switch the board off by hand\n");
        }
        0 => {
            work_gate::refuse(Reason::PoweringOff);
            let fan_runs = full_speed_if_ready();
            FAN_TOLD.store(fan_runs, Relaxed);
            if fan_runs {
                // It may never return (see there), so the fan comes first.
                // Without a fan the power-off does, which also ends what the
                // chip does to memory.
                #[cfg(feature = "orin-net")]
                crate::orin_net::cut_off();
                uart::puts("\n[fan]  Full speed, and nothing else runs. Switch off by hand\n");
                #[cfg(feature = "boot-screen")]
                crate::live_panel::stopped(true);
            } else {
                #[cfg(feature = "cooling-test")]
                crate::cooling_test::point("in-fatal");
                uart::puts("\n[power] The fan does not run. The board switches off in ");
                uart::put_dec(FATAL_SECONDS);
                uart::puts(" s\n");
                wait_seconds(FATAL_SECONDS);
                ask_for_power_off("fatal error without a fan");
            }
        }
        // Even the last steps failed. No more words.
        1 if !FAN_TOLD.load(Relaxed) => {
            system_off();
        }
        _ => {}
    }
    // Only if the first round did not get there, or the board is still on.
    #[cfg(feature = "orin-net")]
    crate::orin_net::cut_off();
    crate::halt_loop()
}

// ─── Time ────────────────────────────────────────────────────────────────────

pub fn counter() -> u64 {
    interrupts::vcounter()
}

/// Counts per second. If the firmware left the register empty, the Orin's
/// real value: a wrong wait is better than an endless one.
pub fn frequency() -> u64 {
    const ORIN_HZ: u64 = 31_250_000;
    match smallaios_kernel::sched::timer::read_cntfrq() {
        f if f >= 1_000_000 => f,
        _ => ORIN_HZ,
    }
}

pub fn wait(counts: u64) {
    let start = counter();
    while counter().wrapping_sub(start) < counts {
        core::hint::spin_loop();
    }
}

/// [`BPMP_LIMIT_MS`] in counts.
pub fn bpmp_limit() -> u64 {
    frequency() / 1000 * BPMP_LIMIT_MS
}

fn wait_seconds(seconds: u64) {
    wait(seconds * frequency());
}

fn milliseconds_since(start: u64) -> u64 {
    counter().wrapping_sub(start) / (frequency() / 1000)
}

/// The device tree, for whoever opens the hardware.
pub(crate) fn device_tree() -> Option<Fdt<'static>> {
    // SAFETY: written once by `efi_main`, before anything calls this, with
    // the device tree UEFI published.
    unsafe { dtb_blob(DTB_PTR) }.and_then(Fdt::new)
}

/// The real registers.
#[cfg(not(feature = "cooling-test"))]
pub mod orin {
    use super::*;
    use crate::mmio::check_device_page;
    use smallaios_kernel::tegra234 as soc;
    use smallaios_kernel::tegra234::bpmp::{Channel, Page};

    /// Measured on a Jetson Orin NX on 2026-12-27, and in its device tree.
    const BPMP_SEND: u64 = 0x4007_0000;
    const BPMP_RECEIVE: u64 = 0x4007_1000;
    const HSP: u64 = 0x03C0_0000;
    const HSP_SIZE: usize = 0xA_0000;
    const PWM3: u64 = 0x032A_0000;
    /// From its device tree.
    const TACH0: u64 = 0x039C_0000;

    /// Check every address, then hand out the registers.
    ///
    /// Each first access has its own `>>` line: a firewall error stops the
    /// chip without a word, and the last line then names the culprit.
    pub fn open(verbose: bool) -> Result<(Registers, Fan), &'static str> {
        let fdt = device_tree().ok_or("no device tree")?;
        let bpmp = fdt
            .by_compatible("nvidia,tegra234-bpmp")
            .ok_or("no BPMP in the device tree")?;
        let address = |phandle: Option<u32>| Some(fdt.by_phandle(phandle?)?.address(0)?.0);
        if address(bpmp.cell("shmem", 0)) != Some(BPMP_SEND)
            || address(bpmp.cell("shmem", 1)) != Some(BPMP_RECEIVE)
        {
            return Err("the BPMP's shared memory is somewhere else");
        }
        let fan = fdt
            .by_compatible("pwm-fan")
            .ok_or("no fan in the device tree")?;
        if address(fan.cell("pwms", 0)) != Some(PWM3) {
            return Err("the fan is not on PWM3");
        }

        page("BPMP memory, we send", BPMP_SEND, verbose)?;
        page("BPMP memory, we receive", BPMP_RECEIVE, verbose)?;
        page("fan PWM", PWM3, verbose)?;
        let dimensions = HSP + soc::HSP_DIMENSIONING as u64;
        page("doorbell block", dimensions, verbose)?;
        announce("doorbell block, read", verbose);
        let offset = soc::hsp_doorbell_offset(get(dimensions), soc::HSP_DOORBELL_BPMP, HSP_SIZE)
            .ok_or("no BPMP doorbell in this block")?;
        let doorbell = HSP + offset as u64;
        page("BPMP doorbell", doorbell, verbose)?;
        announce("BPMP doorbell, read", verbose);
        if get(doorbell + soc::HSP_DOORBELL_ENABLE as u64) & soc::HSP_ENABLE_CPU == 0 {
            return Err("the CPU may not ring the BPMP");
        }
        announce("BPMP channel, first use", verbose);
        Ok((Registers { doorbell }, Fan))
    }

    fn page(name: &str, address: u64, verbose: bool) -> Result<(), &'static str> {
        let result = check_device_page(address);
        if verbose {
            uart::puts("[fan]  ");
            uart::puts(name);
            uart::puts(" 0x");
            uart::put_hex(address);
            uart::puts(": ");
            uart::puts(result.err().unwrap_or("ok"));
            uart::puts("\n");
        }
        result.map_err(|_| "a page it needs is not usable")
    }

    fn announce(what: &str, verbose: bool) {
        if verbose {
            uart::puts(">> [fan]  ");
            uart::puts(what);
            uart::puts("\n");
            uart::flush();
        }
    }

    fn get(address: u64) -> u32 {
        // SAFETY: only called with register addresses `open` has checked.
        unsafe { core::ptr::read_volatile(address as *const u32) }
    }

    fn set(address: u64, value: u32) {
        // SAFETY: as for `get`.
        unsafe { core::ptr::write_volatile(address as *mut u32, value) }
    }

    /// Channel 0 to the BPMP. Exists only after [`open`]'s checks.
    pub struct Registers {
        doorbell: u64,
    }
    pub type Bpmp = Registers;

    /// Test builds only: whether to pretend that the BPMP is silent.
    #[cfg(feature = "heat-silent-test")]
    pub static SILENT: AtomicBool = AtomicBool::new(false);

    /// Looks like a BPMP that never moves; touches nothing.
    fn silent() -> bool {
        #[cfg(feature = "heat-silent-test")]
        if SILENT.load(Relaxed) {
            return true;
        }
        cfg!(feature = "fan-silent-test")
    }

    impl Channel for Registers {
        fn read(&mut self, page: Page, offset: usize) -> u32 {
            if silent() {
                return 0;
            }
            get(address(page, offset))
        }
        fn write(&mut self, page: Page, offset: usize, value: u32) {
            if !silent() {
                set(address(page, offset), value);
            }
        }
        fn barrier(&mut self) {
            // SAFETY: a barrier has no other effect.
            unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
        }
        fn ring(&mut self) {
            if !silent() {
                set(self.doorbell, 1);
            }
        }
        fn now(&mut self) -> u64 {
            counter()
        }
    }

    fn address(page: Page, offset: usize) -> u64 {
        offset as u64
            + match page {
                Page::Send => BPMP_SEND,
                Page::Receive => BPMP_RECEIVE,
            }
    }

    /// The fan's control register. Use it only with its clock on:
    /// [`fan::start`] sees to that, and later [`FAN_READY`] proves it.
    pub struct Fan;

    impl Pwm for Fan {
        fn read(&mut self) -> u32 {
            get(PWM3)
        }
        fn write(&mut self, value: u32) {
            if !FAN_READY.load(Relaxed) {
                announce("fan PWM, first use", true);
            }
            set(PWM3, value);
        }
    }

    /// Find the block that measures the fan's speed, and map it: UEFI does
    /// not. Its registers are not touched yet, because its clock may be off.
    pub fn open_tach() -> Result<Tach, &'static str> {
        let fdt = device_tree().ok_or("no device tree")?;
        let node = fdt
            .by_compatible("nvidia,pwm-tegra234-tachometer")
            .ok_or("no speed signal in the device tree")?;
        if node.address(0).map(|(address, _)| address) != Some(TACH0)
            || node.cell("clocks", 1) != Some(soc::CLK_TACH0)
            || node.cell("resets", 1) != Some(soc::RESET_TACH0)
        {
            return Err("the speed signal is somewhere else");
        }
        announce("speed signal, adding its page to the page table", true);
        // SAFETY: device registers according to the device tree. The fan's
        // page is in use, and these are UEFI's tables, mapped one to one.
        let tables = unsafe { crate::one_page::map_like(TACH0, PWM3)? };
        uart::puts("[fan]  mapped, new tables: ");
        uart::put_dec(tables as u64);
        uart::puts("\n");
        Ok(Tach { used: false })
    }

    /// The speed signal's result register, for [`soc::tach::start`], which
    /// turns its clock on first.
    pub struct Tach {
        used: bool,
    }

    impl soc::tach::Tach for Tach {
        fn read(&mut self) -> u32 {
            if !self.used {
                self.used = true;
                announce("speed signal, first use", true);
            }
            get(TACH0)
        }
        fn write(&mut self, value: u32) {
            set(TACH0, value);
        }
    }

    /// Measure the BPMP, then run the fan at 100, 50 and 100 % so that
    /// someone can see that more duty means faster.
    #[cfg(feature = "fan-board-test")]
    pub fn board_test() {
        const PINGS: u32 = 1000;
        uart::puts("[test] BOARD TEST BUILD\n");
        let Ok((channel, mut pwm)) = open(false) else {
            uart::puts("[test] FAIL: could not open the channel\n");
            return;
        };
        let mut bpmp = Client::new(channel, bpmp_limit());
        let (mut longest, mut total, mut failed) = (0, 0, 0u64);
        for challenge in 0..PINGS {
            let start = counter();
            if bpmp.ping(challenge).is_err() {
                failed += 1;
            }
            let took = counter().wrapping_sub(start);
            // The first one includes the channel reset.
            if challenge == 0 {
                uart::puts("[test] first ping with channel reset, ns: ");
                uart::put_dec(nanoseconds(took));
                uart::puts("\n");
            } else {
                longest = longest.max(took);
                total += took;
            }
        }
        uart::puts("[test] pings=");
        uart::put_dec(PINGS as u64);
        uart::puts(" failed=");
        uart::put_dec(failed);
        uart::puts(" average_ns=");
        uart::put_dec(nanoseconds(total / (PINGS as u64 - 1)));
        uart::puts(" longest_ns=");
        uart::put_dec(nanoseconds(longest));
        uart::puts("\n");

        let full = FULL_SPEED.load(Relaxed);
        for (percent, value) in [
            (100, full),
            (50, full & 0xFFFF | 1 << 31 | 128 << 16),
            (100, full),
        ] {
            pwm.write(value);
            uart::puts("[test] FAN AT ");
            uart::put_dec(percent);
            uart::puts(" % for 10 s, register 0x");
            uart::put_hex(pwm.read() as u64);
            uart::puts("\n");
            wait_seconds(10);
        }
    }

    #[cfg(feature = "fan-board-test")]
    fn nanoseconds(counts: u64) -> u64 {
        (counts as u128 * 1_000_000_000 / frequency() as u128) as u64
    }
}
