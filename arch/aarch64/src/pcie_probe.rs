// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Bring-up probe for the PCIe port and the network chip of the Orin NX
//! (OpenSpec `orin-ethernet-rtl8168-v1`, design D1). Only in `pcie-probe`
//! builds.
//!
//! It answers one question: is the port alive after leaving UEFI? It writes
//! to no register of the port, the chip or the SMMU, and nothing in this file
//! could. The kernel around it is the normal one: it starts the fan and the
//! timer, and the probe lets both run between its steps.
//!
//! What has to hold before a register is read, in this order:
//! 1. The device tree says `nvidia,tegra234`, and describes the port with the
//!    numbers in this kernel.
//! 2. UEFI lists the chip. So it started the port. After leaving UEFI, the
//!    power controller says as well that the port has power and a clock.
//! 3. The MMU maps the page at its own address as device memory.
//! 4. A `>>` line names the block, and has left the console. Another one
//!    follows before each further group of reads in it.
//!
//! Then each read is a marked one (`marked_read.rs`, which also says what
//! that cannot catch). The first read without an answer is the last one.

#![cfg(all(feature = "pcie-probe", target_os = "uefi"))]

use core::arch::asm;
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use smallaios_kernel::fdt::Fdt;
use smallaios_kernel::tegra234::bpmp::Request;
use smallaios_kernel::tegra234::pcie::{
    self, Ecam, Function, PortPower, Problem, ReadError, Region, Space,
};

use crate::boot_uefi::dtb_blob;
use crate::marked_read::{self, NoAnswer, Width};
use crate::mmio::check_device_page;
use crate::uefi::{SystemTable, ALLOCATE_ANY_PAGES, EFI_LOADER_DATA};
use crate::{cooling, heat, pcie_firmware, tick, uart};

/// Where things are. Another one exists for QEMU, in `pcie_test.rs`.
pub(crate) struct Machine {
    pub segment: u32,
    pub control: u64,
    pub ecam: u64,
    pub smmu: u64,
    pub window: pcie::Window,
    pub model: pcie::Model,
    /// The port, as UEFI numbers it.
    pub port: Function,
}

#[cfg(not(feature = "pcie-probe-test"))]
pub(crate) const MACHINE: Machine = Machine {
    segment: pcie::SEGMENT,
    control: pcie::CONTROL,
    ecam: pcie::ECAM,
    smmu: pcie::SMMU,
    window: pcie::WINDOW,
    model: pcie::RTL8168,
    port: pcie::PORT,
};
#[cfg(feature = "pcie-probe-test")]
pub(crate) use crate::pcie_test::MACHINE;

/// UEFI lists the chip, and the device tree agrees with this kernel.
static MAY_READ: AtomicBool = AtomicBool::new(false);
/// Where the chip's registers are, once the probe has found everything in
/// order after leaving UEFI. 0 before.
#[cfg(feature = "orin-net")]
static CHIP: AtomicU64 = AtomicU64::new(0);
/// How often a register was read, successfully or not.
static READS: AtomicU32 = AtomicU32::new(0);
/// Where the memory pattern is. 0 if there is none.
static PATTERN: AtomicU64 = AtomicU64::new(0);

