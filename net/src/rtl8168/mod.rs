// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Driver for Realtek's RTL8168 gigabit Ethernet chips.
//!
//! Written from public facts (see [`regs`] for the sources), without vendor
//! code, and without loading a patch into the chip. OpenSpec:
//! `orin-ethernet-rtl8168-v1`.
//!
//! Rules:
//! - Nothing waits. [`Rtl8168::poll`] does at most one step of start-up and
//!   returns; a step that waits for the chip is looked at again next time and
//!   has a time limit. In operation a poll handles a fixed number of frames.
//! - The chip's interrupts stay masked. Never call this from an interrupt
//!   handler.
//! - What the chip writes is checked before use, and frames are copied out
//!   before anyone reads them. Ring positions are the driver's own.
//! - Registers are reached only through [`regs::Write`], a list without any
//!   operation that changes something stored in the chip. The start-up settings
//!   are the rows of [`settings`].
//!
//! Use: poll until [`Progress::NeedsBusMaster`], switch bus mastering on,
//! call [`Rtl8168::bus_mastering_is_on`], and go on polling. After each poll
//! take frames with [`Rtl8168::receive`] and send with [`Rtl8168::send`].
//! Once it is running, the driver can go into a `netif::Interface` instead: it
//! is a [`NetworkDevice`](crate::NetworkDevice).
//!
//! [`Rtl8168::receive_only`] gives a driver that never switches the
//! transmitter on.
//!
//! Not yet run on a real chip.

use core::fmt;

pub mod attach;
mod device;
pub mod memory;
#[cfg(not(any(target_os = "none", target_os = "uefi")))]
pub mod model;
pub mod one_reply;
pub mod regs;
pub mod settings;
pub mod status;
#[cfg(test)]
mod tests;
pub mod version;

use memory::{DmaBlock, Ring, BUFFER_SIZE, FIRST, LAST, LENGTH, LINE_ENTRIES, OWN, RING_ENTRIES};
use regs::{
    CPlus, Command, Lock, MacByte, PhyRead, PhyWrite, Reg, Registers, Write, COMMAND_RESET,
    INT_BUS_ERROR, INT_LINK_CHANGE, INT_RX_FIFO_OVERRUN, INT_RX_NO_DESCRIPTOR, LIST_READY,
    PHY_RESTARTS, QUEUES_EMPTY, TX_EMPTY, WINDOW_FLAG,
};
use settings::{Direct, Ocp, Phy, Place, Setting, Store};
use status::{Counters, Link, MacAddress, Status};
use version::ChipVersion;

/// Frames taken, sent and reclaimed per poll, each.
pub const FRAMES_PER_POLL: usize = 64;
/// Longest frame accepted in either direction, without its check bytes:
/// 1500 bytes of content, the header, and one VLAN tag.
pub const MAX_FRAME: usize = 1518;
/// Shortest frame on the wire, without its check bytes. Shorter ones are
/// filled up with zeros before sending.
pub const MIN_FRAME: usize = 60;
/// Two addresses and a type.
const HEADER: usize = 14;
/// Check bytes the chip leaves at the end of a received frame. main.c:4632
const CHECK_BYTES: usize = 4;

/// Linux gives the reset 10 ms (main.c:2624).
const RESET_LIMIT_US: u64 = 100_000;
/// Linux gives one PHY access 250 us (main.c:1025).
const PHY_LIMIT_US: u64 = 1_000;
/// And one access to an extended register 10 ms (main.c:963).
const EXTENDED_LIMIT_US: u64 = 20_000;
/// And one to the PHY on the PCIe side 1 ms (main.c:1265).
const PCIE_PHY_LIMIT_US: u64 = 5_000;
/// Rest after a write to that one. main.c:1268
const PCIE_PHY_REST_US: u64 = 10;
/// Rest after the receive gate is closed. main.c:2710
const GATE_REST_US: u64 = 2_000;
/// Rest after traffic is switched off. main.c:5264
const STOP_REST_US: u64 = 1_000;
/// The chip gets this long to empty its queues and to set up its list. Linux
/// gives 4.2 ms and goes on regardless (main.c:2700); so do we, and count it.
const SOFT_LIMIT_US: u64 = 5_000;
/// The PHY's restart is looked at this often, for this long. phy_device.c
const RESTART_REST_US: u64 = 50_000;
const RESTART_LIMIT_US: u64 = 600_000;
const LINK_INTERVAL_US: u64 = 1_000_000;
const STALL_US: u64 = 1_000_000;

/// Error bits of a receive descriptor. main.c:372
const RX_ERROR: u32 = 1 << 21;
const RX_TOO_LONG: u32 = 1 << 22;
const RX_RUNT: u32 = 1 << 20;
const RX_CHECKSUM: u32 = 1 << 19;

