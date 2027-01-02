// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The network chip at work, for the first time (OpenSpec
//! `orin-ethernet-rtl8168-v1`, tasks 5.1 and 5.2). Only in `orin-net` builds,
//! for a board with someone beside it. A CANDIDATE: nobody has released it.
//!
//! The probe (`pcie_probe.rs`) looks first, and only if it finds the port
//! alive and the chip configured is anything written. What is written:
//! - the chip's PCI command register, with one of two values
//!   (`pcie::Grant`);
//! - the chip's own registers, with what `smallaios_net::rtl8168::regs::Write`
//!   lists. Nothing there is kept without power.
//!
//! NOTHING CONFINES THE CHIP. It is given addresses of one block of memory,
//! with a pattern before and behind it that is checked once a second. Should
//! it write elsewhere, only this pattern, the memory watch and luck would
//! show it. Nobody has set up the SMMU for it; if the SMMU blocks it, the
//! chip reports a failed access, and the driver stops.
//!
//! Nobody knows whether the chip sees the CPU's caches here. The driver does
//! not count on it: what it hands over goes to memory first, line by line.
//!
//! The chip is kept off memory again whenever the driver stops, and on a fatal
//! error of the kernel ([`cut_off`]). If that fails, it is said loudly.
//!
//! `orin-net` listens only. `orin-net-reply` also answers one ping, if the
//! stick has the board's address in `smallaios-net.txt`.

#![cfg(all(feature = "orin-net", target_os = "uefi"))]

extern crate alloc;

use alloc::alloc::{alloc, dealloc, Layout};
use core::arch::asm;
use core::cell::UnsafeCell;
use core::fmt::{self, Write as _};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, Ordering};

use smallaios_kernel::screen::panel::Network;
use smallaios_kernel::tegra234::pcie::{
    stays_awake, EcamWrite, Grant, LastWrite, ReadError, Space, State, CHIP, PORT,
};
use smallaios_kernel::work_gate;
#[cfg(feature = "orin-net-reply")]
use smallaios_net::netif::{parse_network_file, Interface, Ipv4Source, NoTcp, MAX_FILE_LEN};
use smallaios_net::rtl8168::attach::{Attached, Host};
use smallaios_net::rtl8168::memory::{cache_fits, DmaBlock, Shared, BLOCK_ALIGN, BLOCK_SIZE};
#[cfg(feature = "orin-net-reply")]
use smallaios_net::rtl8168::one_reply::OneReply;
use smallaios_net::rtl8168::regs::{Reg, Registers, Width, Write};
use smallaios_net::rtl8168::status::{Link, Status};
use smallaios_net::rtl8168::{Error, Step};
use smallaios_net::{LinkSpeed, NetworkDevice};

use crate::marked_read::{self, Width as ReadWidth};
use crate::mmio::{check_device_page, translate};
use crate::pcie_probe::{self, pattern_at, to_memory, Stop, MACHINE};
use crate::{cooling, heat, uart};

/// Memory with a pattern before the chip's block, and as much behind it.
const GUARD: usize = 64 * 1024;
const LAYOUT: Layout = match Layout::from_size_align(GUARD + BLOCK_SIZE + GUARD, BLOCK_ALIGN) {
    Ok(layout) => layout,
    Err(_) => panic!("the layout is valid"),
};
const PAGE: u64 = 4096;
/// The full status line comes this often.
const STATUS_INTERVAL_US: u64 = 10_000_000;
/// Of so many received frames the kind is printed.
const FRAMES_SHOWN: u32 = 8;

// ─── The chip's registers ────────────────────────────────────────────────────

/// The chip's own registers, checked to be mapped as device memory.
struct Chip {
    at: u64,
    /// A read without an answer was printed.
    silent: bool,
}

fn now_us() -> u64 {
    let (count, hz) = (cooling::counter(), cooling::frequency().max(1));
    (count / hz) * 1_000_000 + (count % hz) * 1_000_000 / hz
}

