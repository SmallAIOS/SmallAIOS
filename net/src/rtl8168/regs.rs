// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The chip's registers as a closed list of named operations.
//!
//! There is no "write this value at that offset". [`Write`] lists every write
//! the driver can ask for, and the payloads that carry a value have private
//! fields, so a value the chip must never see cannot be built. Nothing here
//! can write the MAC address, the EEPROM, the eFuse, the flash, the chip's
//! own view of configuration space (and with it the vital product data), or
//! the PHY's ID.
//!
//! The numbers are facts read in public sources; no code was taken over.
//! Short names used for the sources in this module and its neighbours:
//!
//! - `main.c:N`: Linux v6.12 `drivers/net/ethernet/realtek/r8169_main.c`, line N
//! - `phy_config.c:N`: Linux v6.12 `r8169_phy_config.c` beside it
//! - `phy/realtek.c:N`: Linux v6.12 `drivers/net/phy/realtek.c`
//! - `mii.h:N`: Linux v6.12 `include/uapi/linux/mii.h` (IEEE 802.3 clause 22)
//! - `r8168_n.c:N`: Realtek's GPL driver, as mirrored in `mtorromeo/r8168`
//!   on 2027-01-01

use super::memory::Shared;
use super::settings::{Direct, PhyWord, Place, Store};

/// What the driver needs from the hardware. The board implements it with
/// real register access, [`super::model::Model`] with a model of the chip.
pub trait Registers {
    /// Read one register. Narrow values are zero-extended.
    fn read(&mut self, reg: Reg) -> u32;
    /// Carry out one write. [`Write::encode`] gives offset, width and value.
    fn write(&mut self, op: Write);
    /// Order every memory and register access before this against every one
    /// after it, as seen by the chip.
    fn barrier(&mut self);
    /// Write what the CPU has changed in this part of the block to memory, and
    /// forget its copy, so that the next read is from memory. A line that the
    /// CPU has not changed must not be written. Done, and seen by the chip,
    /// when this returns; it is a barrier, too.
    fn to_memory(&mut self, part: Shared);
    /// Microseconds from a counter that always runs, interrupts or not.
    fn now(&mut self) -> u64;
}

/// Width of a register access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Bits8,
    Bits16,
    Bits32,
}

impl Width {
    /// The value a read of this width returns when the device is gone.
    pub const fn all_ones(self) -> u32 {
        match self {
            Width::Bits8 => 0xff,
            Width::Bits16 => 0xffff,
            Width::Bits32 => u32::MAX,
        }
    }

    pub const fn bytes(self) -> u16 {
        match self {
            Width::Bits8 => 1,
            Width::Bits16 => 2,
            Width::Bits32 => 4,
        }
    }
}

/// Every register the driver reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reg {
    /// One byte of the MAC address. main.c:173
    Mac(MacByte),
    /// main.c:184
    Command,
    /// main.c:187
    InterruptStatus,
    /// Also holds the chip version. main.c:189
    TxConfig,
    /// main.c:215
    PhyStatus,
    /// Window to the "MAC OCP" registers. main.c:314, main.c:1056
    MacOcp,
    /// Window to the PHY's registers. main.c:324, main.c:1028
    PhyOcp,
    /// main.c:217
    CPlus,
    /// See [`Direct`].
    Direct(Direct),
    /// Value of an extended register that was asked for. main.c:296
    ExtendedValue,
    /// Window to the extended registers. main.c:297
    Extended,
    /// Window to the PHY on the PCIe side. main.c:260
    PciePhy,
}

/// Which byte of the MAC address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacByte {
    B0,
    B1,
    B2,
    B3,
    B4,
    B5,
}

impl MacByte {
    pub const ALL: [Self; 6] = [Self::B0, Self::B1, Self::B2, Self::B3, Self::B4, Self::B5];
}