macro_rules! steps {
    ($($(#[$note:meta])* $step:ident: $text:literal,)*) => {
        /// Start-up, in order. Each poll works on one of them.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Step {
            $($(#[$note])* $step,)*
        }

        impl Step {
            const ORDER: &[Step] = &[$(Step::$step,)*];
        }

        impl fmt::Display for Step {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self {
                    $(Step::$step => $text,)*
                })
            }
        }
    };
}

steps! {
    Identify: "reading the chip version",
    ReadVariant: "reading the chip variant",
    Silence: "masking interrupts",
    CloseGate: "closing the receive gate",
    WaitForSent: "waiting for the transmitter",
    WaitForQueues: "waiting for the queues",
    Stop: "stopping the chip",
    LeaveOutOfBand: "taking the queues over",
    ListFirst: "setting up the buffer list",
    WaitForListFirst: "waiting for the buffer list",
    ListSecond: "setting up the buffer list, second half",
    WaitForListSecond: "waiting for the buffer list, second half",
    Reset: "resetting the chip",
    ReadAddress: "reading the MAC address",
    SetUpRings: "setting up the rings",
    PhyIdHigh: "reading the PHY's ID",
    PhyIdLow: "reading the PHY's ID, second half",
    PhySelectPatchWord: "choosing the PHY's patch word",
    PhyPatchWord: "reading the PHY's patch word",
    PhySettings: "giving the PHY its settings",
    PhyFilterLevel: "reading the PHY's filter level",
    PhyFilter: "setting the PHY's filter",
    PhySettingsRest: "giving the PHY the rest of its settings",
    PhyRestart: "restarting the PHY",
    PhyRestartDone: "waiting for the PHY's restart",
    PhyNoEee: "switching EEE off",
    PhyOffer10And100: "offering 10 and 100 Mb/s",
    PhyOffer1000: "offering 1000 Mb/s",
    Unlock: "opening the configuration",
    MacSettings: "giving the chip its settings",
    Timing: "setting the chip's timing",
    MacSettingsRest: "giving the chip the rest of its settings",
    Program: "telling the chip its memory",
    PhyNegotiate: "starting negotiation",
    /// Waiting for [`Rtl8168::bus_mastering_is_on`].
    BusMaster: "waiting for bus mastering",
    Enable: "enabling traffic",
    Running: "running",
}

impl Step {
    fn next(self) -> Self {
        let next = Self::ORDER.get(self as usize + 1);
        next.copied().unwrap_or(Step::Running)
    }
}

/// Why the driver gave up. It stays stopped; polling it again repeats this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A register read as all ones.
    DeviceGone,
    /// The version number is in no table. Nothing was written to the chip.
    UnknownVersion(u16),
    /// The chip did not finish its reset. Its traffic is off.
    ResetTimeout,
    /// The address read is all zeros, all ones or a group address.
    UnusableAddress,
    /// The PHY did not answer during this step.
    PhyTimeout(Step),
    /// The chip did not take the start-up setting from this line of Linux's.
    SettingTimeout(&'static str),
    /// The chip was refused when it read or wrote memory. Its traffic is off.
    BusError,
    /// The caller stopped the driver, see [`Rtl8168::stop`]. Its traffic is off.
    Stopped(&'static str),
    /// The PHY's ID is not one of Realtek's internal PHYs.
    UnknownPhy(u32),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::DeviceGone => f.write_str("the chip does not answer"),
            Error::UnknownVersion(xid) => write!(f, "unknown chip version {xid:#05x}"),
            Error::ResetTimeout => f.write_str("the chip did not finish its reset"),
            Error::UnusableAddress => f.write_str("the chip holds no usable MAC address"),
            Error::PhyTimeout(step) => write!(f, "the PHY did not answer while {step}"),
            Error::SettingTimeout(row) => write!(f, "the chip did not take the setting of {row}"),
            Error::BusError => f.write_str("the chip reports a failed memory access"),
            Error::Stopped(why) => f.write_str(why),
            Error::UnknownPhy(id) => write!(f, "unknown PHY {id:#010x}"),
        }
    }
}

/// What a poll found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// Poll again.
    Starting(Step),
    /// The chip is reset and knows only our memory. Switch bus mastering on,
    /// call [`Rtl8168::bus_mastering_is_on`], poll again.
    NeedsBusMaster,
    /// Frames may be sent and received.
    Running,
}

/// Why a frame was not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    NotRunning,
    /// The driver was made by [`Rtl8168::receive_only`].
    ReceiveOnly,
    LinkDown,
    /// The ring is full, or this poll's share is used up. Try after a poll.
    Busy,
    /// Shorter than a header or longer than [`MAX_FRAME`].
    BadLength,
}

/// Why nothing was received, other than "there is nothing".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiveError {
    NotRunning,
    /// The caller's buffer is shorter than [`MAX_FRAME`]. No frame was taken.
    BufferTooSmall,
}

/// How far a start-up setting is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Tell the PHY which word is meant. Other places do not need this.
    Choose,
    Read,
    Write,
}