impl Registers for Chip {
    /// All ones if nobody answers, as the bus itself often does.
    fn read(&mut self, reg: Reg) -> u32 {
        let width = match reg.width() {
            Width::Bits8 => ReadWidth::Byte,
            Width::Bits16 => ReadWidth::Half,
            Width::Bits32 => ReadWidth::Word,
        };
        // SAFETY: a register of the chip, checked when this was made. Reading
        // those of the list has no side effect that the driver does not want.
        match unsafe { marked_read::read(self.at + reg.offset() as u64, width) } {
            Ok(value) => value,
            Err(_) => {
                if !self.silent {
                    self.silent = true;
                    say(format_args!("NO ANSWER from the chip for {reg:?}"));
                }
                reg.width().all_ones()
            }
        }
    }

    fn write(&mut self, op: Write) {
        let access = op.encode();
        let at = self.at + access.offset() as u64;
        // SAFETY: as above, and `Write` is the closed list of what may be
        // written. Every entry is aligned to its width.
        unsafe {
            match access.width() {
                Width::Bits8 => (at as *mut u8).write_volatile(access.value() as u8),
                Width::Bits16 => (at as *mut u16).write_volatile(access.value() as u16),
                Width::Bits32 => (at as *mut u32).write_volatile(access.value()),
            }
        }
    }

    fn barrier(&mut self) {
        // SAFETY: a barrier has no other effect.
        unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
    }

    fn to_memory(&mut self, part: Shared) {
        // SAFETY: a part of the block, which is the heap's and mapped. Lines
        // that the CPU has not changed are not written; the driver changes
        // none in which the chip owns something. Ends with a barrier.
        unsafe { to_memory(part.start().as_ptr() as u64, part.length() as u64) };
    }

    fn now(&mut self) -> u64 {
        now_us()
    }
}

// ─── What surrounds it ───────────────────────────────────────────────────────

impl EcamWrite for pcie_probe::Registers {
    fn write(&mut self, offset: u32, value: u32) -> Result<(), Stop> {
        let at = MACHINE.ecam + offset as u64;
        check_device_page(at).map_err(Stop::Blind)?;
        #[cfg(feature = "pcie-probe-test")]
        if crate::cooling_test::has("net-stuck") {
            return Ok(());
        }
        // SAFETY: device memory, as just checked. `Space::grant` is the only
        // caller, and names the chip's command register.
        unsafe { (at as *mut u32).write_volatile(value) };
        Ok(())
    }
}

/// The chip's place in configuration space, and the memory around its block.
struct Surroundings {
    space: Space<pcie_probe::Registers>,
    /// Before the first write.
    before: State,
    /// Start of the first guard.
    memory: u64,
}

const UNREADABLE: &str = "configuration space does not answer";

fn readable<T>(result: Result<T, ReadError<Stop>>) -> Result<T, &'static str> {
    result.map_err(|_| UNREADABLE)
}

impl Surroundings {
    fn grant(&mut self, grant: Grant, what: &str) -> Result<(), &'static str> {
        say_next(format_args!("the chip's PCI command: {what}"));
        uart::flush();
        self.space.grant(grant).map_err(|_| UNREADABLE)?;
        if !readable(self.space.state())?.is(grant) {
            return Err("the chip's PCI command does not read back as written");
        }
        say(format_args!("PCI command took it"));
        Ok(())
    }

    fn guards(&self) -> [u64; 2] {
        [self.memory, self.memory + (GUARD + BLOCK_SIZE) as u64]
    }

    fn lay_guards(&self) {
        for start in self.guards() {
            for at in (start..start + GUARD as u64).step_by(8) {
                // SAFETY: our own memory, which nobody else uses.
                unsafe { (at as *mut u64).write_volatile(pattern_at(at)) };
            }
            // SAFETY: as above.
            unsafe { to_memory(start, GUARD as u64) };
        }
    }

    fn guards_are_intact(&self) -> bool {
        self.guards().into_iter().all(|start| {
            // SAFETY: as in `lay_guards`. Nothing here has written since.
            unsafe { to_memory(start, GUARD as u64) };
            (start..start + GUARD as u64)
                .step_by(8)
                // SAFETY: as above.
                .all(|at| unsafe { (at as *const u64).read_volatile() } == pattern_at(at))
        })
    }
}