/// Why the probe reads nothing more.
pub(crate) enum Stop {
    /// An answer that forbids to go on.
    Unusable(&'static str),
    /// This kernel cannot look there. Says nothing about the port.
    Blind(&'static str),
    NoAnswer(NoAnswer),
}

// ─── The steps ───────────────────────────────────────────────────────────────

/// Steps 1 and 2: ask UEFI, then read what it keeps running.
///
/// # Safety
/// Boot services must be running, the console must be our own, and `dtb`
/// must be null or the device tree UEFI published.
#[inline(never)]
pub unsafe fn before_exit(system_table: *const SystemTable, dtb: *const c_void) {
    line("PROBE BUILD. Before leaving UEFI");
    let Some(fdt) = (unsafe { tegra234_tree(dtb) }) else {
        show_reads();
        return;
    };
    let agrees = tree_agrees(&fdt);
    let listed = unsafe { pcie_firmware::ask(system_table, &MACHINE) };
    unsafe { reserve_pattern(system_table) };
    if !listed {
        line("UEFI lists no chip, so nobody is known to run the port: no register is read");
    } else if !agrees {
        line("the device tree differs: no register is read");
    } else {
        MAY_READ.store(true, Relaxed);
        #[cfg(feature = "pcie-probe-test")]
        crate::pcie_test::before_exit();
        look_for_old_abort();
        if let Err(stop) = read_port_and_chip(true) {
            show_stop(stop);
        }
        // Another block with its own checks. But after a read without an
        // answer there is no other.
        if MAY_READ.load(Relaxed) {
            if let Err(stop) = read_smmu() {
                show_stop(stop);
            }
        }
    }
    show_reads();
}

/// Steps 3 and 4, and the memory pattern.
///
/// # Safety
/// Boot services must be gone, the exception vectors installed, the timer
/// running, and `dtb` must be null or the device tree UEFI published.
#[inline(never)]
pub unsafe fn after_exit(dtb: *const c_void) {
    line("After leaving UEFI");
    if unsafe { tegra234_tree(dtb) }.is_none() {
        show_reads();
        return;
    }
    #[cfg(feature = "memory-watch")]
    crate::memory_watch::kernel_is_up();
    let power = ask_power_controller();
    pump();
    match power {
        PortPower::Off(why) => {
            uart::puts("[pcie] RESULT: the port is OFF after leaving UEFI, ");
            uart::puts(why);
            uart::puts(". Not read\n");
        }
        PortPower::Unknown => {
            line("RESULT: UNKNOWN, the power controller gave no clear answer. Not read");
        }
        PortPower::On if !MAY_READ.load(Relaxed) => {
            line("RESULT: UNKNOWN, power and clock are on, but no register is read, for the reason given before leaving UEFI");
        }
        PortPower::On => {
            #[cfg(feature = "pcie-probe-test")]
            crate::pcie_test::after_exit();
            look_for_old_abort();
            let result = read_all_again();
            #[cfg(feature = "orin-net")]
            if !matches!(result, Ok(None)) {
                CHIP.store(0, Relaxed);
            }
            show_result(result);
        }
    }
    pump();
    check_pattern();
    #[cfg(feature = "memory-watch")]
    crate::memory_watch::probe_is_done();
    show_reads();
    line("done. The kernel goes on as usual");
}

/// Step 4. Returns what is missing for a driver, if anything.
fn read_all_again() -> Result<Option<&'static str>, Stop> {
    let link_is_up = read_control()?;
    let problem = read_port_and_chip(false)?;
    Ok(if link_is_up {
        problem.map(Problem::name)
    } else {
        Some("the control block says that the link is down")
    })
}

/// Only the first of these is way A of design D2.
fn show_result(result: Result<Option<&'static str>, Stop>) {
    match result {
        Ok(None) => line("RESULT: the port answers after leaving UEFI, and the chip is configured"),
        Ok(Some(why)) => {
            uart::puts("[pcie] RESULT: the port answers after leaving UEFI, but NOT configured: ");
            uart::puts(why);
            uart::puts("\n");
        }
        Err(stop) => {
            let is_blind = matches!(stop, Stop::Blind(_));
            show_stop(stop);
            line(if is_blind {
                "RESULT: UNKNOWN, this kernel could not look. Says nothing about the port"
            } else {
                "RESULT: the port is NOT usable after leaving UEFI"
            });
        }
    }
}

/// Where the chip's registers are, if the probe found the port alive and the
/// chip configured after leaving UEFI.
#[cfg(feature = "orin-net")]
pub(crate) fn chip() -> Option<u64> {
    Some(CHIP.load(Relaxed)).filter(|&at| at != 0)
}

/// Let the temperature be looked at and the heartbeat be printed.
pub(crate) fn pump() {
    heat::poll();
    tick::heartbeat_if_due();
}

/// The device tree, if it describes the chip these addresses belong to.
unsafe fn tegra234_tree(dtb: *const c_void) -> Option<Fdt<'static>> {
    let fdt = unsafe { dtb_blob(dtb) }.and_then(Fdt::new).filter(|fdt| {
        fdt.root()
            .is_some_and(|root| root.is_compatible("nvidia,tegra234"))
    });
    if fdt.is_none() {
        line("not a Tegra234, nothing read");
    }
    fdt
}