/// The driver for one chip.
pub struct Rtl8168<R: Registers> {
    regs: R,
    memory: DmaBlock,
    receive_only: bool,
    step: Step,
    failure: Option<Error>,
    /// When the request we are waiting for was made.
    asked_at: Option<u64>,
    /// Leave the chip alone until then.
    rest_until: Option<u64>,
    /// Which of a step's settings is next, and how far it is.
    row: usize,
    phase: Phase,
    /// What was read for it, or for the step after.
    current: u32,
    restarted_at: u64,
    waits_given_up: u8,
    bus_master: bool,

    version: Option<&'static ChipVersion>,
    variant: Option<u8>,
    mac: Option<MacAddress>,
    phy_id_high: u16,
    patch: Option<u16>,

    link: Link,
    link_read_at: Option<u64>,
    counters: Counters,

    /// Next receive entry to look at, next transmit entry to fill.
    rx_next: usize,
    tx_next: usize,
    /// Filled transmit entries not yet reclaimed. The oldest is this many
    /// before `tx_next`.
    tx_pending: usize,
    /// How many of these the chip has not been given yet, because it still
    /// owns an entry in the same line of the cache. The newest ones.
    tx_held: usize,
    /// Length of each frame, for when its entry is written.
    tx_lengths: [u16; RING_ENTRIES],
    /// When the chip last took a frame, or had nothing to take.
    tx_moved_at: u64,
    rx_share: usize,
    tx_share: usize,
}

impl<R: Registers> Rtl8168<R> {
    /// A driver that has not touched the chip yet. What the memory held
    /// before is wiped, in memory and not only in the cache: a chip that does
    /// not see the cache must find no address of somebody else there.
    pub fn new(mut regs: R, mut memory: DmaBlock) -> Self {
        memory.clear();
        regs.to_memory(memory.whole());
        Self {
            regs,
            memory,
            receive_only: false,
            step: Step::Identify,
            failure: None,
            asked_at: None,
            rest_until: None,
            row: 0,
            phase: Phase::Choose,
            current: 0,
            restarted_at: 0,
            waits_given_up: 0,
            bus_master: false,
            version: None,
            variant: None,
            mac: None,
            phy_id_high: 0,
            patch: None,
            link: Link::Down,
            link_read_at: None,
            counters: Counters::default(),
            rx_next: 0,
            tx_next: 0,
            tx_pending: 0,
            tx_held: 0,
            tx_lengths: [0; RING_ENTRIES],
            tx_moved_at: 0,
            rx_share: 0,
            tx_share: 0,
        }
    }

    /// The same, but the transmitter stays off for good.
    pub fn receive_only(regs: R, memory: DmaBlock) -> Self {
        Self {
            receive_only: true,
            ..Self::new(regs, memory)
        }
    }