impl Host for Surroundings {
    fn forbid_memory(&mut self) -> Result<(), &'static str> {
        self.grant(Grant::Registers, "answer, but keep off memory")
    }

    fn allow_memory(&mut self) -> Result<(), &'static str> {
        self.grant(Grant::RegistersAndMemory, "use memory (bus mastering)")
    }

    fn look(&mut self) -> Result<(), &'static str> {
        if readable(self.space.state())?.was_refused_since(self.before) {
            return Err("the bus reports that an access of the chip was refused");
        }
        if !self.guards_are_intact() {
            return Err("MEMORY BESIDE THE CHIP'S BLOCK CHANGED. Switch the board off");
        }
        Ok(())
    }

    fn cannot_forbid(&mut self) {
        STILL_OPEN.store(true, Ordering::Relaxed);
        say(format_args!(""));
        say(format_args!(
            "THE CHIP MAY STILL USE MEMORY. Switch the board off"
        ));
        say(format_args!(""));
        uart::flush();
    }
}

/// It was not possible to take the chip's access to memory away.
static STILL_OPEN: AtomicBool = AtomicBool::new(false);
static LAST_WRITE: LastWrite = LastWrite::new();

/// At the end of the kernel by a panic or a fatal exception: keep the chip off
/// memory, with one write, whatever state the driver is in. Takes no lock.
/// Does nothing before [`begin`] and the second time.
///
/// MAY NEVER RETURN: the CPU waits until the write has left, and on a dead
/// port that can take for ever. So nothing that the board needs may wait for
/// this: the fan runs already, or the power-off was tried.
///
/// Without a look whether it worked: a read could fault. Errors that the bus
/// reports later stay pending, because they are masked first.
pub fn cut_off() {
    let Some((at, value)) = LAST_WRITE.take() else {
        return;
    };
    #[cfg(feature = "pcie-probe-test")]
    if crate::cooling_test::has("net-hangs") {
        uart::puts("[net]  TEST: the last write never ends\n");
        crate::halt_loop();
    }
    // SAFETY: the chip's command register, device memory as `prepare` has
    // checked. Masking aborts is for the better: nothing runs after this.
    unsafe {
        asm!("msr daifset, #4", options(nomem, nostack, preserves_flags));
        (at as *mut u32).write_volatile(value);
        asm!("dsb sy", options(nostack, preserves_flags));
    }
    uart::puts(
        "\n[net]  the chip was told to keep off memory. Nobody checks. Switch the board off\n",
    );
}

// ─── The driver's life ───────────────────────────────────────────────────────

type Driver = Attached<Chip, Surroundings>;

// There is one of these, in a static, and it is moved once.
#[cfg_attr(feature = "orin-net-reply", expect(clippy::large_enum_variant))]
enum Work {
    /// Starting, or only listening.
    Listening(Driver),
    #[cfg(feature = "orin-net-reply")]
    Answering(Interface<OneReply<Driver>>),
}

struct Net {
    /// `None` only while it changes from one kind to the other.
    work: Option<Work>,
    shown_step: Option<Step>,
    shown_link: Link,
    shown_failure: bool,
    status_at: u64,
    frames_shown: u32,
    #[cfg(feature = "orin-net-reply")]
    answers: u32,
}

/// For one user at a time. Not for interrupt handlers.
struct Slot {
    busy: AtomicBool,
    net: UnsafeCell<Option<Net>>,
}

// SAFETY: `with` hands out the contents to one caller at a time.
unsafe impl Sync for Slot {}

static NET: Slot = Slot {
    busy: AtomicBool::new(false),
    net: UnsafeCell::new(None),
};

impl Slot {
    fn with<R>(&self, use_it: impl FnOnce(&mut Option<Net>) -> R) -> Option<R> {
        if self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        // SAFETY: `busy` was clear and is now set, so this is the only
        // reference until it is cleared below.
        let result = use_it(unsafe { &mut *self.net.get() });
        self.busy.store(false, Ordering::Release);
        Some(result)
    }
}

