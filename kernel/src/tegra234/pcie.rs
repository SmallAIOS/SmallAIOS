// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The PCIe port that the Orin NX's network chip is on: its numbers, a reader
//! for its configuration space, and the decisions whether anything behind it
//! may be read (OpenSpec `orin-ethernet-rtl8168-v1`, design D1 and D4).
//!
//! No register access here. The reader asks [`Ecam`] for 32 bits at an offset,
//! so all of it is tested on a PC. There is no way to write, except in
//! `orin-net` builds: [`Grant`] is all that can be written there.
//!
//! Where the numbers are from, as facts and not as code:
//! - `tegra234.dtsi`, `tegra234-clock.h`, `tegra234-powergate.h` and
//!   `bpmp-abi.h` of Linux v6.12: the port's addresses, clock, power domain.
//! - `pci_regs.h` of Linux v6.12: layout of configuration space.
//! - `PcieControllerPrivate.h` and `PcieControllerDxe.c` of NVIDIA's
//!   BSD-licensed `edk2-nvidia` r36.4.5: the port's control block.
//! - `r8169_main.c` of Linux v6.12: the few registers of the chip.
//! - `arm-smmu.h` of Linux v6.12: the SMMU's global control register.

#[cfg(feature = "orin-net")]
use core::sync::atomic::{AtomicU64, Ordering};

// ─── The port ────────────────────────────────────────────────────────────────

/// `TEGRA234_CLK_PEX2_C8_CORE`.
pub const CLK_PORT: u32 = 172;
/// `TEGRA234_POWER_DOMAIN_PCIEX4CA`.
pub const PG_DOMAIN_PORT: u32 = 13;
/// `linux,pci-domain` of `pcie@140a0000`; UEFI calls it the segment.
pub const SEGMENT: u32 = 8;
/// Control block ("appl").
pub const CONTROL: u64 = 0x140A_0000;
/// Configuration space of everything behind the port (ECAM), and its place
/// among the entries of the node's `reg`.
pub const ECAM: u64 = 0x35_3000_0000;
pub const ECAM_REG_INDEX: usize = 4;
/// The SMMU the port's memory traffic goes through (`smmu_niso1`).
pub const SMMU: u64 = 0x0800_0000;
/// Where device memory appears to the CPU and on the bus.
pub const WINDOW: Window = Window {
    cpu: 0x35_2800_0000,
    bus: 0x4000_0000,
    size: 0x0800_0000,
};

/// `PG_STATE_ON`.
const PG_STATE_ON: u32 = 1;

/// What the power controller's answers say about the port. Its registers may
/// be read only if it is `On`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortPower {
    On,
    /// With the reason.
    Off(&'static str),
    /// An answer is missing or not one we know. Says nothing about the port.
    Unknown,
}

/// From the state of the power domain and of the clock, `None` where there
/// was no answer.
///
/// Both answers say what was last asked for, not what is measured, and
/// neither says anything about the port's two resets.
pub const fn port_power(power: Option<u32>, clock: Option<u32>) -> PortPower {
    match (power, clock) {
        (Some(0), _) => PortPower::Off("its power domain is off"),
        // "Value 0 is disabled, all other values indicate enabled."
        (_, Some(0)) => PortPower::Off("its clock is off"),
        (Some(PG_STATE_ON), Some(_)) => PortPower::On,
        _ => PortPower::Unknown,
    }
}

/// Offsets in the control block. UEFI and Linux read them while the port
/// runs, so reading has no side effect that disturbs them.
pub const CONTROL_LINK_STATUS: u64 = 0xCC;
pub const CONTROL_DEBUG: u64 = 0xD0;
pub const CONTROL_ECAM_LOW: u64 = 0x150;
pub const CONTROL_ECAM_HIGH: u64 = 0x154;
pub const CONTROL_ECAM_CONFIG: u64 = 0x158;

/// `APPL_LINK_STATUS_RDLH_LINK_UP`.
pub const fn control_says_link_up(link_status: u32) -> bool {
    link_status & 1 != 0
}