/// Whether the device tree has the port and the SMMU where this kernel does.
/// Prints each number that differs.
fn tree_agrees(fdt: &Fdt) -> bool {
    let at = |address| fdt.find(|node| node.address(0).is_some_and(|(a, _)| a == address));
    let Some(port) = at(MACHINE.control) else {
        line("device tree: no port at the expected address");
        return false;
    };
    uart::puts("[pcie] device tree: the port is there, ");
    uart::puts(if port.is_enabled() {
        "enabled\n"
    } else {
        "DISABLED\n"
    });
    let cell = |name, index| port.cell(name, index).map(u64::from);
    // Child address (3 cells), parent address (2), size (2). Kind 2 is
    // 32-bit memory that is not prefetchable.
    let range = (0..8).find(|i| cell("ranges", 7 * i).is_some_and(|kind| kind >> 24 & 3 == 2));
    let pair = |first: usize| {
        let start = 7 * range? + first;
        Some(cell("ranges", start)? << 32 | cell("ranges", start + 1)?)
    };
    let mut agrees = true;
    for (what, found, wanted) in [
        (
            "segment",
            cell("linux,pci-domain", 0),
            MACHINE.segment as u64,
        ),
        ("clock", cell("clocks", 1), pcie::CLK_PORT as u64),
        (
            "power domain",
            cell("power-domains", 1),
            pcie::PG_DOMAIN_PORT as u64,
        ),
        (
            "configuration space",
            port.address(pcie::ECAM_REG_INDEX).map(|(a, _)| a),
            MACHINE.ecam,
        ),
        ("window on the bus", pair(1), MACHINE.window.bus),
        ("window of the CPU", pair(3), MACHINE.window.cpu),
        ("window size", pair(5), MACHINE.window.size),
        (
            "SMMU",
            at(MACHINE.smmu)
                .and_then(|node| node.address(0))
                .map(|(a, _)| a),
            MACHINE.smmu,
        ),
    ] {
        if found != Some(wanted) {
            agrees = false;
            uart::puts("[pcie] device tree: ");
            uart::puts(what);
            match found {
                Some(found) => show(" is", found),
                None => uart::puts(" is missing"),
            }
            show(", expected", wanted);
            uart::puts("\n");
        }
    }
    if agrees {
        line("device tree: addresses, clock, power domain and window as expected");
    }
    agrees
}

/// Step 3. The answers say what was last asked for, not what is measured.
fn ask_power_controller() -> PortPower {
    let ask = |what: &str, request| {
        uart::puts(">> [pcie] ask the power controller: ");
        uart::puts(what);
        uart::flush();
        match heat::ask_for_pcie(request) {
            Ok([answer, _]) => {
                show(" ->", answer as u64);
                uart::puts("\n");
                Some(answer)
            }
            Err(error) => {
                uart::puts(" -> NO ANSWER: ");
                uart::puts(error.name());
                uart::puts("\n");
                None
            }
        }
    };
    let power = ask(
        "state of power domain 13 (1 is on)",
        Request::PowerState(pcie::PG_DOMAIN_PORT),
    );
    pump();
    let clock = ask(
        "is clock 172 on (0 is off)",
        Request::ClockIsEnabled(pcie::CLK_PORT),
    );
    pcie::port_power(power, clock)
}

// ─── Registers ───────────────────────────────────────────────────────────────

fn check_page(address: u64) -> Result<(), &'static str> {
    #[cfg(feature = "pcie-probe-test")]
    let address = crate::pcie_test::page(address);
    check_device_page(address)
}

/// Every register access of the probe.
fn load(address: u64, width: Width) -> Result<u32, Stop> {
    check_page(address).map_err(Stop::Blind)?;
    READS.fetch_add(1, Relaxed);
    #[cfg(feature = "pcie-probe-test")]
    let (asked, address) = (address, crate::pcie_test::divert(address));
    // SAFETY: device memory, as just checked. The callers ask for registers
    // without read side effects, at aligned offsets.
    let value = unsafe { marked_read::read(address, width) }.map_err(Stop::NoAnswer)?;
    #[cfg(feature = "pcie-probe-test")]
    let value = crate::pcie_test::replace(asked, value);
    Ok(value)
}