impl Reg {
    /// Offset in the chip's register block (its memory region 2).
    pub const fn offset(self) -> u16 {
        match self {
            Reg::Mac(byte) => byte as u16,
            Reg::Command => 0x37,
            Reg::InterruptStatus => 0x3e,
            Reg::TxConfig => 0x40,
            Reg::PhyStatus => 0x6c,
            Reg::MacOcp => 0xb0,
            Reg::PhyOcp => 0xb8,
            Reg::CPlus => 0xe0,
            Reg::Direct(register) => register.offset(),
            Reg::ExtendedValue => 0x70,
            Reg::Extended => 0x74,
            Reg::PciePhy => 0x80,
        }
    }

    pub const fn width(self) -> Width {
        match self {
            Reg::Mac(_)
            | Reg::Command
            | Reg::PhyStatus
            | Reg::Direct(Direct::Saving | Direct::Controller) => Width::Bits8,
            Reg::InterruptStatus | Reg::CPlus => Width::Bits16,
            Reg::TxConfig
            | Reg::MacOcp
            | Reg::PhyOcp
            | Reg::Direct(Direct::Gate)
            | Reg::ExtendedValue
            | Reg::Extended
            | Reg::PciePhy => Width::Bits32,
        }
    }

    /// Whether all ones can only mean "nobody answered". A byte of the MAC
    /// address may be 0xff, and nobody says what an extended register may
    /// hold; no other register here has every bit set in use.
    pub const fn all_ones_means_gone(self) -> bool {
        !matches!(self, Reg::Mac(_) | Reg::ExtendedValue)
    }
}

/// Every write the driver can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Write {
    /// No interrupt reaches the CPU. main.c:186
    MaskInterrupts,
    /// Clear these bits of the status register (writing one clears).
    AcknowledgeInterrupts(u16),
    Command(Command),
    Lock(Lock),
    /// Largest frame the chip accepts: the size of our buffers. main.c:216
    RxMaxSize,
    /// Largest frame the chip sends. main.c:237, main.c:3902
    TxMaxSize,
    /// High half first: main.c:2756 reports boards that need this order.
    TxRingHigh(RingAddress),
    TxRingLow(RingAddress),
    RxRingHigh(RingAddress),
    RxRingLow(RingAddress),
    CPlus(CPlus),
    /// Let every multicast group through the hash filter. The layer above
    /// drops what it did not ask for. main.c:175, main.c:2789
    AllGroupsLow,
    AllGroupsHigh,
    /// Receive settings, and the only filter there is: frames for our
    /// address, multicast, broadcast.
    RxConfig,
    /// Transmit settings.
    TxConfig,
    /// Tell the chip to look at the transmit ring. main.c:185, main.c:387
    TxPoll,
    /// Ask a window for a register. The answer comes in the window, or in
    /// [`Reg::ExtendedValue`]. main.c:1061, main.c:977, main.c:1273,
    /// main.c:1028. Not for [`Place::Direct`], which has no window: that
    /// writes nothing but the command register's "no change".
    Ask(Place),
    /// The first half of changing an extended register: its new value.
    /// main.c:962
    ExtendedValue(Store),
    /// Change a register of the start-up settings. For an extended register
    /// the second half, which names it. main.c:957, main.c:1044, main.c:1263
    Store(Store),
    /// Ask for a PHY register; the answer is read from [`Reg::PhyOcp`].
    PhyRead(PhyRead),
    PhyWrite(PhyWrite),
}

/// Values for the command register. main.c:380
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Receiver and transmitter off.
    Stop,
    /// Start a reset, which also turns both off.
    Reset,
    /// Receiver and transmitter on.
    Run,
    /// Only the receiver on: nothing can leave the board.
    ReceiveOnly,
}

/// Values for the lock register. main.c:391. Its other values drive the
/// EEPROM's pins and are not listed on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lock {
    Locked,
    ConfigurationUnlocked,
}

/// Bus address of a descriptor ring: a multiple of 256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingAddress(u64);

impl RingAddress {
    pub const ALIGN: u64 = 256;