/// Start the driver, if the probe found its chip. Nothing is written yet: the
/// first [`poll`] does that. Call once, after the probe.
pub fn begin() {
    say(format_args!("CANDIDATE IMAGE, NOT RELEASED"));
    say(format_args!(
        "{}",
        if cfg!(feature = "orin-net-reply") {
            "this build sends: a few ARP replies and one answer to a ping"
        } else {
            "this build listens only: the transmitter stays off"
        }
    ));
    let driver = match prepare() {
        Ok(driver) => driver,
        Err(why) => {
            return say(format_args!(
                "NOT STARTED: {why}. Nothing was written to the chip"
            ));
        }
    };
    NET.with(|net| {
        *net = Some(Net {
            work: Some(Work::Listening(driver)),
            shown_step: None,
            shown_link: Link::Down,
            shown_failure: false,
            status_at: 0,
            frames_shown: 0,
            #[cfg(feature = "orin-net-reply")]
            answers: 0,
        })
    });
    // The network is also looked after while a model keeps this core busy.
    work_gate::set_monitor(|| {
        heat::poll();
        poll();
    });
}

/// Everything that can be checked before the first write.
fn prepare() -> Result<Driver, &'static str> {
    let registers = pcie_probe::chip()
        .ok_or("the probe did not find the port alive and the chip configured")?;
    check_device_page(registers)?;
    let mut space = Space(pcie_probe::Registers);
    for function in [PORT, CHIP] {
        let header = readable(space.header(function))?.ok_or(UNREADABLE)?;
        let list = readable(space.capabilities(function, &header))?;
        #[cfg(not(feature = "pcie-probe-test"))]
        let has_none = false;
        #[cfg(feature = "pcie-probe-test")]
        let has_none = (header.vendor, header.device) == (0x10EC, 0x8139)
            && list.malformed.is_none()
            && !crate::cooling_test::has("net-not-known");
        stays_awake(readable(space.link_may_sleep(function, &list))?, has_none)?;
    }
    say(format_args!("PCIe link: no power saving in port or chip"));
    let before = readable(space.state())?;
    let caches: u64;
    // SAFETY: reading this register has no side effects.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) caches, options(nomem, nostack, preserves_flags)) };
    if !cache_fits(caches) {
        return Err("the CPU's caches may work in longer lines than the driver is made for");
    }
    let command = MACHINE.ecam + ((CHIP.0 as u64) << 20);
    check_device_page(command)?;

    // SAFETY: the layout has a size.
    let start = unsafe { alloc(LAYOUT) };
    let Some(start) = NonNull::new(start) else {
        return Err("no memory for the chip's block");
    };
    let memory = start.as_ptr() as u64;
    // The chip gets the CPU's addresses, so they must be the memory's own.
    let end = memory + LAYOUT.size() as u64;
    let is_one_to_one = (memory..end).step_by(PAGE as usize).all(|page| {
        let answer = translate(page);
        answer & 1 == 0 && answer & 0x000F_FFFF_FFFF_F000 == page
    });
    let bus = memory + GUARD as u64;
    // SAFETY: inside the allocation, which is never given back once the
    // driver has it, and used by nobody else. The bus address is right if the
    // chip sees memory as the CPU does, which the firmware's driver relies on
    // as well.
    let block = unsafe { DmaBlock::new(start.add(GUARD), bus, BLOCK_SIZE) };
    let (true, Ok(block)) = (is_one_to_one, block) else {
        // SAFETY: allocated above with this layout, and not in use.
        unsafe { dealloc(start.as_ptr(), LAYOUT) };
        return Err("the block's address on the bus is not known");
    };
    let surroundings = Surroundings {
        space,
        before,
        memory,
    };
    surroundings.lay_guards();
    say(format_args!(
        "the chip's block: {BLOCK_SIZE} bytes @ {bus:#x}, a pattern of {GUARD} bytes on each side"
    ));
    say(format_args!(
        "NOTE: only the driver keeps the chip inside. No hardware does"
    ));
    let chip = Chip {
        at: registers,
        silent: false,
    };
    let receive_only = !wants_to_answer();
    LAST_WRITE.arm(MACHINE.ecam);
    Ok(Attached::new(chip, block, surroundings, receive_only))
}

/// Do what is due, and return. From the idle loop, and at the boundaries of
/// inference work. Never from an interrupt handler.
pub fn poll() {
    NET.with(|net| {
        if let Some(net) = net {
            net.poll();
        }
    });
}

impl Net {
    fn status(&self) -> Option<Status> {
        Some(match self.work.as_ref()? {
            Work::Listening(driver) => driver.status(),
            #[cfg(feature = "orin-net-reply")]
            Work::Answering(interface) => interface.device().device().status(),
        })
    }