/// Name a block before its first access. If the board stops here, the last
/// line on the console says where.
fn announce(what: &str, address: u64) -> Result<(), Stop> {
    let usable = check_page(address);
    uart::puts("[pcie] mapping of ");
    uart::puts(what);
    show(" @", address);
    uart::puts(": ");
    uart::puts(usable.err().unwrap_or("device memory"));
    uart::puts("\n");
    usable.map_err(Stop::Blind)?;
    uart::puts(">> [pcie] reading ");
    uart::puts(what);
    show(" @", address);
    uart::puts("\n");
    uart::flush();
    Ok(())
}

/// Name the next reads in a block that was announced, for the same reason.
fn next(who: &str, what: &str) {
    uart::puts(">> [pcie] next: ");
    uart::puts(who);
    uart::puts(", ");
    uart::puts(what);
    uart::puts("\n");
    uart::flush();
}

/// Take an abort that was there before, so that no read here is blamed.
fn look_for_old_abort() {
    #[cfg(feature = "pcie-probe-test")]
    if crate::pcie_test::hides_old_abort() {
        return;
    }
    match marked_read::take_pending() {
        Some(syndrome) => {
            show(
                "[pcie] NOTE: an abort was pending before the first read, syndrome",
                syndrome,
            );
            uart::puts("\n");
        }
        None => line("no abort is pending"),
    }
}

/// The port's control block: one read first, then the rest. Returns whether
/// it says that the link is up.
fn read_control() -> Result<bool, Stop> {
    let read = |offset| load(MACHINE.control + offset, Width::Word);
    announce("the port's control block", MACHINE.control)?;
    let status = read(pcie::CONTROL_LINK_STATUS)?;
    show("[pcie] control block: link status", status as u64);
    let link_is_up = pcie::control_says_link_up(status);
    uart::puts(if link_is_up { " (up)\n" } else { " (DOWN)\n" });
    next("control block", "training state");
    let debug = read(pcie::CONTROL_DEBUG)?;
    show(
        "[pcie] control block: training state",
        pcie::training_state(debug) as u64,
    );
    uart::puts(" (0x11 is running)\n");
    next("control block", "place of configuration space");
    let low = read(pcie::CONTROL_ECAM_LOW)?;
    let high = read(pcie::CONTROL_ECAM_HIGH)?;
    let config = read(pcie::CONTROL_ECAM_CONFIG)?;
    show(
        "[pcie] control block: configuration space @",
        (high as u64) << 32 | low as u64,
    );
    show(" setting", config as u64);
    uart::puts("\n");
    pump();
    if pcie::is_ecam_on(low, high, config, MACHINE.ecam) {
        Ok(link_is_up)
    } else {
        Err(Stop::Unusable(
            "the port no longer offers configuration space there",
        ))
    }
}

fn read_smmu() -> Result<(), Stop> {
    announce("the SMMU's control register", MACHINE.smmu)?;
    let control = load(MACHINE.smmu, Width::Word)?;
    show("[pcie] SMMU: control", control as u64);
    uart::puts(", ");
    uart::puts(pcie::smmu_mode(control));
    uart::puts("\n");
    Ok(())
}

/// Configuration space through the marked read.
pub(crate) struct Registers;

impl Ecam for Registers {
    type Error = Stop;
    fn read(&mut self, offset: u32) -> Result<u32, Stop> {
        #[cfg(feature = "pcie-probe-test")]
        let offset = crate::pcie_test::place(offset);
        load(MACHINE.ecam + offset as u64, Width::Word)
    }
}

impl From<ReadError<Stop>> for Stop {
    fn from(error: ReadError<Stop>) -> Self {
        match error {
            ReadError::Refused => Self::Blind("refused: not the port or its device"),
            ReadError::Failed(stop) => stop,
        }
    }
}