    pub const fn new(bus: u64) -> Option<Self> {
        if bus.is_multiple_of(Self::ALIGN) {
            Some(Self(bus))
        } else {
            None
        }
    }
}

/// A value for the C+ command register: what the chip had, with checksum
/// and VLAN handling off. Linux keeps the same bits (`CPCMD_MASK`, main.c:460)
/// and adds the two offloads back when asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CPlus(u16);

impl CPlus {
    /// Normal mode (bit 13, main.c:447) and the timer scale (bits 0 and 1,
    /// main.c:459).
    const KEEP: u16 = 0x2003;

    pub const fn from_current(current: u16) -> Self {
        Self(current & Self::KEEP)
    }
}

/// PHY registers the driver reads. Addresses are the chip's "OCP" numbers:
/// standard register N is `0xa400 + 2 N` (main.c:73, main.c:1107); register
/// N of a page is `page * 16 + 2 (N - 16)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhyRead {
    /// mii.h: registers 2 and 3.
    IdHigh,
    IdLow,
    /// The word chosen by [`PhyWrite::SelectPatchWord`]: page 0xa43,
    /// register 0x14. r8168_n.c:11381
    PatchWord,
    /// Register 0: bit 15 is set while a restart runs.
    Control,
}

impl PhyRead {
    pub const fn address(self) -> u16 {
        match self {
            PhyRead::IdHigh => 0xa404,
            PhyRead::IdLow => 0xa406,
            PhyRead::PatchWord => 0xa438,
            PhyRead::Control => 0xa400,
        }
    }
}

/// Everything the driver writes to the PHY. None of it outlives a power cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhyWrite {
    /// Choose the word holding the patch version: page 0xa43, register 0x13,
    /// value 0x801e. An index register; it changes nothing. r8168_n.c:11380
    SelectPatchWord,
    /// The same for a word that a start-up setting changes.
    SelectWord(PhyWord),
    /// Restart the PHY with what it has been given. Linux does so after the
    /// settings. Register 0, `BMCR_*` in mii.h; main.c:2452
    Restart,
    /// Offer no Energy-Efficient Ethernet: page 0xa5d, register 0x10.
    /// phy/realtek.c:738
    OfferNoEee,
    /// 10 and 100 Mb/s, half and full duplex, no pause frames. Register 4,
    /// `ADVERTISE_*` in mii.h
    Offer10And100,
    /// 1000 Mb/s, full duplex. Register 9, mii.h:152
    Offer1000,
    /// Negotiate anew, and leave power-down. Register 0, `BMCR_*` in mii.h
    Negotiate,
}

impl PhyWrite {
    const fn encode(self) -> (u16, u16) {
        match self {
            PhyWrite::SelectPatchWord => (0xa436, 0x801e),
            PhyWrite::SelectWord(word) => (0xa436, word.index()),
            PhyWrite::Restart => (0xa400, 0x9200),
            PhyWrite::OfferNoEee => (0xa5d0, 0),
            PhyWrite::Offer10And100 => (0xa408, 0x01e1),
            PhyWrite::Offer1000 => (0xa412, 0x0200),
            PhyWrite::Negotiate => (0xa400, 0x1200),
        }
    }
}

/// Bit 31 of the PHY window: in a request "this is a write", afterwards
/// "read done" when set and "write done" when clear. main.c:321, main.c:1013
///
/// The windows to the extended registers and to the PCIe side's PHY use the
/// same bit in the same way. main.c:949, main.c:1256
pub const WINDOW_FLAG: u32 = 1 << 31;

/// Restart bit of the PHY's register 0.
pub const PHY_RESTARTS: u16 = 1 << 15;
/// Nothing waits to be sent. main.c:191
pub const TX_EMPTY: u32 = 1 << 11;
/// Both queues are empty, and the buffer list is ready: bits of
/// [`Direct::Controller`]. main.c:275, main.c:280
pub const QUEUES_EMPTY: u8 = 1 << 5 | 1 << 4;
pub const LIST_READY: u8 = 1 << 1;