    /// Do one step of start-up, or one round of upkeep when running: take
    /// back sent frames, look at the link once a second, and allow
    /// [`FRAMES_PER_POLL`] more frames each way.
    pub fn poll(&mut self) -> Result<Progress, Error> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let outcome = self.advance();
        if let Err(error) = outcome {
            self.failure = Some(error);
            self.link = Link::Down;
        }
        outcome
    }

    /// Tell the driver that the chip may now write to memory. Ignored before
    /// [`Progress::NeedsBusMaster`] was returned.
    pub fn bus_mastering_is_on(&mut self) {
        if self.step == Step::BusMaster {
            self.bus_master = true;
        }
    }

    /// Switch receiver and transmitter off and stay stopped, for a reason the
    /// driver cannot see itself. An earlier failure keeps its reason.
    pub fn stop(&mut self, why: &'static str) {
        // Before the version is known, nothing is written to the chip.
        if self.version.is_some() {
            self.regs.write(Write::Command(Command::Stop));
        }
        self.failure.get_or_insert(Error::Stopped(why));
        self.link = Link::Down;
    }

    /// The chip's address, once read.
    pub fn mac_address(&self) -> Option<MacAddress> {
        self.mac
    }

    /// The link as last read, at most a second before the last poll.
    pub fn link(&self) -> Link {
        self.link
    }

    /// Frames taken by [`Self::send`] that the chip has not been given yet.
    pub fn held(&self) -> usize {
        self.tx_held
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }

    pub fn status(&self) -> Status {
        Status {
            chip: self.version.map(|v| v.name),
            variant: self.variant,
            step: self.step,
            failure: self.failure,
            link: self.link,
            patch: self.patch,
            receive_only: self.receive_only,
            waits_given_up: self.waits_given_up,
            mac: self.mac,
            counters: self.counters,
        }
    }

    /// Copy the next good frame into `buf` and return its length, without the
    /// check bytes. `None` when nothing is waiting or this poll's share is
    /// used up. Bad frames are dropped, counted, and use up the share too.
    pub fn receive(&mut self, buf: &mut [u8]) -> Result<Option<usize>, ReceiveError> {
        if !self.is_running() {
            return Err(ReceiveError::NotRunning);
        }
        if buf.len() < MAX_FRAME {
            return Err(ReceiveError::BufferTooSmall);
        }
        while self.rx_share > 0 {
            let index = self.rx_next;
            // Of this line, nothing is changed that is not in memory.
            self.regs
                .to_memory(self.memory.line_of(Ring::Receive, index));
            let flags = self.memory.flags(Ring::Receive, index);
            if flags & OWN != 0 {
                break;
            }
            // Nothing of the frame is read before we know it is ours.
            self.regs.barrier();
            self.rx_share -= 1;
            self.rx_next = (index + 1) % RING_ENTRIES;
            let length = self.check_received(flags);
            if let Some(frame) = length.and_then(|length| buf.get_mut(..length)) {
                let buffer = self.memory.buffer(Ring::Receive, index, frame.len());
                self.regs.to_memory(buffer);
                self.memory.copy_out(index, frame);
            }
            if self.rx_next.is_multiple_of(LINE_ENTRIES) {
                self.give_line_to_receiver(index);
            }
            if length.is_some() {
                self.counters.received += 1;
                return Ok(length);
            }
        }
        Ok(None)
    }

    /// Queue one frame, starting with the receiver's address, without check
    /// bytes. Never waits.
    pub fn send(&mut self, frame: &[u8]) -> Result<(), SendError> {
        if self.receive_only {
            return Err(SendError::ReceiveOnly);
        }
        if !self.is_running() {
            return Err(SendError::NotRunning);
        }
        if !(HEADER..=MAX_FRAME).contains(&frame.len()) {
            return Err(SendError::BadLength);
        }
        if self.link == Link::Down {
            return Err(SendError::LinkDown);
        }
        if self.tx_pending == RING_ENTRIES || self.tx_share == 0 {
            self.counters.busy += 1;
            return Err(SendError::Busy);
        }
        if self.tx_pending == 0 {
            self.tx_moved_at = self.regs.now();
        }
        let index = self.tx_next;
        let length = frame.len().max(MIN_FRAME);
        self.memory.copy_in(index, frame, MIN_FRAME);
        self.regs
            .to_memory(self.memory.buffer(Ring::Transmit, index, length));
        self.tx_lengths[index] = length as u16;
        self.tx_next = (index + 1) % RING_ENTRIES;
        self.tx_pending += 1;
        self.tx_held += 1;
        self.tx_share -= 1;
        self.hand_over();
        Ok(())
    }

    /// The entry this many before the next one to fill.
    fn entry_before(&self, count: usize) -> usize {
        (self.tx_next + RING_ENTRIES - count) % RING_ENTRIES
    }

    /// Give the chip the frames that wait, in order, line by line. It stops at
    /// a line in which the chip still owns an entry; the next call goes on.
    /// Returns whether the chip was told.
    fn hand_over(&mut self) -> bool {
        let mut told = false;
        while self.tx_held > 0 {
            let first = self.entry_before(self.tx_held);
            let count = (LINE_ENTRIES - first % LINE_ENTRIES).min(self.tx_held);
            let line = self.memory.line_of(Ring::Transmit, first);
            self.regs.to_memory(line);
            let in_line = |index: usize| index / LINE_ENTRIES == first / LINE_ENTRIES;
            let is_in_use = (self.tx_held + 1..=self.tx_pending)
                .map(|count| self.entry_before(count))
                .any(|i| in_line(i) && self.memory.flags(Ring::Transmit, i) & OWN != 0);
            if is_in_use {
                break;
            }
            let flags = |length: u16| FIRST | LAST | u32::from(length);
            for index in first..first + count {
                self.memory.set_address(Ring::Transmit, index);
                self.memory
                    .set_flags(Ring::Transmit, index, flags(self.tx_lengths[index]));
            }
            // The chip may look at an entry the moment it owns it. The first
            // one goes last: the chip waits there, so until then it writes
            // nothing into this line.
            self.regs.barrier();
            for index in (first..first + count).rev() {
                let flags = flags(self.tx_lengths[index]) | OWN;
                self.memory.set_flags(Ring::Transmit, index, flags);
            }
            self.regs.to_memory(line);
            self.tx_held -= count;
            told = true;
        }
        if told {
            self.regs.write(Write::TxPoll);
        }
        told
    }

    fn is_running(&self) -> bool {
        self.step == Step::Running && self.failure.is_none()
    }

    /// Read a register; all ones where that cannot be means "gone".
    fn read(&mut self, reg: Reg) -> Result<u32, Error> {
        let value = self.regs.read(reg);
        if reg.all_ones_means_gone() && value == reg.width().all_ones() {
            return Err(Error::DeviceGone);
        }
        Ok(value)
    }

    fn advance(&mut self) -> Result<Progress, Error> {
        if self.step == Step::Running {
            self.look_after()?;
            return Ok(Progress::Running);
        }
        if let Some(until) = self.rest_until {
            if self.regs.now() < until {
                return Ok(Progress::Starting(self.step));
            }
            self.rest_until = None;
        }
        if self.do_step()? {
            self.asked_at = None;
            self.row = 0;
            self.step = self.step.next();
        }
        Ok(match self.step {
            Step::Running => Progress::Running,
            Step::BusMaster => Progress::NeedsBusMaster,
            step => Progress::Starting(step),
        })
    }

    /// Work on the current step. `true` when it is done.
    fn do_step(&mut self) -> Result<bool, Error> {
        match self.step {
            Step::Identify => self.identify()?,
            Step::ReadVariant => {
                // The top byte names the variant.
                let value = self.ask(Place::Ocp(Ocp::Variant))?;
                self.variant = value.map(|value| (value >> 8) as u8);
            }
            Step::Silence => {
                self.regs.write(Write::MaskInterrupts);
                let pending = self.read(Reg::InterruptStatus)? as u16;
                self.regs.write(Write::AcknowledgeInterrupts(pending));
            }
            Step::CloseGate => {
                let done = self.apply(&settings::CLOSE_GATE)?;
                self.rest(GATE_REST_US);
                return Ok(done);
            }
            Step::WaitForSent => {
                let waiting = self.read(Reg::TxConfig)? & TX_EMPTY == 0;
                return Ok(self.wait_softly(waiting));
            }
            Step::WaitForQueues => return self.wait_for_controller(QUEUES_EMPTY),
            Step::Stop => {
                self.regs.write(Write::Command(Command::Stop));
                self.rest(STOP_REST_US);
            }
            Step::LeaveOutOfBand => return self.apply(&settings::LEAVE_OUT_OF_BAND),
            Step::ListFirst => return self.apply(&settings::BUFFER_LIST[0]),
            Step::ListSecond => return self.apply(&settings::BUFFER_LIST[1]),
            Step::WaitForListFirst | Step::WaitForListSecond => {
                return self.wait_for_controller(LIST_READY);
            }
            Step::Reset => return self.reset(),
            Step::ReadAddress => self.read_address()?,
            Step::SetUpRings => {
                for index in 0..RING_ENTRIES {
                    self.memory.set_address(Ring::Transmit, index);
                    self.memory.set_flags(Ring::Transmit, index, 0);
                    if (index + 1).is_multiple_of(LINE_ENTRIES) {
                        let line = self.memory.line_of(Ring::Transmit, index);
                        self.regs.to_memory(line);
                        self.give_line_to_receiver(index);
                    }
                }
            }
            Step::Unlock => {
                let c_plus = CPlus::from_current(self.read(Reg::CPlus)? as u16);
                self.regs.write(Write::Lock(Lock::ConfigurationUnlocked));
                self.regs.write(Write::CPlus(c_plus));
                self.regs.write(Write::TxMaxSize);
            }
            Step::MacSettings => {
                return self.apply_all(&settings::MAC[..settings::MAC_BEFORE_TIMING]);
            }
            Step::Timing => return self.set_timing(),
            Step::MacSettingsRest => {
                return self.apply_all(&settings::MAC[settings::MAC_BEFORE_TIMING..]);
            }
            Step::Program => self.program(),
            Step::BusMaster => return Ok(self.bus_master),
            Step::Enable => {
                self.tx_moved_at = self.regs.now();
                // The filter lets nothing in yet: a reset clears it. Linux
                // sends both configurations to a chip that is switched on.
                // main.c:3957
                let command = if self.receive_only {
                    Command::ReceiveOnly
                } else {
                    Command::Run
                };
                self.regs.write(Write::Command(command));
                self.read(Reg::Command)?;
                self.regs.write(Write::AllGroupsLow);
                self.regs.write(Write::AllGroupsHigh);
                self.regs.write(Write::TxConfig);
                self.regs.write(Write::RxConfig);
            }
            Step::Running => {}

            Step::PhyIdHigh => return self.ask_phy(PhyRead::IdHigh, |d, v| d.phy_id_high = v),
            Step::PhyIdLow => {
                let mut low = None;
                let done = self.ask_phy(PhyRead::IdLow, |_, v| low = Some(v))?;
                if let Some(low) = low {
                    let id = u32::from(self.phy_id_high) << 16 | u32::from(low);
                    // Realtek's vendor bits. phy/realtek.c:1507
                    if id & 0xffff_fc00 != 0x001c_c800 {
                        return Err(Error::UnknownPhy(id));
                    }
                }
                return Ok(done);
            }
            Step::PhySelectPatchWord => return self.tell_phy(PhyWrite::SelectPatchWord),
            Step::PhyPatchWord => {
                return self.ask_phy(PhyRead::PatchWord, |d, v| d.patch = Some(v));
            }
            Step::PhySettings => {
                return self.apply_all(&settings::PHY[..settings::PHY_BEFORE_FILTER]);
            }
            Step::PhyFilterLevel => {
                let level = self.ask(Place::Phy(Phy::FilterLevel))?;
                self.current = level.unwrap_or(0);
                return Ok(level.is_some());
            }
            Step::PhyFilter => return self.store(Store::filter(self.current as u16)),
            Step::PhySettingsRest => {
                return self.apply_all(&settings::PHY[settings::PHY_BEFORE_FILTER..]);
            }
            Step::PhyRestart => {
                let done = self.tell_phy(PhyWrite::Restart)?;
                if done {
                    self.restarted_at = self.regs.now();
                    self.rest(RESTART_REST_US);
                }
                return Ok(done);
            }
            Step::PhyRestartDone => return self.wait_for_restart(),
            Step::PhyNoEee => return self.tell_phy(PhyWrite::OfferNoEee),
            Step::PhyOffer10And100 => return self.tell_phy(PhyWrite::Offer10And100),
            Step::PhyOffer1000 => return self.tell_phy(PhyWrite::Offer1000),
            Step::PhyNegotiate => return self.tell_phy(PhyWrite::Negotiate),
        }
        Ok(true)
    }

    fn identify(&mut self) -> Result<(), Error> {
        let xid = version::xid(self.read(Reg::TxConfig)?);
        let version = version::lookup(xid).ok_or(Error::UnknownVersion(xid))?;
        self.version = Some(version);
        Ok(())
    }

    /// Start the reset on the first call, look whether it is done on later
    /// ones.
    fn reset(&mut self) -> Result<bool, Error> {
        let Some(asked_at) = self.asked_at else {
            self.asked_at = Some(self.regs.now());
            self.regs.write(Write::Command(Command::Reset));
            return Ok(false);
        };
        // The clock is read first: a late look at a chip that is done counts
        // as done, and one that is not done had its full time.
        let waited = self.regs.now().saturating_sub(asked_at);
        if self.read(Reg::Command)? as u8 & COMMAND_RESET == 0 {
            return Ok(true);
        }
        if waited > RESET_LIMIT_US {
            return Err(Error::ResetTimeout);
        }
        Ok(false)
    }

    fn read_address(&mut self) -> Result<(), Error> {
        let octets = MacByte::ALL.map(|byte| self.regs.read(Reg::Mac(byte)) as u8);
        if octets == [0xff; 6] {
            // Tells a chip that is gone from one that holds all ones.
            self.read(Reg::TxConfig)?;
        }
        // All ones is a group address too.
        if octets == [0; 6] || octets[0] & 1 != 0 {
            return Err(Error::UnusableAddress);
        }
        self.mac = Some(MacAddress::new(octets));
        Ok(())
    }

    /// With the configuration lock open; closes it.
    fn program(&mut self) {
        self.regs.write(Write::RxMaxSize);
        let (transmit, receive) = self.memory.rings();
        self.regs.write(Write::TxRingHigh(transmit));
        self.regs.write(Write::TxRingLow(transmit));
        self.regs.write(Write::RxRingHigh(receive));
        self.regs.write(Write::RxRingLow(receive));
        self.regs.write(Write::Lock(Lock::Locked));
    }

    /// Leave the chip alone for this long.
    fn rest(&mut self, microseconds: u64) {
        self.rest_until = Some(self.regs.now().saturating_add(microseconds));
    }

    /// `true` when there is nothing to wait for, or no longer.
    fn wait_softly(&mut self, waiting: bool) -> bool {
        let now = self.regs.now();
        let since = *self.asked_at.get_or_insert(now);
        if waiting && now.saturating_sub(since) > SOFT_LIMIT_US {
            self.waits_given_up += 1;
            return true;
        }
        !waiting
    }

    fn wait_for_controller(&mut self, bits: u8) -> Result<bool, Error> {
        let state = self.ask(Place::Direct(Direct::Controller))?;
        let ready = state.is_some_and(|state| state as u8 & bits == bits);
        Ok(self.wait_softly(!ready))
    }

    fn wait_for_restart(&mut self) -> Result<bool, Error> {
        let mut control = None;
        self.ask_phy(PhyRead::Control, |_, value| control = Some(value))?;
        let Some(control) = control else {
            return Ok(false);
        };
        if control & PHY_RESTARTS == 0 {
            return Ok(true);
        }
        if self.regs.now().saturating_sub(self.restarted_at) > RESTART_LIMIT_US {
            return Err(Error::PhyTimeout(self.step));
        }
        self.asked_at = None;
        self.rest(RESTART_REST_US);
        Ok(false)
    }

    fn set_timing(&mut self) -> Result<bool, Error> {
        let Some(count) = self.ask(Place::Phy(Phy::Timing))? else {
            return Ok(false);
        };
        let Some(current) = self.ask(Place::Ocp(Ocp::Rd412))? else {
            return Ok(false);
        };
        match Store::timing(count as u16, current as u16) {
            Some(store) => self.store(store),
            None => Ok(true),
        }
    }

    /// Apply these settings, one piece of one per call. `true` after the last.
    fn apply_all(&mut self, rows: &'static [Setting]) -> Result<bool, Error> {
        if let Some(row) = rows.get(self.row) {
            if self.apply(row)? {
                self.row += 1;
            }
        }
        Ok(self.row >= rows.len())
    }

    /// Work on one setting. `true` when the chip has it.
    fn apply(&mut self, row: &'static Setting) -> Result<bool, Error> {
        self.work_on(row).map_err(|error| match error {
            Error::PhyTimeout(_) => Error::SettingTimeout(row.source),
            other => other,
        })
    }

    fn work_on(&mut self, row: &Setting) -> Result<bool, Error> {
        if self.phase == Phase::Choose {
            if let Place::PhyWord(word) = row.place() {
                if !self.tell_phy(PhyWrite::SelectWord(word))? {
                    return Ok(false);
                }
                self.asked_at = None;
                self.phase = Phase::Read;
                return Ok(false);
            }
            self.phase = Phase::Read;
        }
        if self.phase == Phase::Read {
            if row.needs_current() {
                let Some(current) = self.ask(row.place())? else {
                    return Ok(false);
                };
                self.current = current;
                self.asked_at = None;
            }
            self.phase = Phase::Write;
        }
        if !self.store(row.store(self.current))? {
            return Ok(false);
        }
        self.asked_at = None;
        self.phase = Phase::Choose;
        Ok(true)
    }

    /// Ask for a register of the settings; `None` until the answer is there.
    fn ask(&mut self, place: Place) -> Result<Option<u32>, Error> {
        let ask = Write::Ask(place);
        let value = match place {
            Place::Direct(register) => self.regs.read(Reg::Direct(register)),
            Place::Ocp(_) => {
                self.regs.write(ask);
                self.read(Reg::MacOcp)? & 0xffff
            }
            Place::Extended(_) => {
                let done = self.window(ask, Reg::Extended, WINDOW_FLAG, EXTENDED_LIMIT_US)?;
                if done.is_none() {
                    return Ok(None);
                }
                self.regs.read(Reg::ExtendedValue)
            }
            Place::PciePhy(_) => {
                let limit = PCIE_PHY_LIMIT_US;
                let answer = self.window(ask, Reg::PciePhy, WINDOW_FLAG, limit)?;
                return Ok(answer.map(|answer| answer & 0xffff));
            }
            Place::Phy(_) | Place::PhyWord(_) => {
                let answer = self.window(ask, Reg::PhyOcp, WINDOW_FLAG, PHY_LIMIT_US)?;
                return Ok(answer.map(|answer| answer & 0xffff));
            }
        };
        if let Place::Direct(_) | Place::Extended(_) = place {
            // Nobody says that these cannot hold all ones, so look elsewhere
            // whether the chip is still there.
            if value == u32::MAX || value == 0xff {
                self.read(Reg::TxConfig)?;
            }
        }
        Ok(Some(value))
    }

    /// Send a value to its place. `true` when the chip has taken it.
    fn store(&mut self, store: Store) -> Result<bool, Error> {
        let write = Write::Store(store);
        let (window, limit) = match store.place() {
            Place::Direct(_) | Place::Ocp(_) => {
                self.regs.write(write);
                return Ok(true);
            }
            Place::Extended(_) => {
                if self.asked_at.is_none() {
                    self.regs.write(Write::ExtendedValue(store));
                }
                (Reg::Extended, EXTENDED_LIMIT_US)
            }
            Place::PciePhy(_) => (Reg::PciePhy, PCIE_PHY_LIMIT_US),
            Place::Phy(_) | Place::PhyWord(_) => (Reg::PhyOcp, PHY_LIMIT_US),
        };
        let done = self.window(write, window, 0, limit)?.is_some();
        if done && window == Reg::PciePhy {
            self.rest(PCIE_PHY_REST_US);
        }
        Ok(done)
    }

    fn ask_phy(&mut self, reg: PhyRead, take: impl FnOnce(&mut Self, u16)) -> Result<bool, Error> {
        let request = Write::PhyRead(reg);
        let answer = self.window(request, Reg::PhyOcp, WINDOW_FLAG, PHY_LIMIT_US)?;
        if let Some(value) = answer {
            take(self, value as u16);
        }
        Ok(answer.is_some())
    }

    fn tell_phy(&mut self, op: PhyWrite) -> Result<bool, Error> {
        let answer = self.window(Write::PhyWrite(op), Reg::PhyOcp, 0, PHY_LIMIT_US)?;
        Ok(answer.is_some())
    }

    /// Make the request on the first call, look for the answer on later
    /// ones. It is there when the window's flag equals `done`.
    fn window(
        &mut self,
        request: Write,
        window: Reg,
        done: u32,
        limit: u64,
    ) -> Result<Option<u32>, Error> {
        let Some(asked_at) = self.asked_at else {
            self.asked_at = Some(self.regs.now());
            self.regs.write(request);
            return Ok(None);
        };
        let waited = self.regs.now().saturating_sub(asked_at);
        let answer = self.read(window)?;
        if answer & WINDOW_FLAG == done {
            return Ok(Some(answer));
        }
        if waited > limit {
            return Err(Error::PhyTimeout(self.step));
        }
        Ok(None)
    }

    /// One round of upkeep.
    fn look_after(&mut self) -> Result<(), Error> {
        self.rx_share = 0;
        self.tx_share = 0;
        let now = self.regs.now();
        let events = self.read(Reg::InterruptStatus)? as u16;
        if events != 0 {
            self.regs.write(Write::AcknowledgeInterrupts(events));
        }
        if events & INT_BUS_ERROR != 0 {
            self.regs.write(Write::Command(Command::Stop));
            return Err(Error::BusError);
        }
        if events & (INT_RX_NO_DESCRIPTOR | INT_RX_FIFO_OVERRUN) != 0 {
            self.counters.overruns += 1;
        }
        let due = self
            .link_read_at
            .is_none_or(|at| now.saturating_sub(at) >= LINK_INTERVAL_US);
        if due || events & INT_LINK_CHANGE != 0 {
            self.link_read_at = Some(now);
            self.read_link()?;
        }
        self.reclaim(now);
        self.rx_share = FRAMES_PER_POLL;
        self.tx_share = FRAMES_PER_POLL;
        Ok(())
    }

    fn read_link(&mut self) -> Result<(), Error> {
        let status = self.read(Reg::PhyStatus)? as u8;
        let link = Link::from_phy_status(status).unwrap_or_else(|| {
            self.counters.odd_link += 1;
            Link::Down
        });
        if link != self.link {
            self.counters.link_changes += 1;
            self.link = link;
        }
        Ok(())
    }

    /// Take back transmit entries the chip is done with.
    fn reclaim(&mut self, now: u64) {
        let mut taken = 0;
        while self.tx_pending > self.tx_held && taken < FRAMES_PER_POLL {
            let oldest = self.entry_before(self.tx_pending);
            self.regs
                .to_memory(self.memory.line_of(Ring::Transmit, oldest));
            if self.memory.flags(Ring::Transmit, oldest) & OWN != 0 {
                break;
            }
            self.tx_pending -= 1;
            self.counters.sent += 1;
            taken += 1;
        }
        if taken > 0 {
            // The entries are not reused before the chip's writes to them are
            // seen.
            self.regs.barrier();
        }
        if taken > 0 || self.tx_pending == 0 || self.link == Link::Down {
            self.tx_moved_at = now;
        } else if now.saturating_sub(self.tx_moved_at) >= STALL_US {
            self.counters.stalls += 1;
            self.tx_moved_at = now;
        }
        if !self.hand_over() && self.tx_pending > self.tx_held {
            // The chip can miss a request that comes soon after another.
            // main.c:4564
            self.regs.write(Write::TxPoll);
        }
    }

    /// Length of a good frame without its check bytes, or `None` after
    /// counting why it is dropped.
    fn check_received(&mut self, flags: u32) -> Option<usize> {
        let length = (flags & LENGTH) as usize;
        let c = &mut self.counters;
        let cause = if flags & RX_CHECKSUM != 0 {
            &mut c.bad_checksum
        } else if flags & (RX_TOO_LONG | RX_RUNT) != 0 {
            &mut c.bad_length
        } else if flags & RX_ERROR != 0 {
            &mut c.other_error
        } else if flags & (FIRST | LAST) != FIRST | LAST {
            &mut c.split
        } else if length > MAX_FRAME + CHECK_BYTES {
            &mut c.too_long
        } else if length < MIN_FRAME + CHECK_BYTES {
            &mut c.too_short
        } else {
            return Some(length - CHECK_BYTES);
        };
        *cause += 1;
        None
    }

    /// Hand the four receive entries of a line to the chip, rewritten in
    /// full. All four must be ours. Their buffers must not be read any more:
    /// past the barrier they may be the chip's. The first one changes owner
    /// last, for the reason given in [`Self::hand_over`].
    fn give_line_to_receiver(&mut self, index: usize) {
        let first = index - index % LINE_ENTRIES;
        for index in first..first + LINE_ENTRIES {
            self.memory.set_address(Ring::Receive, index);
        }
        self.regs.barrier();
        for index in (first..first + LINE_ENTRIES).rev() {
            self.memory
                .set_flags(Ring::Receive, index, OWN | BUFFER_SIZE as u32);
        }
        self.regs
            .to_memory(self.memory.line_of(Ring::Receive, first));
    }
}

const _: () = assert!(MAX_FRAME + CHECK_BYTES <= BUFFER_SIZE);