/// Step 2, and after leaving UEFI the last part of step 4. `firmware_runs`
/// says which. Returns why the chip's own registers were not read, if so.
fn read_port_and_chip(firmware_runs: bool) -> Result<Option<Problem>, Stop> {
    // Nobody else runs the timer's business once UEFI is gone.
    let pump = || {
        if !firmware_runs {
            pump()
        }
    };
    let mut space = Space(Registers);

    announce("the port's configuration space", MACHINE.ecam)?;
    let Some(port) = space.header(pcie::PORT)? else {
        return Err(Stop::Unusable("the port answers with all ones"));
    };
    show_header("port", &port);
    next("port", "capabilities");
    let list = space.capabilities(pcie::PORT, &port)?;
    show_capabilities("port", "capabilities", &list);
    next("port", "link");
    let link = space.link(pcie::PORT, &list)?;
    show_link("port", link);
    next("port", "extended capabilities");
    show_capabilities(
        "port",
        "extended capabilities",
        &space.extended(pcie::PORT)?,
    );
    pump();

    if let Err(problem) = pcie::may_read_device(&port, link) {
        return Err(Stop::Unusable(problem.name()));
    }
    announce("the chip's configuration space", MACHINE.ecam + (1 << 20))?;
    let Some(chip) = space.header(pcie::CHIP)? else {
        return Err(Stop::Unusable("the chip answers with all ones"));
    };
    show_header("chip", &chip);
    next("chip", "capabilities");
    let list = space.capabilities(pcie::CHIP, &chip)?;
    show_capabilities("chip", "capabilities", &list);
    next("chip", "link");
    show_link("chip", space.link(pcie::CHIP, &list)?);
    next("chip", "power state");
    let power = space.power_state(pcie::CHIP, &list)?;
    if let Some(power) = power {
        uart::puts("[pcie] chip: power state D");
        uart::put_dec(power as u64);
        uart::puts("\n");
    }
    next("chip", "extended capabilities");
    show_capabilities(
        "chip",
        "extended capabilities",
        &space.extended(pcie::CHIP)?,
    );
    pump();

    // From here on a "no" says nothing about the port: it is a result.
    let registers = pcie::identify(&chip, &MACHINE.model, &MACHINE.window).and_then(|at| {
        pcie::may_read_registers(&port, &chip, power, &MACHINE.model)?;
        Ok(at)
    });
    match registers {
        Ok(registers) => {
            line("chip: it is the one this kernel knows, its regions are in the window");
            read_chip(registers, firmware_runs)?;
            #[cfg(feature = "orin-net")]
            if !firmware_runs {
                CHIP.store(registers, Relaxed);
            }
            Ok(None)
        }
        Err(problem) => {
            uart::puts("[pcie] chip: own registers NOT READ: ");
            uart::puts(problem.name());
            uart::puts("\n");
            Ok(Some(problem))
        }
    }
}

/// The chip's own registers. After leaving UEFI only the one that says
/// whether it still receives.
fn read_chip(registers: u64, all: bool) -> Result<(), Stop> {
    announce("the chip's registers", registers)?;
    if all {
        let config = load(registers + pcie::TRANSMIT_CONFIG_32, Width::Word)?;
        show("[pcie] chip: transmit configuration", config as u64);
        show(" version", pcie::version(config) as u64);
        uart::puts("\n");
        next("chip", "command register");
    }
    let command = load(registers + pcie::COMMAND_8, Width::Byte)? as u8;
    #[cfg(feature = "memory-watch")]
    if !all {
        crate::memory_watch::note_command(command);
    }
    let (receives, transmits) = pcie::running(command);
    show("[pcie] chip: command", command as u64);
    uart::puts(if receives {
        " receiver ON"
    } else {
        " receiver off"
    });
    uart::puts(if transmits {
        " transmitter ON\n"
    } else {
        " transmitter off\n"
    });
    if all {
        next("chip", "PHY status");
        let status = load(registers + pcie::PHY_STATUS_8, Width::Byte)? as u8;
        show("[pcie] chip: PHY status", status as u64);
        match pcie::cable(status) {
            None => uart::puts(" no link on the cable\n"),
            Some(speed) => {
                uart::puts(" cable link at Mb/s: ");
                uart::put_dec(speed as u64);
                uart::puts("\n");
            }
        }
        next("chip", "whether it has a MAC address");
        // Never the address itself.
        let low = load(registers + pcie::MAC_LOW_32, Width::Word)?;
        let high = load(registers + pcie::MAC_HIGH_32, Width::Word)?;
        uart::puts("[pcie] chip: MAC address ");
        uart::puts(pcie::mac_state(low, high));
        uart::puts("\n");
    }
    Ok(())
}

// ─── The memory pattern ──────────────────────────────────────────────────────

/// A device that still writes to memory after UEFI writes into UEFI's old
/// buffers. Where those were is not known, so an intact pattern proves
/// nothing about the rest of memory. A damaged one proves that something
/// writes.
const PATTERN_BYTES: u64 = 16 * 1024 * 1024;
const PATTERN_WORDS: usize = PATTERN_BYTES as usize / 8;
/// How long the pattern gets before the last look.
const SETTLE_SECONDS: u64 = 10;