/// Reset bit of the command register: set while the reset runs. main.c:380
pub const COMMAND_RESET: u8 = 1 << 4;

/// Interrupt status bits. main.c:359
/// The chip was refused when it read or wrote memory.
pub const INT_BUS_ERROR: u16 = 1 << 15;
pub const INT_RX_FIFO_OVERRUN: u16 = 1 << 6;
pub const INT_LINK_CHANGE: u16 = 1 << 5;
/// A frame came and no receive descriptor was free.
pub const INT_RX_NO_DESCRIPTOR: u16 = 1 << 4;

/// Bytes per receive buffer, also the largest frame the chip may store.
pub const RX_BUFFER_SIZE: u16 = 2048;

/// Bits that Linux sets for versions 40 to 53 (main.c:2497): 128-byte
/// interrupt mode, multi-descriptor fetch, no early receive, unlimited bursts.
const RX_CONFIG_FIXED: u32 = 1 << 15 | 1 << 14 | 1 << 11 | 7 << 8;
/// Broadcast, multicast, our address. main.c:398. Bit 0, "accept every
/// frame", is never set.
const RX_ACCEPT: u32 = 1 << 3 | 1 << 2 | 1 << 1;
/// Shortest gap between frames, automatic FIFO, unlimited bursts. main.c:2739
const TX_CONFIG: u32 = 3 << 24 | 1 << 7 | 7 << 8;

/// One register write, ready for the bus. Only [`Write::encode`] makes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Access {
    offset: u16,
    width: Width,
    value: u32,
}

impl Access {
    const fn new(offset: u16, width: Width, value: u32) -> Self {
        Self {
            offset,
            width,
            value,
        }
    }

    pub const fn offset(&self) -> u16 {
        self.offset
    }

    pub const fn width(&self) -> Width {
        self.width
    }

    pub const fn value(&self) -> u32 {
        self.value
    }
}

impl Write {
    pub const fn encode(self) -> Access {
        use Width::{Bits16, Bits32, Bits8};
        match self {
            Write::MaskInterrupts => Access::new(0x3c, Bits16, 0),
            Write::AcknowledgeInterrupts(bits) => Access::new(0x3e, Bits16, bits as u32),
            Write::Command(command) => Access::new(
                0x37,
                Bits8,
                match command {
                    Command::Stop => 0,
                    Command::Reset => COMMAND_RESET as u32,
                    Command::Run => 0x0c,
                    Command::ReceiveOnly => 0x08,
                },
            ),
            Write::Lock(lock) => Access::new(
                0x50,
                Bits8,
                match lock {
                    Lock::Locked => 0,
                    Lock::ConfigurationUnlocked => 0xc0,
                },
            ),
            Write::RxMaxSize => Access::new(0xda, Bits16, RX_BUFFER_SIZE as u32),
            Write::TxMaxSize => Access::new(0xec, Bits8, 0x27),
            // main.c:178, main.c:228
            Write::TxRingHigh(ring) => Access::new(0x24, Bits32, (ring.0 >> 32) as u32),
            Write::TxRingLow(ring) => Access::new(0x20, Bits32, ring.0 as u32),
            Write::RxRingHigh(ring) => Access::new(0xe8, Bits32, (ring.0 >> 32) as u32),
            Write::RxRingLow(ring) => Access::new(0xe4, Bits32, ring.0 as u32),
            Write::CPlus(value) => Access::new(0xe0, Bits16, value.0 as u32),
            Write::AllGroupsLow => Access::new(0x08, Bits32, u32::MAX),
            Write::AllGroupsHigh => Access::new(0x0c, Bits32, u32::MAX),
            Write::RxConfig => Access::new(0x44, Bits32, RX_CONFIG_FIXED | RX_ACCEPT),
            Write::TxConfig => Access::new(0x40, Bits32, TX_CONFIG),
            Write::TxPoll => Access::new(0x38, Bits8, 0x40),
            Write::Ask(place) => match place {
                Place::Direct(_) => Access::new(0x3e, Bits16, 0),
                Place::Ocp(ocp) => Access::new(0xb0, Bits32, (ocp.address() as u32) << 15),
                Place::Extended(extended) => {
                    Access::new(0x74, Bits32, extended_request(extended.address(), 0b1111))
                }
                Place::PciePhy(phy) => Access::new(0x80, Bits32, (phy.address() as u32) << 16),
                Place::Phy(phy) => Access::new(0xb8, Bits32, (phy.address() as u32) << 15),
                Place::PhyWord(_) => Access::new(0xb8, Bits32, (PHY_WORD as u32) << 15),
            },
            Write::ExtendedValue(store) => Access::new(0x70, Bits32, store.value()),
            Write::Store(store) => {
                let value = store.value();
                let half = value & 0xffff;
                match store.place() {
                    Place::Direct(direct) => {
                        let width = Reg::Direct(direct).width();
                        Access::new(direct.offset(), width, value & width.all_ones())
                    }
                    Place::Ocp(ocp) => {
                        let request = WINDOW_FLAG | (ocp.address() as u32) << 15 | half;
                        Access::new(0xb0, Bits32, request)
                    }
                    Place::Extended(extended) => {
                        let request = extended_request(extended.address(), store.bytes());
                        Access::new(0x74, Bits32, WINDOW_FLAG | request)
                    }
                    Place::PciePhy(phy) => {
                        let request = WINDOW_FLAG | (phy.address() as u32) << 16 | half;
                        Access::new(0x80, Bits32, request)
                    }
                    Place::Phy(phy) => Access::new(0xb8, Bits32, phy_store(phy.address(), half)),
                    Place::PhyWord(_) => Access::new(0xb8, Bits32, phy_store(PHY_WORD, half)),
                }
            }
            Write::PhyRead(read) => Access::new(0xb8, Bits32, (read.address() as u32) << 15),
            Write::PhyWrite(write) => {
                let (address, value) = write.encode();
                Access::new(0xb8, Bits32, phy_store(address, value as u32))
            }
        }
    }
}