/// `APPL_DEBUG_LTSSM_STATE`: where link training is. 0x11 is "link runs".
pub const fn training_state(debug: u32) -> u32 {
    debug >> 3 & 0x3F
}

/// Whether the control block still sends ECAM accesses to configuration
/// space. After a reset it would not, and nobody knows what answers then.
pub const fn is_ecam_on(low: u32, high: u32, config: u32, wanted: u64) -> bool {
    config >> 31 != 0 && (high as u64) << 32 | low as u64 == wanted
}

/// What the SMMU does with traffic that no entry of it mentions.
pub const fn smmu_mode(control: u32) -> &'static str {
    const CLIENTPD: u32 = 1 << 0;
    const USFCFG: u32 = 1 << 10;
    if control == u32::MAX {
        "reads all ones, not to be trusted"
    } else if control & CLIENTPD != 0 {
        "switched off, all traffic passes"
    } else if control & USFCFG != 0 {
        "on, unknown streams are BLOCKED"
    } else {
        "on, unknown streams pass"
    }
}

// ─── Configuration space ─────────────────────────────────────────────────────

/// Bytes of configuration space each function has.
const SPACE: u32 = 4096;

/// Reads 32 bits at an offset from the start of ECAM. Nothing else exists.
pub trait Ecam {
    type Error;
    fn read(&mut self, offset: u32) -> Result<u32, Self::Error>;
}

/// Bus, device and function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function(pub u8, pub u8, pub u8);

/// The port itself.
pub const PORT: Function = Function(0, 0, 0);
/// The one device behind it.
pub const CHIP: Function = Function(1, 0, 0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError<E> {
    /// Not the port or its device, or not inside its 4 KiB. Nothing was read.
    Refused,
    /// The read itself failed.
    Failed(E),
}

/// Configuration space of the port and its one device.
pub struct Space<A>(pub A);

/// The first 64 bytes, as far as they matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub vendor: u16,
    pub device: u16,
    pub command: u16,
    pub status: u16,
    /// Class, subclass and programming interface.
    pub class: u32,
    pub revision: u8,
    /// 0 for a device, 1 for a bridge.
    pub kind: u8,
    /// Address registers: six, or two in a bridge and zeros.
    pub addresses: [u32; 6],
    /// Own bus, bus behind, last bus behind. Zeros in a device.
    pub buses: [u8; 3],
    /// Memory that a bridge passes on, as its register has it: first and last
    /// address in units of 64 KiB. Zero in a device.
    pub forwards: u32,
}

const COMMAND_MEMORY: u16 = 1 << 1;
const COMMAND_MASTER: u16 = 1 << 2;
const STATUS_LIST: u16 = 1 << 4;

impl Header {
    pub const fn is_memory_on(&self) -> bool {
        self.command & COMMAND_MEMORY != 0
    }

    /// Whether it may write to memory by itself.
    pub const fn is_master(&self) -> bool {
        self.command & COMMAND_MASTER != 0
    }

    /// Whether a bridge passes accesses to all of this range on.
    const fn passes(&self, address: u64, size: u64) -> bool {
        let first = ((self.forwards & 0xFFF0) as u64) << 16;
        let last = (self.forwards & 0xFFF0_0000) as u64 | 0xF_FFFF;
        address >= first && address + (size - 1) <= last
    }
}

/// What an address register holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Unused,
    Ports(u32),
    Memory {
        address: u64,
        wide: bool,
        prefetchable: bool,
    },
    /// The upper half of the one before.
    Upper,
}

/// Take the address registers apart.
pub fn regions(registers: &[u32; 6]) -> [Region; 6] {
    let mut out = [Region::Unused; 6];
    let mut i = 0;
    while i < 6 {
        let low = registers[i];
        if low & 1 != 0 {
            out[i] = Region::Ports(low & !0b11);
        } else {
            let wide = low >> 1 & 0b11 == 0b10 && i < 5;
            let high = if wide { registers[i + 1] } else { 0 };
            let address = (high as u64) << 32 | (low & !0xF) as u64;
            if address != 0 {
                out[i] = Region::Memory {
                    address,
                    wide,
                    prefetchable: low & 0b1000 != 0,
                };
            }
            if wide {
                out[i + 1] = Region::Upper;
                i += 1;
            }
        }
        i += 1;
    }
    out
}

