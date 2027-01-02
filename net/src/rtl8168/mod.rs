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
//!   operation that changes something stored in the chip.
//!
//! Use: poll until [`Progress::NeedsBusMaster`], switch bus mastering on,
//! call [`Rtl8168::bus_mastering_is_on`], and go on polling. After each poll
//! take frames with [`Rtl8168::receive`] and send with [`Rtl8168::send`].
//! Once it is running, the driver can go into a `netif::Interface` instead: it
//! is a [`NetworkDevice`](crate::NetworkDevice).
//!
//! Not finished: the start-up settings of the chip on the board (task 3.7).
//! Until they are in, [`Rtl8168::new`] refuses every chip.

use core::fmt;

mod device;
pub mod memory;
#[cfg(not(any(target_os = "none", target_os = "uefi")))]
pub mod model;
pub mod regs;
pub mod status;
#[cfg(test)]
mod tests;
pub mod version;

use memory::{DmaBlock, Ring, BUFFER_SIZE, FIRST, LAST, LENGTH, OWN, RING_ENTRIES};
use regs::{
    CPlus, Command, Lock, MacByte, PhyRead, PhyWrite, PowerSavingOff, Reg, Registers, Write,
    COMMAND_RESET, INT_LINK_CHANGE, INT_RX_FIFO_OVERRUN, INT_RX_NO_DESCRIPTOR, PHY_OCP_FLAG,
};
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
const LINK_INTERVAL_US: u64 = 1_000_000;
const STALL_US: u64 = 1_000_000;

/// Error bits of a receive descriptor. main.c:372
const RX_ERROR: u32 = 1 << 21;
const RX_TOO_LONG: u32 = 1 << 22;
const RX_RUNT: u32 = 1 << 20;
const RX_CHECKSUM: u32 = 1 << 19;

/// Start-up, in order. Each poll does one of them or finds it still waiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Identify,
    ReadVariant,
    Stop,
    Reset,
    ReadAddress,
    SetUpRings,
    Program,
    PhyIdHigh,
    PhyIdLow,
    PhySelectPatchWord,
    PhyPatchWord,
    PhyPowerSaving,
    PhyPowerSavingOff,
    PhyNoEee,
    PhyOffer10And100,
    PhyOffer1000,
    PhyNegotiate,
    /// Waiting for [`Rtl8168::bus_mastering_is_on`].
    BusMaster,
    Enable,
    Running,
}

impl Step {
    const fn next(self) -> Self {
        match self {
            Step::Identify => Step::ReadVariant,
            Step::ReadVariant => Step::Stop,
            Step::Stop => Step::Reset,
            Step::Reset => Step::ReadAddress,
            Step::ReadAddress => Step::SetUpRings,
            Step::SetUpRings => Step::Program,
            // Task 3.7 puts the version's settings here.
            Step::Program => Step::PhyIdHigh,
            Step::PhyIdHigh => Step::PhyIdLow,
            Step::PhyIdLow => Step::PhySelectPatchWord,
            Step::PhySelectPatchWord => Step::PhyPatchWord,
            // And its PHY settings here.
            Step::PhyPatchWord => Step::PhyPowerSaving,
            Step::PhyPowerSaving => Step::PhyPowerSavingOff,
            Step::PhyPowerSavingOff => Step::PhyNoEee,
            Step::PhyNoEee => Step::PhyOffer10And100,
            Step::PhyOffer10And100 => Step::PhyOffer1000,
            Step::PhyOffer1000 => Step::PhyNegotiate,
            Step::PhyNegotiate => Step::BusMaster,
            Step::BusMaster => Step::Enable,
            Step::Enable | Step::Running => Step::Running,
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Step::Identify => "reading the chip version",
            Step::ReadVariant => "reading the chip variant",
            Step::Stop => "stopping the chip",
            Step::Reset => "resetting the chip",
            Step::ReadAddress => "reading the MAC address",
            Step::SetUpRings => "setting up the rings",
            Step::Program => "programming the chip",
            Step::PhyIdHigh | Step::PhyIdLow => "reading the PHY's ID",
            Step::PhySelectPatchWord | Step::PhyPatchWord => "reading the PHY's patch word",
            Step::PhyPowerSaving | Step::PhyPowerSavingOff => "switching PHY power saving off",
            Step::PhyNoEee => "switching EEE off",
            Step::PhyOffer10And100 | Step::PhyOffer1000 => "offering link speeds",
            Step::PhyNegotiate => "starting negotiation",
            Step::BusMaster => "waiting for bus mastering",
            Step::Enable => "enabling traffic",
            Step::Running => "running",
        })
    }
}