/// Where the PHY shows the word its index register names.
const PHY_WORD: u16 = 0xa438;

const fn phy_store(address: u16, value: u32) -> u32 {
    WINDOW_FLAG | (address as u32) << 15 | value
}

/// Bits 12 to 15 name the bytes. Bits 16 to 18 would name another kind of
/// register (main.c:303) and stay 0. main.c:957
const fn extended_request(address: u16, bytes: u8) -> u32 {
    (bytes as u32 & 0xf) << 12 | address as u32 & 0xfff
}

#[cfg(test)]
mod tests {
    use super::super::settings::{self, Extended, Ocp, PciePhy, Phy};
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn c_plus_keeps_only_the_mode_and_the_timer_scale() {
        let value = |current| Write::CPlus(CPlus::from_current(current)).encode().value();
        assert_eq!(value(0xffff), 0x2003);
        assert_eq!(value(0), 0);
    }

    /// Position in the list below. The match has no catch-all, so a new
    /// operation does not compile until it is numbered here, and the test
    /// fails until `every_write` produces it.
    fn number(op: Write) -> usize {
        match op {
            Write::MaskInterrupts => 0,
            Write::AcknowledgeInterrupts(_) => 1,
            Write::Command(Command::Stop) => 2,
            Write::Command(Command::Reset) => 3,
            Write::Command(Command::Run) => 4,
            Write::Lock(Lock::Locked) => 5,
            Write::Lock(Lock::ConfigurationUnlocked) => 6,
            Write::RxMaxSize => 7,
            Write::TxMaxSize => 8,
            Write::TxRingHigh(_) => 9,
            Write::TxRingLow(_) => 10,
            Write::RxRingHigh(_) => 11,
            Write::RxRingLow(_) => 12,
            Write::CPlus(_) => 13,
            Write::AllGroupsLow => 14,
            Write::AllGroupsHigh => 15,
            Write::RxConfig => 16,
            Write::TxConfig => 17,
            Write::TxPoll => 18,
            Write::Ask(Place::Direct(_)) => 19,
            Write::PhyRead(PhyRead::IdHigh) => 20,
            Write::PhyRead(PhyRead::IdLow) => 21,
            Write::PhyRead(PhyRead::PatchWord) => 22,
            Write::PhyRead(PhyRead::Control) => 23,
            Write::PhyWrite(PhyWrite::SelectPatchWord) => 24,
            Write::PhyWrite(PhyWrite::SelectWord(_)) => 25,
            Write::PhyWrite(PhyWrite::OfferNoEee) => 26,
            Write::PhyWrite(PhyWrite::Offer10And100) => 27,
            Write::PhyWrite(PhyWrite::Offer1000) => 28,
            Write::PhyWrite(PhyWrite::Negotiate) => 29,
            Write::PhyWrite(PhyWrite::Restart) => 30,
            Write::Command(Command::ReceiveOnly) => 31,
            Write::ExtendedValue(_) => 32,
            Write::Ask(Place::Ocp(_)) => 33,
            Write::Ask(Place::Extended(_)) => 34,
            Write::Ask(Place::PciePhy(_)) => 35,
            Write::Ask(Place::Phy(_)) => 36,
            Write::Ask(Place::PhyWord(_)) => 37,
            Write::Store(store) => match store.place() {
                Place::Direct(_) => 38,
                Place::Ocp(_) => 39,
                Place::Extended(_) => 40,
                Place::PciePhy(_) => 41,
                Place::Phy(_) => 42,
                Place::PhyWord(_) => 43,
            },
        }
    }
    const OPERATIONS: usize = 44;