/// Capability numbers.
pub const CAP_POWER: u16 = 0x01;
pub const CAP_MSI: u16 = 0x05;
pub const CAP_EXPRESS: u16 = 0x10;
pub const CAP_MSIX: u16 = 0x11;

/// The most entries a list may have. A list in the first 256 bytes has no
/// room for more than these; real extended lists are shorter as well.
pub const MOST: usize = 48;

/// A capability: its number, where it is, and its first 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    pub id: u16,
    pub offset: u16,
    pub first: u32,
}

/// Why a list cannot be right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Malformed {
    Loops,
    /// An entry where no entry can be.
    Outside,
    TooLong,
}

impl Malformed {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Loops => "it loops",
            Self::Outside => "it leaves its area",
            Self::TooLong => "it does not end",
        }
    }
}

/// The entries up to the end, or up to the first that cannot be right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    entries: [Capability; MOST],
    count: usize,
    pub malformed: Option<Malformed>,
}

impl Capabilities {
    const EMPTY: Self = Self {
        entries: [Capability {
            id: 0,
            offset: 0,
            first: 0,
        }; MOST],
        count: 0,
        malformed: None,
    };

    pub fn entries(&self) -> &[Capability] {
        &self.entries[..self.count]
    }

    /// `None` for a malformed list, even if the entry was seen.
    pub fn find(&self, id: u16) -> Option<Capability> {
        if self.malformed.is_some() {
            return None;
        }
        self.entries().iter().copied().find(|entry| entry.id == id)
    }

    /// Note an entry. Returns whether the walk may go on.
    fn add(&mut self, entry: Capability) -> bool {
        // Linear, which is fine for at most 48.
        if self.entries().iter().any(|e| e.offset == entry.offset) {
            self.malformed = Some(Malformed::Loops);
        } else if let Some(slot) = self.entries.get_mut(self.count) {
            *slot = entry;
            self.count += 1;
        } else {
            self.malformed = Some(Malformed::TooLong);
        }
        self.malformed.is_none()
    }
}

/// State of the link below a port, or above a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    /// 1 for 2.5 GT/s, 2 for 5, and so on.
    pub speed: u8,
    pub lanes: u8,
    /// The same, at best.
    pub best_speed: u8,
    pub best_lanes: u8,
    /// Meaningful in a port that `reports` it only.
    pub active: bool,
    pub reports: bool,
    pub training: bool,
}

impl<A: Ecam> Space<A> {
    /// The 32 bits at `offset`. Refuses everything but the port, its one
    /// device and their 4 KiB.
    pub fn read(&mut self, function: Function, offset: u32) -> Result<u32, ReadError<A::Error>> {
        if !matches!(function, PORT | CHIP) || offset >= SPACE || !offset.is_multiple_of(4) {
            return Err(ReadError::Refused);
        }
        let start = (function.0 as u32) << 20;
        self.0.read(start + offset).map_err(ReadError::Failed)
    }

    /// `None` if nobody answers: then all bits are ones.
    pub fn header(&mut self, function: Function) -> Result<Option<Header>, ReadError<A::Error>> {
        let ids = self.read(function, 0x00)?;
        if ids as u16 == 0xFFFF {
            return Ok(None);
        }
        let state = self.read(function, 0x04)?;
        let class = self.read(function, 0x08)?;
        let kind = (self.read(function, 0x0C)? >> 16) as u8 & 0x7F;
        let mut header = Header {
            vendor: ids as u16,
            device: (ids >> 16) as u16,
            command: state as u16,
            status: (state >> 16) as u16,
            class: class >> 8,
            revision: class as u8,
            kind,
            addresses: [0; 6],
            buses: [0; 3],
            forwards: 0,
        };
        let registers = match kind {
            0 => 6,
            1 => 2,
            _ => 0,
        };
        for (i, register) in header.addresses.iter_mut().take(registers).enumerate() {
            *register = self.read(function, 0x10 + 4 * i as u32)?;
        }
        if kind == 1 {
            let [own, behind, last, _] = self.read(function, 0x18)?.to_le_bytes();
            header.buses = [own, behind, last];
            header.forwards = self.read(function, 0x20)?;
        }
        Ok(Some(header))
    }