unsafe fn reserve_pattern(system_table: *const SystemTable) {
    let services = unsafe { &*(*system_table).boot_services };
    let mut start = 0;
    // SAFETY: boot services are running. The memory is never given back.
    let status = unsafe {
        (services.allocate_pages)(
            ALLOCATE_ANY_PAGES,
            EFI_LOADER_DATA,
            PATTERN_BYTES as usize / 4096,
            &mut start,
        )
    };
    if status.is_success() {
        PATTERN.store(start, Relaxed);
    } else {
        line("no room for the memory pattern");
    }
}

/// Different in every word, and never what an idle device would write.
pub(crate) const fn pattern_at(address: u64) -> u64 {
    address.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA5A5_5A5A_C3C3_3C3C
}

/// Write the pattern. Call right after leaving UEFI. Takes some milliseconds.
#[inline(never)]
pub fn lay_pattern() {
    let start = PATTERN.load(Relaxed);
    if start == 0 {
        return;
    }
    for i in 0..PATTERN_WORDS {
        let address = start + 8 * i as u64;
        // SAFETY: allocated for this alone, and mapped at its own address.
        unsafe { (address as *mut u64).write_volatile(pattern_at(address)) };
    }
    // SAFETY: as above.
    unsafe { to_memory(start, PATTERN_BYTES) };
}