    /// Every operation; those that carry a 16-bit value with all its values,
    /// ring addresses with every single bit and the extremes.
    fn every_write() -> Vec<Write> {
        let mut all = Vec::from([
            Write::MaskInterrupts,
            Write::Command(Command::Stop),
            Write::Command(Command::Reset),
            Write::Command(Command::Run),
            Write::Lock(Lock::Locked),
            Write::Lock(Lock::ConfigurationUnlocked),
            Write::RxMaxSize,
            Write::TxMaxSize,
            Write::AllGroupsLow,
            Write::AllGroupsHigh,
            Write::RxConfig,
            Write::TxConfig,
            Write::TxPoll,
            Write::Command(Command::ReceiveOnly),
            Write::PhyWrite(PhyWrite::Restart),
            Write::PhyWrite(PhyWrite::SelectWord(PhyWord::W0811)),
            Write::PhyWrite(PhyWrite::SelectWord(PhyWord::W808a)),
            Write::Ask(Place::Ocp(Ocp::Variant)),
            Write::Ask(Place::Phy(Phy::FilterLevel)),
            Write::Ask(Place::Phy(Phy::Timing)),
            Write::PhyRead(PhyRead::IdHigh),
            Write::PhyRead(PhyRead::IdLow),
            Write::PhyRead(PhyRead::PatchWord),
            Write::PhyRead(PhyRead::Control),
            Write::PhyWrite(PhyWrite::SelectPatchWord),
            Write::PhyWrite(PhyWrite::OfferNoEee),
            Write::PhyWrite(PhyWrite::Offer10And100),
            Write::PhyWrite(PhyWrite::Offer1000),
            Write::PhyWrite(PhyWrite::Negotiate),
        ]);
        for value in 0..=u16::MAX {
            all.push(Write::AcknowledgeInterrupts(value));
            all.push(Write::CPlus(CPlus::from_current(value)));
            all.push(Write::Store(Store::filter(value)));
            all.extend(Store::timing(value, !value).map(Write::Store));
        }
        for row in settings::all() {
            all.push(Write::Ask(row.place()));
            let bits = (0..32).map(|bit| 1u32 << bit);
            for current in bits.chain([0, u32::MAX, 0x5555_5555, 0xaaaa_aaaa]) {
                let store = row.store(current);
                all.push(Write::Store(store));
                all.push(Write::ExtendedValue(store));
            }
        }
        for bus in (8..64).map(|bit| 1u64 << bit).chain([0, !255]) {
            let ring = RingAddress::new(bus).unwrap();
            all.extend([
                Write::TxRingHigh(ring),
                Write::TxRingLow(ring),
                Write::RxRingHigh(ring),
                Write::RxRingLow(ring),
            ]);
        }
        all
    }