    /// The list in the first 256 bytes.
    pub fn capabilities(
        &mut self,
        function: Function,
        header: &Header,
    ) -> Result<Capabilities, ReadError<A::Error>> {
        let mut list = Capabilities::EMPTY;
        if header.status & STATUS_LIST == 0 || header.kind > 1 {
            return Ok(list);
        }
        // The two lowest bits are reserved.
        let mut next = self.read(function, 0x34)? & 0xFC;
        while next != 0 {
            if next < 0x40 {
                list.malformed = Some(Malformed::Outside);
                break;
            }
            let first = self.read(function, next)?;
            if !list.add(Capability {
                id: first as u16 & 0xFF,
                offset: next as u16,
                first,
            }) {
                break;
            }
            next = first >> 8 & 0xFC;
        }
        Ok(list)
    }

    /// The list in the other 3,840 bytes, which only PCI Express devices
    /// have. Reads each entry's first 32 bits and never its contents: one
    /// kind holds a serial number.
    pub fn extended(&mut self, function: Function) -> Result<Capabilities, ReadError<A::Error>> {
        let mut list = Capabilities::EMPTY;
        let mut next = 0x100;
        loop {
            let first = self.read(function, next)?;
            // No list at all.
            if next == 0x100 && matches!(first, 0 | u32::MAX) {
                break;
            }
            if !list.add(Capability {
                id: first as u16,
                offset: next as u16,
                first,
            }) {
                break;
            }
            next = first >> 20 & 0xFFC;
            if next == 0 {
                break;
            }
            if next < 0x100 {
                list.malformed = Some(Malformed::Outside);
                break;
            }
        }
        Ok(list)
    }

    /// `None` if it has no PCI Express capability, or not a whole one.
    pub fn link(
        &mut self,
        function: Function,
        list: &Capabilities,
    ) -> Result<Option<Link>, ReadError<A::Error>> {
        const LAST: u16 = 0x10;
        let Some(express) = list.find(CAP_EXPRESS) else {
            return Ok(None);
        };
        if express.offset + LAST + 4 > 0x100 {
            return Ok(None);
        }
        let best = self.read(function, express.offset as u32 + 0x0C)?;
        // The upper half is the status register.
        let now = self.read(function, (express.offset + LAST) as u32)? >> 16;
        Ok(Some(Link {
            speed: now as u8 & 0xF,
            lanes: (now >> 4) as u8 & 0x3F,
            best_speed: best as u8 & 0xF,
            best_lanes: (best >> 4) as u8 & 0x3F,
            active: now & 1 << 13 != 0,
            reports: best & 1 << 20 != 0,
            training: now & 1 << 11 != 0,
        }))
    }

    /// Whether the link may go to sleep by itself (ASPM, bits 0 and 1 of the
    /// link's control register) or stop its clock (bit 8). `None` if there is
    /// no PCI Express capability.
    #[cfg(feature = "orin-net")]
    pub fn link_may_sleep(
        &mut self,
        function: Function,
        list: &Capabilities,
    ) -> Result<Option<bool>, ReadError<A::Error>> {
        let Some(express) = list.find(CAP_EXPRESS).filter(|cap| cap.offset <= 0xEC) else {
            return Ok(None);
        };
        let control = self.read(function, express.offset as u32 + 0x10)?;
        Ok(Some(control & 0x103 != 0))
    }