    fn poll(&mut self) {
        let Some(before) = self.status() else { return };
        if self.shown_failure {
            // It may still be trying to keep the chip off memory.
            match self.work.as_mut() {
                Some(Work::Listening(driver)) => driver.upkeep(),
                #[cfg(feature = "orin-net-reply")]
                Some(Work::Answering(interface)) => {
                    interface.poll(now_us() / 1000, &mut NoTcp);
                }
                None => {}
            }
            return;
        }
        // Should a step never end, this is the last line on serial.
        if before.failure.is_none() && self.shown_step != Some(before.step) {
            self.shown_step = Some(before.step);
            say_next(format_args!("{}", before.step));
            uart::flush();
        }
        match self.work.as_mut() {
            Some(Work::Listening(driver)) => {
                driver.upkeep();
                if driver.status().step == Step::Running {
                    listen(driver, &mut self.frames_shown);
                }
            }
            #[cfg(feature = "orin-net-reply")]
            Some(Work::Answering(interface)) => {
                interface.poll(now_us() / 1000, &mut NoTcp);
                let let_out = interface.device().let_out();
                let answers = let_out.arp_replies + let_out.echo_replies;
                if answers != self.answers {
                    self.answers = answers;
                    say(format_args!(
                        "SENT so far: ARP replies {}, answers to a ping {}; held back {}",
                        let_out.arp_replies, let_out.echo_replies, let_out.held_back
                    ));
                }
            }
            None => {}
        }
        let Some(status) = self.status() else { return };
        let now = now_us();
        let linked = status.step == Step::Running && status.link != self.shown_link;
        if let Some(error) = status.failure {
            self.shown_failure = true;
            say(format_args!("DRIVER STOPPED: {error}"));
            say(format_args!("{status}"));
            #[cfg(feature = "pcie-probe-test")]
            fail_if_asked();
        } else if status.step == Step::Running
            && (linked || now.saturating_sub(self.status_at) >= STATUS_INTERVAL_US)
        {
            self.shown_link = status.link;
            self.status_at = now;
            say(format_args!("{status}"));
        }
        #[cfg(feature = "orin-net-reply")]
        self.answer_if_ready(&status);
    }

    /// Put the interface layer on top once the chip runs.
    #[cfg(feature = "orin-net-reply")]
    fn answer_if_ready(&mut self, status: &Status) {
        if status.step != Step::Running || status.failure.is_some() || !wants_to_answer() {
            return;
        }
        if !matches!(self.work, Some(Work::Listening(_))) {
            return;
        }
        let Some(Work::Listening(driver)) = self.work.take() else {
            return;
        };
        match Interface::new(OneReply::new(driver), source(), cooling::counter()) {
            Ok(interface) => {
                say(format_args!("answering at the address from the stick"));
                self.work = Some(Work::Answering(interface));
            }
            // Not with an address that was parsed. The driver is gone, and
            // has taken the chip's access to memory away.
            Err(_) => say(format_args!("NO INTERFACE, driver ended")),
        }
    }
}

/// Let the chip use memory once more, and end the kernel by a fatal error.
#[cfg(feature = "pcie-probe-test")]
fn fail_if_asked() {
    if crate::cooling_test::has("net-unleash") {
        let _ = Space(pcie_probe::Registers).grant(Grant::RegistersAndMemory);
        say(format_args!(
            "TEST: the chip may use memory, and now the end"
        ));
        crate::cooling_test::point("net");
    }
}

/// Take what has arrived, and say of the first frames what they are. No
/// address and no content is printed.
fn listen(driver: &mut Driver, shown: &mut u32) {
    let mut frame = [0; smallaios_net::MAX_DEVICE_FRAME];
    while let Ok(length) = driver.receive(&mut frame) {
        if *shown == FRAMES_SHOWN {
            continue;
        }
        *shown += 1;
        let to = match frame[0] {
            0xff => "everyone",
            first if first & 1 != 0 => "a group",
            _ => "this board",
        };
        let kind = u16::from_be_bytes([frame[12], frame[13]]);
        say(format_args!(
            "RECEIVED frame {shown}: {length} bytes, to {to}, type {kind:#06x}"
        ));
    }
}

// ─── The address from the stick ──────────────────────────────────────────────