    /// Registers that must never be written, as (first byte, last byte).
    const NEVER_WRITTEN: [(u16, u16); 6] = [
        (0x00, 0x07), // MAC address (six bytes, in two 32-bit registers)
        (0x30, 0x33), // flash
        (0x51, 0x56), // stored configuration bytes
        (0x60, 0x63), // old PHY window, which this chip does not use
        (0x64, 0x6b), // configuration space, and so the vital product data
        (0xdc, 0xdf), // eFuse
    ];

    const OCP_WRITTEN: [u32; 9] = [
        0xc094, 0xc09e, 0xd412, 0xd420, 0xe052, 0xe056, 0xe0d6, 0xe63e, 0xe8de,
    ];
    const EXTENDED_WRITTEN: [u32; 9] = [0xb8, 0xc0, 0xc8, 0xcc, 0xd0, 0xdc, 0xe8, 0x1b0, 0x5f0];
    const PHY_WRITTEN: [u32; 10] = [
        0xa400, 0xa408, 0xa412, 0xa42c, 0xa430, 0xa436, 0xa438, 0xa442, 0xa5d0, 0xbcde,
    ];

    /// The registers in the chip's own block that anything may write: the
    /// write table of the design, and nothing else.
    const WRITTEN: [u16; 24] = [
        0x08, 0x0c, 0x20, 0x24, 0x37, 0x38, 0x3c, 0x3e, 0x40, 0x44, 0x50, 0x70, 0x74, 0x80, 0xb0,
        0xb8, 0xd0, 0xd3, 0xda, 0xe0, 0xe4, 0xe8, 0xec, 0xf0,
    ];

    #[test]
    fn requests_look_as_linux_builds_them() {
        let value = |write: Write| {
            let access = write.encode();
            (access.offset(), access.value())
        };
        let ask = |place| value(Write::Ask(place));
        assert_eq!(ask(Place::Extended(Extended::R1b0)), (0x74, 0xf1b0));
        assert_eq!(ask(Place::PciePhy(PciePhy::R1e)), (0x80, 0x1e << 16));
        assert_eq!(ask(Place::Ocp(Ocp::Re8de)), (0xb0, 0xe8de << 15));
        assert_eq!(ask(Place::PhyWord(PhyWord::W0811)), (0xb8, 0xa438 << 15));
        let row = |source: &str| {
            let mut rows = settings::all();
            let row = rows.find(|row| row.source.contains(source)).unwrap();
            value(Write::Store(row.store(0)))
        };
        // One byte, two bytes, four bytes of an extended register.
        assert_eq!(row("main.c:3034"), (0x74, 0x8000_10cc));
        assert_eq!(row("main.c:3416"), (0x74, 0x8000_35f0));
        assert_eq!(row("main.c:3026"), (0x74, 0x8000_f0c8));
        assert_eq!(row("main.c:3398"), (0x80, 0x8005_2089));
        assert_eq!(row("main.c:3448"), (0xb0, 1 << 31 | 0xe63e << 15 | 1));
        assert_eq!(row("phy_config.c:805"), (0xb8, 1 << 31 | 0xa438 << 15 | 10));
    }