    /// The power state, 0 to 3. `None` if the device does not say.
    pub fn power_state(
        &mut self,
        function: Function,
        list: &Capabilities,
    ) -> Result<Option<u8>, ReadError<A::Error>> {
        let Some(power) = list.find(CAP_POWER).filter(|cap| cap.offset <= 0xF8) else {
            return Ok(None);
        };
        Ok(Some(
            self.read(function, power.offset as u32 + 4)? as u8 & 0b11,
        ))
    }
}

// ─── What a driver may change ────────────────────────────────────────────────

/// What the chip is allowed, in its PCI command register. The only two values
/// that can be written to configuration space.
#[cfg(feature = "orin-net")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    /// It answers when asked. It may not read or write memory by itself.
    Registers,
    /// And it may (bus mastering).
    RegistersAndMemory,
}

#[cfg(feature = "orin-net")]
impl Grant {
    /// The command register's new value, in the lower half. The upper half is
    /// the status register, where writing a one clears a bit: all zeros, so
    /// that nothing there changes. Its old-style interrupt stays off.
    const fn value(self) -> u32 {
        const NO_INTERRUPT: u16 = 1 << 10;
        let command = COMMAND_MEMORY | NO_INTERRUPT;
        match self {
            Self::Registers => command as u32,
            Self::RegistersAndMemory => (command | COMMAND_MASTER) as u32,
        }
    }
}

/// Writes 32 bits at an offset from the start of ECAM. For [`Space::grant`].
#[cfg(feature = "orin-net")]
pub trait EcamWrite: Ecam {
    fn write(&mut self, offset: u32, value: u32) -> Result<(), Self::Error>;
}

/// Bits of the status register that say that an access of the chip failed, or
/// one to it: a bad transfer, and each kind of refusal.
#[cfg(feature = "orin-net")]
const STATUS_REFUSED: u16 = 0xF900;

/// What the chip's command and status registers say.
#[cfg(feature = "orin-net")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct State {
    command: u16,
    status: u16,
}

#[cfg(feature = "orin-net")]
impl State {
    /// Whether the chip's command is this one. An answer of all ones is none:
    /// that is how the bus says that nobody is there.
    pub const fn is(self, grant: Grant) -> bool {
        const BOTH: u16 = COMMAND_MEMORY | COMMAND_MASTER;
        self.command != u16::MAX && self.command & BOTH == grant.value() as u16 & BOTH
    }

    /// Whether an access was refused since `before`.
    pub const fn was_refused_since(self, before: Self) -> bool {
        self.status & !before.status & STATUS_REFUSED != 0
    }
}

#[cfg(feature = "orin-net")]
impl<A: EcamWrite> Space<A> {
    /// Set what the chip may do. Look with [`Self::state`] whether it took it.
    pub fn grant(&mut self, grant: Grant) -> Result<(), A::Error> {
        self.0.write(COMMAND_OF_CHIP, grant.value())
    }

    pub fn state(&mut self) -> Result<State, ReadError<A::Error>> {
        let both = self.read(CHIP, 0x04)?;
        Ok(State {
            command: both as u16,
            status: (both >> 16) as u16,
        })
    }
}

/// Whether the driver may start with what [`Space::link_may_sleep`] found.
/// Linux switches the link's energy saving off before it touches the PCIe side
/// of the chip. This kernel has no write for it, so it must be off, and "not
/// known" is not "off". `has_none` is for QEMU's stand-in alone, a chip older
/// than PCI Express: it has no such thing to switch.
#[cfg(feature = "orin-net")]
pub const fn stays_awake(may_sleep: Option<bool>, has_none: bool) -> Result<(), &'static str> {
    match may_sleep {
        Some(false) => Ok(()),
        None if has_none => Ok(()),
        Some(true) => Err("the PCIe link may go to sleep by itself"),
        None => Err("it is not known that the PCIe link stays awake"),
    }
}