/// The board's fixed address, if the stick has one.
#[cfg(feature = "orin-net-reply")]
static mut SOURCE: Option<Ipv4Source> = None;

#[cfg(feature = "orin-net-reply")]
fn source() -> Ipv4Source {
    // SAFETY: written before leaving UEFI, and only read since.
    unsafe { SOURCE }.unwrap_or(Ipv4Source::Dhcp)
}

/// Whether this boot may send.
fn wants_to_answer() -> bool {
    #[cfg(feature = "orin-net-reply")]
    return matches!(source(), Ipv4Source::Static(_));
    #[cfg(not(feature = "orin-net-reply"))]
    false
}

/// Read `smallaios-net.txt` from the stick.
///
/// # Safety
/// Boot services must be running, `image` and `system_table` be UEFI's, and
/// the console must no longer use UEFI.
#[cfg(feature = "orin-net-reply")]
pub unsafe fn read_address(
    image: crate::uefi::Handle,
    system_table: *const crate::uefi::SystemTable,
) {
    use crate::uefi_files::Opened;
    say_next(format_args!("reading smallaios-net.txt from the stick"));
    uart::flush();
    let mut text = [0; MAX_FILE_LEN + 1];
    // SAFETY: as the caller promises.
    let read = unsafe {
        Opened::root(&*(*system_table).boot_services, image).and_then(|root| {
            root.open("smallaios-net.txt")
                .map_err(|status| ("opening it", status))?
                .read(&mut text)
        })
    };
    let listens = "so this boot only listens";
    let length = match read {
        Ok(length) => length,
        Err((what, _)) => return say(format_args!("no network file, {what} failed, {listens}")),
    };
    match parse_network_file(&text[..length]) {
        Ok(file) if matches!(file.ipv4, Ipv4Source::Static(_)) => {
            // SAFETY: nothing reads it yet.
            unsafe { SOURCE = Some(file.ipv4) };
            say(format_args!("network file: a fixed address, not printed"));
        }
        Ok(_) => say(format_args!("network file without an address, {listens}")),
        Err(error) => say(format_args!("network file refused, {error}, {listens}")),
    }
}

// ─── Showing it ──────────────────────────────────────────────────────────────

/// For the live panel.
pub fn for_panel() -> Network {
    let status = NET.with(|net| net.as_ref().and_then(Net::status)).flatten();
    let Some(status) = status else {
        return Network::Off;
    };
    match (status.failure, status.step, status.link) {
        (Some(_), ..) => Network::Stopped,
        (None, Step::Running, Link::Down) => Network::NoLink,
        (None, Step::Running, Link::Up { speed, .. }) => {
            Network::Link(megabits(speed), status.counters.received)
        }
        _ => Network::Starting,
    }
}

fn megabits(speed: LinkSpeed) -> u32 {
    match speed {
        LinkSpeed::Mbps10 => 10,
        LinkSpeed::Mbps100 => 100,
        LinkSpeed::Mbps1000 => 1000,
    }
}

/// The heartbeat's fields.
pub fn heartbeat_fields() {
    let status = NET.with(|net| net.as_ref().and_then(Net::status)).flatten();
    let Some(status) = status else {
        return uart::puts(" net=off");
    };
    let c = status.counters;
    let _ = match (status.failure, status.step, status.link) {
        _ if STILL_OPEN.load(Ordering::Relaxed) => write!(Console, " net=SWITCH-OFF"),
        (Some(Error::DeviceGone), ..) => write!(Console, " net=gone"),
        (Some(_), ..) => write!(Console, " net=stopped"),
        (None, Step::Running, Link::Down) => write!(Console, " net=no-link"),
        (None, Step::Running, Link::Up { speed, .. }) => {
            write!(Console, " net={}", megabits(speed))
        }
        _ => write!(Console, " net=starting"),
    };
    let _ = write!(
        Console,
        " rx={} tx={} bad={} overruns={}",
        c.received,
        c.sent,
        c.dropped(),
        c.overruns
    );
}

struct Console;

impl fmt::Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        uart::puts(text);
        Ok(())
    }
}

fn say(line: fmt::Arguments<'_>) {
    let _ = writeln!(Console, "[net]  {line}");
}

fn say_next(line: fmt::Arguments<'_>) {
    let _ = writeln!(Console, ">> [net]  {line}");
}