/// Why the driver gave up. It stays stopped; polling it again repeats this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A register read as all ones.
    DeviceGone,
    /// The version number is in no table. Nothing was written to the chip.
    UnknownVersion(u16),
    /// The chip is known, its settings are not. Nothing was written to it.
    SettingsMissing(&'static str),
    /// The chip did not finish its reset. Its traffic is off.
    ResetTimeout,
    /// The address read is all zeros, all ones or a group address.
    UnusableAddress,
    /// The PHY did not answer during this step.
    PhyTimeout(Step),
    /// The PHY's ID is not one of Realtek's internal PHYs.
    UnknownPhy(u32),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::DeviceGone => f.write_str("the chip does not answer"),
            Error::UnknownVersion(xid) => write!(f, "unknown chip version {xid:#05x}"),
            Error::SettingsMissing(name) => write!(f, "no start-up settings for {name} yet"),
            Error::ResetTimeout => f.write_str("the chip did not finish its reset"),
            Error::UnusableAddress => f.write_str("the chip holds no usable MAC address"),
            Error::PhyTimeout(step) => write!(f, "the PHY did not answer while {step}"),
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

/// The driver for one chip.
pub struct Rtl8168<R: Registers> {
    regs: R,
    memory: DmaBlock,
    /// Go on without the version's settings. Only the model's driver has this
    /// set ([`model::Model::driver`]); nothing outside this module can.
    settings_waived: bool,
    step: Step,
    failure: Option<Error>,
    /// When the request we are waiting for was made.
    asked_at: Option<u64>,
    bus_master: bool,

    version: Option<&'static ChipVersion>,
    variant: Option<u8>,
    mac: Option<MacAddress>,
    phy_id_high: u16,
    power_saving: u16,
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
    /// When the chip last took a frame, or had nothing to take.
    tx_moved_at: u64,
    rx_share: usize,
    tx_share: usize,
}

impl<R: Registers> Rtl8168<R> {
    /// A driver that has not touched the chip yet. It refuses chips whose
    /// start-up settings are missing.
    pub fn new(regs: R, memory: DmaBlock) -> Self {
        Self {
            regs,
            memory,
            settings_waived: false,
            step: Step::Identify,
            failure: None,
            asked_at: None,
            bus_master: false,
            version: None,
            variant: None,
            mac: None,
            phy_id_high: 0,
            power_saving: 0,
            patch: None,
            link: Link::Down,
            link_read_at: None,
            counters: Counters::default(),
            rx_next: 0,
            tx_next: 0,
            tx_pending: 0,
            tx_moved_at: 0,
            rx_share: 0,
            tx_share: 0,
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

    /// The chip's address, once read.
    pub fn mac_address(&self) -> Option<MacAddress> {
        self.mac
    }

    /// The link as last read, at most a second before the last poll.
    pub fn link(&self) -> Link {
        self.link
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
                self.memory.copy_out(index, frame);
            }
            self.give_to_receiver(index);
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
        let flags = FIRST | LAST | length as u32;
        self.memory.copy_in(index, frame, MIN_FRAME);
        self.memory.set_address(Ring::Transmit, index);
        self.memory.set_flags(Ring::Transmit, index, flags);
        // The chip may look at the entry the moment it owns it.
        self.regs.barrier();
        self.memory.set_flags(Ring::Transmit, index, flags | OWN);
        self.regs.barrier();
        self.regs.write(Write::TxPoll);
        self.tx_next = (index + 1) % RING_ENTRIES;
        self.tx_pending += 1;
        self.tx_share -= 1;
        Ok(())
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
        if self.do_step()? {
            self.asked_at = None;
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
                self.regs.write(Write::SelectVariant);
                // The value is in the low half; the top byte of that names
                // the variant.
                self.variant = Some((self.read(Reg::MacOcp)? >> 8) as u8);
            }
            Step::Stop => {
                self.regs.write(Write::MaskInterrupts);
                let pending = self.read(Reg::InterruptStatus)? as u16;
                self.regs.write(Write::AcknowledgeInterrupts(pending));
                self.regs.write(Write::Command(Command::Stop));
            }
            Step::Reset => return self.reset(),
            Step::ReadAddress => self.read_address()?,
            Step::SetUpRings => {
                for index in 0..RING_ENTRIES {
                    self.memory.set_address(Ring::Transmit, index);
                    self.memory.set_flags(Ring::Transmit, index, 0);
                    self.give_to_receiver(index);
                }
                self.regs.barrier();
            }
            Step::Program => self.program()?,
            Step::BusMaster => return Ok(self.bus_master),
            Step::Enable => {
                self.tx_moved_at = self.regs.now();
                self.regs.write(Write::Command(Command::Run));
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
            Step::PhyPowerSaving => {
                return self.ask_phy(PhyRead::PowerSaving, |d, v| d.power_saving = v);
            }
            Step::PhyPowerSavingOff => {
                let value = PowerSavingOff::from_current(self.power_saving);
                return self.tell_phy(PhyWrite::PowerSavingOff(value));
            }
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
        if !version.settings_known && !self.settings_waived {
            return Err(Error::SettingsMissing(version.name));
        }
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

    fn program(&mut self) -> Result<(), Error> {
        let c_plus = CPlus::from_current(self.read(Reg::CPlus)? as u16);
        self.regs.write(Write::Lock(Lock::ConfigurationUnlocked));
        self.regs.write(Write::RxMaxSize);
        self.regs.write(Write::TxMaxSize);
        let (transmit, receive) = self.memory.rings();
        self.regs.write(Write::TxRingHigh(transmit));
        self.regs.write(Write::TxRingLow(transmit));
        self.regs.write(Write::RxRingHigh(receive));
        self.regs.write(Write::RxRingLow(receive));
        self.regs.write(Write::CPlus(c_plus));
        self.regs.write(Write::AllGroupsLow);
        self.regs.write(Write::AllGroupsHigh);
        self.regs.write(Write::RxConfig);
        self.regs.write(Write::TxConfig);
        self.regs.write(Write::Lock(Lock::Locked));
        Ok(())
    }

    fn ask_phy(&mut self, reg: PhyRead, take: impl FnOnce(&mut Self, u16)) -> Result<bool, Error> {
        let answer = self.phy_access(Write::PhyRead(reg), PHY_OCP_FLAG)?;
        if let Some(value) = answer {
            take(self, value);
        }
        Ok(answer.is_some())
    }

    fn tell_phy(&mut self, op: PhyWrite) -> Result<bool, Error> {
        Ok(self.phy_access(Write::PhyWrite(op), 0)?.is_some())
    }

    /// Make the request on the first call, look for the answer on later
    /// ones. It is there when the flag bit equals `done`.
    fn phy_access(&mut self, request: Write, done: u32) -> Result<Option<u16>, Error> {
        let Some(asked_at) = self.asked_at else {
            self.asked_at = Some(self.regs.now());
            self.regs.write(request);
            return Ok(None);
        };
        let waited = self.regs.now().saturating_sub(asked_at);
        let answer = self.read(Reg::PhyOcp)?;
        if answer & PHY_OCP_FLAG == done {
            return Ok(Some(answer as u16));
        }
        if waited > PHY_LIMIT_US {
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
        while self.tx_pending > 0 && taken < FRAMES_PER_POLL {
            let oldest = (self.tx_next + RING_ENTRIES - self.tx_pending) % RING_ENTRIES;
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
        if self.tx_pending > 0 {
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

    /// Hand a receive entry to the chip, rewritten in full. The buffer must
    /// not be read any more: past the barrier it may be the chip's.
    fn give_to_receiver(&mut self, index: usize) {
        self.memory.set_address(Ring::Receive, index);
        self.regs.barrier();
        self.memory
            .set_flags(Ring::Receive, index, OWN | BUFFER_SIZE as u32);
    }
}

const _: () = assert!(MAX_FRAME + CHECK_BYTES <= BUFFER_SIZE);