/// The last thing a kernel does to the chip when it ends by a fatal error:
/// one write, [`Grant::Registers`], without a lock and without asking whether
/// it helped. Whoever takes it first does it; there is no second time, so an
/// error in it cannot come back here.
#[cfg(feature = "orin-net")]
pub struct LastWrite(AtomicU64);

#[cfg(feature = "orin-net")]
impl LastWrite {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// From now on there is something to do. `ecam` is where the CPU finds
    /// configuration space.
    pub fn arm(&self, ecam: u64) {
        self.0
            .store(ecam + COMMAND_OF_CHIP as u64, Ordering::Release);
    }

    /// Where to write what, once.
    pub fn take(&self) -> Option<(u64, u32)> {
        match self.0.swap(0, Ordering::AcqRel) {
            0 => None,
            at => Some((at, Grant::Registers.value())),
        }
    }
}

#[cfg(feature = "orin-net")]
impl Default for LastWrite {
    fn default() -> Self {
        Self::new()
    }
}

/// The one place in configuration space that may be written.
#[cfg(feature = "orin-net")]
const COMMAND_OF_CHIP: u32 = (CHIP.0 as u32) << 20 | 0x04;

// ─── Is it the chip, and may its registers be read? ──────────────────────────

/// A window through which the CPU sees device memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub cpu: u64,
    pub bus: u64,
    pub size: u64,
}

impl Window {
    const fn holds(&self, address: u64, size: u64) -> bool {
        address >= self.bus && size <= self.size && address - self.bus <= self.size - size
    }

    /// Where the CPU finds a bus address. `None` outside the window.
    pub const fn to_cpu(&self, address: u64) -> Option<u64> {
        if self.holds(address, 1) {
            Some(self.cpu + (address - self.bus))
        } else {
            None
        }
    }
}

/// A chip this kernel knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub vendor: u16,
    pub device: u16,
    /// Number and size of each memory region. Read from the board's chip
    /// under Linux; asking the chip itself would mean writing to it.
    pub memory: &'static [(usize, u64)],
    /// Which of these holds the registers.
    pub registers: usize,
}

/// The board's: Realtek `10ec:8168`.
pub const RTL8168: Model = Model {
    vendor: 0x10EC,
    device: 0x8168,
    memory: &[(2, 0x1000), (4, 0x4000)],
    registers: 2,
};

/// Class of an Ethernet controller.
const ETHERNET: u32 = 0x02_0000;

/// Why the device is left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    OtherDevice,
    OtherClass,
    LinkDown,
    /// The port does not say whether its link is active.
    LinkUnknown,
    /// The port's bus numbers do not lead to the device.
    NotRouted,
    /// A region has no address, or is no memory.
    NoRegion(usize),
    RegionOutside(usize),
    RegionsOverlap,
    PortMemoryOff,
    MemoryOff,
    /// The port does not pass accesses to the region on.
    NotForwarded(usize),
    /// Asleep: its registers would not answer.
    Asleep,
}

impl Problem {
    pub const fn name(self) -> &'static str {
        match self {
            Self::OtherDevice => "not the chip this kernel knows",
            Self::OtherClass => "not an Ethernet controller",
            Self::LinkDown => "the port says its link is not active",
            Self::LinkUnknown => "the port does not say whether its link is active",
            Self::NotRouted => "the port's bus numbers do not lead to it",
            Self::NoRegion(_) => "a memory region has no address",
            Self::RegionOutside(_) => "a memory region is outside the port's window",
            Self::RegionsOverlap => "its memory regions overlap",
            Self::PortMemoryOff => "memory access is off in the port",
            Self::MemoryOff => "memory access is off in the chip",
            Self::NotForwarded(_) => "the port does not pass on a memory region",
            Self::Asleep => "the chip is in a power-saving state",
        }
    }
}