    #[test]
    #[cfg_attr(miri, ignore = "walks 200,000 values; no unsafe code involved")]
    fn no_operation_reaches_the_never_written_list() {
        let mut seen = [false; OPERATIONS];
        for op in every_write() {
            seen[number(op)] = true;
            let access = op.encode();
            let (first, last) = (
                access.offset(),
                access.offset() + access.width().bytes() - 1,
            );
            for (from, to) in NEVER_WRITTEN {
                assert!(last < from || first > to, "{op:?} writes {first:#x}");
            }
            assert!(WRITTEN.contains(&first), "{op:?}");
            assert!(access.value() <= access.width().all_ones(), "{op:?}");
            match first {
                0x50 => assert!(matches!(access.value(), 0x00 | 0xc0), "{op:?}"),
                0xb0 => {
                    let address = access.value() >> 15 & 0xfffe;
                    // The way to the eFuse, for reading and writing.
                    assert!(!(0xdd00..=0xdd03).contains(&address), "{op:?}");
                    let listed = OCP_WRITTEN.contains(&address);
                    let asks = access.value() & WINDOW_FLAG == 0;
                    assert!(listed || asks && address == 0xd006, "{op:?}");
                }
                0x74 => {
                    // 0xe0 to 0xe7 and 0xf0 to 0xf7 hold the second copy of
                    // the MAC address. The kind (bits 16 to 18) is always the
                    // plain one.
                    let address = access.value() & 0xfff;
                    assert!(EXTENDED_WRITTEN.contains(&address), "{op:?}");
                    assert_eq!(access.value() & 0x7fff_0000, 0, "{op:?}");
                }
                0x80 => {
                    let address = access.value() >> 16 & 0x7fff;
                    assert!(matches!(address, 1 | 4 | 5 | 6 | 0x1d | 0x1e), "{op:?}");
                }
                // The value half of that window; 0x74 to 0x77 are above.
                0x70 => assert_eq!(access.width(), Width::Bits32),
                0xb8 if access.value() & WINDOW_FLAG != 0 => {
                    // Bits 16 to 30 hold half the address.
                    let address = access.value() >> 15 & 0xfffe;
                    assert!(
                        PHY_WRITTEN.contains(&address),
                        "{op:?} writes PHY register {address:#x}"
                    );
                    let value = access.value() & 0xffff;
                    match address {
                        0xa436 => assert!(matches!(value, 0x801e | 0x0811 | 0x808a)),
                        // Only for a word of the list, so never for a patch's.
                        0xa438 => assert!(
                            matches!(op, Write::Store(s) if matches!(s.place(), Place::PhyWord(_)))
                        ),
                        _ => {}
                    }
                }
                0xd0 | 0xd3 | 0xf0 => {
                    assert!(matches!(op, Write::Store(_)), "{op:?}");
                }
                // Never "accept every frame", nor damaged ones.
                0x44 => assert_eq!(access.value() & 0x3f, 0x0e, "{op:?}"),
                // Interrupts stay masked.
                0x3c => assert_eq!(access.value(), 0, "{op:?}"),
                // No checksum or VLAN handling.
                0xe0 => assert_eq!(access.value() & 0x60, 0, "{op:?}"),
                _ => {}
            }
        }
        assert_eq!(seen, [true; OPERATIONS], "every_write misses an operation");
    }

    #[test]
    fn no_read_reaches_the_efuse_or_flash() {
        let others = [
            Reg::Command,
            Reg::InterruptStatus,
            Reg::TxConfig,
            Reg::PhyStatus,
            Reg::MacOcp,
            Reg::PhyOcp,
            Reg::CPlus,
            Reg::Direct(Direct::Saving),
            Reg::Direct(Direct::Controller),
            Reg::Direct(Direct::Gate),
            Reg::ExtendedValue,
            Reg::Extended,
            Reg::PciePhy,
        ];
        for reg in others.into_iter().chain(MacByte::ALL.map(Reg::Mac)) {
            assert!(!(0x30..=0x33).contains(&reg.offset()), "{reg:?}");
            assert!(!(0xdc..=0xdf).contains(&reg.offset()), "{reg:?}");
        }
    }

    #[test]
    fn a_ring_address_off_its_boundary_cannot_be_built() {
        assert!(RingAddress::new(0x8_0000_0100).is_some());
        for off in [1, 16, 128, 255] {
            assert!(RingAddress::new(0x8_0000_0100 + off).is_none());
        }
    }
}