/// Write changed lines to memory, and forget all: the next look is at memory
/// itself.
///
/// # Safety
/// The memory must be mapped.
pub(crate) unsafe fn to_memory(start: u64, length: u64) {
    let ctr: u64;
    // SAFETY: reading this register has no side effects.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags)) };
    let line = 4 << (ctr >> 16 & 0xF);
    for at in (start..start + length).step_by(line) {
        // SAFETY: mapped, as the caller promises. Changes no content.
        unsafe { asm!("dc civac, {}", in(reg) at, options(nostack, preserves_flags)) };
    }
    // SAFETY: a barrier has no other effect.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

fn check_pattern() {
    let start = PATTERN.load(Relaxed);
    if start == 0 {
        line("memory pattern: none was laid");
        return;
    }
    line("memory pattern: waiting 10 s, then checking 16 MiB");
    let began = cooling::counter();
    while cooling::counter().wrapping_sub(began) < SETTLE_SECONDS * cooling::frequency() {
        pump();
        core::hint::spin_loop();
    }
    #[cfg(feature = "pcie-probe-test")]
    crate::pcie_test::spoil(start);
    // SAFETY: as in `lay_pattern`. Nothing here has written since, so no
    // line is newer than memory.
    unsafe { to_memory(start, PATTERN_BYTES) };
    let (mut wrong, mut first) = (0u64, 0);
    for i in 0..PATTERN_WORDS {
        let address = start + 8 * i as u64;
        // SAFETY: as in `lay_pattern`.
        if unsafe { (address as *const u64).read_volatile() } != pattern_at(address) {
            if wrong == 0 {
                first = address;
            }
            wrong += 1;
        }
    }
    if wrong == 0 {
        line("memory pattern: intact");
    } else {
        uart::puts("[pcie] memory pattern: DAMAGED, words: ");
        uart::put_dec(wrong);
        show(" first @", first);
        uart::puts("\n");
    }
}

// ─── Printing ────────────────────────────────────────────────────────────────

fn show_stop(stop: Stop) {
    let (what, syndrome) = match stop {
        Stop::Unusable(why) | Stop::Blind(why) => {
            uart::puts("[pcie] STOP: ");
            uart::puts(why);
            uart::puts("\n");
            return;
        }
        Stop::NoAnswer(NoAnswer::Fault { syndrome, address }) => {
            show("[pcie] STOP: no answer, the read faulted @", address);
            (" syndrome", syndrome)
        }
        Stop::NoAnswer(NoAnswer::Abort { syndrome }) => (
            "[pcie] STOP: no answer, an abort was pending after the read, syndrome",
            syndrome,
        ),
    };
    show(what, syndrome);
    uart::puts("\n");
    // Also not after leaving UEFI.
    MAY_READ.store(false, Relaxed);
}

/// The access log: how many reads there were. There is no write to count.
fn show_reads() {
    uart::puts("[pcie] registers read so far: ");
    uart::put_dec(READS.load(Relaxed) as u64);
    uart::puts(", written: 0\n");
}

fn show_header(who: &str, header: &pcie::Header) {
    start(who);
    put_ids(header.vendor as u32 | (header.device as u32) << 16);
    uart::puts(" class 0x");
    put_bits(header.class, 24);
    uart::puts(" revision 0x");
    put_bits(header.revision as u32, 8);
    uart::puts(" command 0x");
    put_bits(header.command as u32, 16);
    uart::puts(" status 0x");
    put_bits(header.status as u32, 16);
    uart::puts("\n");
    start(who);
    uart::puts(if header.is_memory_on() {
        "memory access on"
    } else {
        "memory access OFF"
    });
    uart::puts(if header.is_master() {
        ", may write to memory\n"
    } else {
        ", may not write to memory\n"
    });
    if header.kind == 1 {
        start(who);
        uart::puts("buses");
        for bus in header.buses {
            uart::puts(" ");
            uart::put_dec(bus as u64);
        }
        show(" passes on", header.forwards as u64);
        uart::puts("\n");
    }
    for (i, region) in pcie::regions(&header.addresses).into_iter().enumerate() {
        if !matches!(region, Region::Unused | Region::Upper) {
            show_region(i, region);
        }
    }
}

pub(crate) fn show_region(index: usize, region: Region) {
    uart::puts("[pcie]   region ");
    uart::put_dec(index as u64);
    match region {
        Region::Memory {
            address,
            wide,
            prefetchable,
        } => {
            show(": memory @", address);
            uart::puts(if wide { " 64-bit" } else { " 32-bit" });
            uart::puts(if prefetchable {
                " prefetchable\n"
            } else {
                "\n"
            });
        }
        Region::Ports(0) => uart::puts(": I/O, without an address\n"),
        Region::Ports(address) => {
            show(": I/O @", address as u64);
            uart::puts("\n");
        }
        Region::Unused | Region::Upper => uart::puts(": none\n"),
    }
}

/// Number and place of each entry.
fn show_capabilities(who: &str, what: &str, list: &pcie::Capabilities) {
    start(who);
    uart::puts(what);
    uart::puts(":");
    for entry in list.entries() {
        uart::puts(" 0x");
        put_bits(entry.id as u32, 16);
        uart::puts("@0x");
        put_bits(entry.offset as u32, 12);
    }
    if let Some(why) = list.malformed {
        uart::puts(" MALFORMED, ");
        uart::puts(why.name());
    }
    uart::puts("\n");
}

fn show_link(who: &str, link: Option<pcie::Link>) {
    start(who);
    let Some(link) = link else {
        uart::puts("no PCI Express capability\n");
        return;
    };
    uart::puts("link generation ");
    uart::put_dec(link.speed as u64);
    uart::puts(" lanes ");
    uart::put_dec(link.lanes as u64);
    uart::puts(", at best ");
    uart::put_dec(link.best_speed as u64);
    uart::puts(" and ");
    uart::put_dec(link.best_lanes as u64);
    uart::puts(match (link.reports, link.active) {
        (false, _) => "",
        (true, true) => ", active",
        (true, false) => ", NOT ACTIVE",
    });
    uart::puts(if link.training { ", training\n" } else { "\n" });
}

fn start(who: &str) {
    uart::puts("[pcie] ");
    uart::puts(who);
    uart::puts(": ");
}

pub(crate) fn line(text: &str) {
    uart::puts("[pcie] ");
    uart::puts(text);
    uart::puts("\n");
}

pub(crate) fn show(name: &str, value: u64) {
    uart::puts(name);
    uart::puts(" 0x");
    uart::put_hex(value);
}

/// Vendor and device, as in `10EC:8168`, from the first 32 bits.
pub(crate) fn put_ids(ids: u32) {
    uart::puts("IDs ");
    uart::put_hex16(ids as u16);
    uart::puts(":");
    uart::put_hex16((ids >> 16) as u16);
}

/// The lowest `bits` bits as hex, with leading zeros.
pub(crate) fn put_bits(value: u32, bits: u32) {
    for i in (0..bits / 4).rev() {
        uart::putc(b"0123456789ABCDEF"[(value >> (4 * i)) as usize & 0xF]);
    }
}