/// Whether the device behind the port may be asked at all.
pub const fn may_read_device(port: &Header, link: Option<Link>) -> Result<(), Problem> {
    match link {
        Some(link) if !link.reports => return Err(Problem::LinkUnknown),
        Some(link) if !link.active => return Err(Problem::LinkDown),
        Some(_) => {}
        None => return Err(Problem::LinkUnknown),
    }
    if port.kind != 1 || port.buses[0] != PORT.0 || port.buses[1] != CHIP.0 {
        return Err(Problem::NotRouted);
    }
    Ok(())
}

/// Whether it is the chip, with its regions where the port's window is.
/// Returns where the CPU finds its registers.
pub fn identify(chip: &Header, model: &Model, window: &Window) -> Result<u64, Problem> {
    if (chip.vendor, chip.device) != (model.vendor, model.device) {
        return Err(Problem::OtherDevice);
    }
    if chip.class != ETHERNET || chip.kind != 0 {
        return Err(Problem::OtherClass);
    }
    let found = regions(&chip.addresses);
    let mut registers = Err(Problem::NoRegion(model.registers));
    let mut before: Option<(u64, u64)> = None;
    for &(index, size) in model.memory {
        let Region::Memory { address, .. } = found[index] else {
            return Err(Problem::NoRegion(index));
        };
        if !window.holds(address, size) {
            return Err(Problem::RegionOutside(index));
        }
        if before.is_some_and(|(other, length)| address < other + length && other < address + size)
        {
            return Err(Problem::RegionsOverlap);
        }
        before = Some((address, size));
        if index == model.registers {
            registers = window.to_cpu(address).ok_or(Problem::RegionOutside(index));
        }
    }
    registers
}

/// Whether the chip's own registers would answer. Otherwise the port answers
/// such a read with an error. Only after [`identify`].
///
/// `MemoryOff` comes last: it then is all that is missing, and the one thing
/// that a driver may switch on by itself (design D4).
pub fn may_read_registers(
    port: &Header,
    chip: &Header,
    power_state: Option<u8>,
    model: &Model,
) -> Result<(), Problem> {
    if !port.is_memory_on() {
        return Err(Problem::PortMemoryOff);
    }
    if !matches!(power_state, None | Some(0)) {
        return Err(Problem::Asleep);
    }
    let found = regions(&chip.addresses);
    for &(index, size) in model.memory {
        if index != model.registers {
            continue;
        }
        match found[index] {
            Region::Memory { address, .. } if port.passes(address, size) => {}
            _ => return Err(Problem::NotForwarded(index)),
        }
    }
    if !chip.is_memory_on() {
        return Err(Problem::MemoryOff);
    }
    Ok(())
}

// ─── The chip ────────────────────────────────────────────────────────────────

/// Offsets of the chip's registers, with their size in bits.
pub const MAC_LOW_32: u64 = 0x00;
pub const MAC_HIGH_32: u64 = 0x04;
pub const COMMAND_8: u64 = 0x37;
pub const TRANSMIT_CONFIG_32: u64 = 0x40;
pub const PHY_STATUS_8: u64 = 0x6C;

/// The version number ("XID") in the transmit configuration register.
pub const fn version(transmit_config: u32) -> u32 {
    transmit_config >> 20 & 0xFCF
}

/// Whether the chip has an address, without saying which.
pub const fn mac_state(low: u32, high: u32) -> &'static str {
    match (low, high & 0xFFFF) {
        (0, 0) => "all zero",
        (u32::MAX, 0xFFFF) => "all ones",
        _ => "set",
    }
}

/// Receiver and transmitter, from the chip's command register.
pub const fn running(command: u8) -> (bool, bool) {
    (command & 0x08 != 0, command & 0x04 != 0)
}

/// Link on the cable in Mb/s, from the chip's PHY status. Zero if it says
/// "up" without a speed.
pub const fn cable(status: u8) -> Option<u32> {
    if status & 0x02 == 0 {
        None
    } else if status & 0x10 != 0 {
        Some(1000)
    } else if status & 0x08 != 0 {
        Some(100)
    } else if status & 0x04 != 0 {
        Some(10)
    } else {
        Some(0)
    }
}

#[cfg(test)]
mod tests;
