// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The start-up settings of the chip on the board: XID `0x541`, which Linux
//! calls version 46. Source names are explained in [`super::regs`].
//!
//! Each row is one that Linux v6.12 writes to this version at every start, so
//! none of them can be a one-time programming step. The rows are facts; where
//! Linux does not say what a value is for, the row says so. None comes from a
//! patch. All are gone after a power cycle.
//!
//! [`Place`] lists every register a row can reach, and a value to write
//! ([`Store`]) can only be made from a row or from one of the two
//! calibrations. So nothing outside this file can send the chip another
//! value, or this value to another place.
//!
//! # Rows of Linux's that are left out
//!
//! | What | Source | Why |
//! |------|--------|-----|
//! | the PHY patch | phy_config.c:802 | no vendor code |
//! | receiver calibration (`0xbcf6`) | phy_config.c:813, main.c:2412 | the value is fetched by writing to MAC OCP `0xdd02`, which looks like a door to the chip's fuses |
//! | Energy-Efficient Ethernet: `0xa432` bit 4, `0x1b`, extended `0x1b0` bits 0 and 1, MAC OCP `0xe048` | phy_config.c:833, main.c:3423, main.c:2099 | power saving |
//! | energy saving of the PCIe link: extended configuration space `0x70f`, MAC OCP `0xc0ac`, `0xe092`, `0xe094` | main.c:3410, main.c:2918, main.c:2957 | power saving; and the first is configuration space |
//! | `0xf2` bit 6, a sleep state for when the computer is off | main.c:3426 | power saving |
//! | `0x53` bit 7, `0x54` bit 1, `0x56` bit 0 | main.c:2957, main.c:3432 | bytes that the chip loads from its storage; not written at all |
//! | `0xe2`, grouping of interrupts | main.c:3909 | no interrupts |

/// A register a start-up setting may change, or is worked out from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Direct(Direct),
    Ocp(Ocp),
    Extended(Extended),
    PciePhy(PciePhy),
    Phy(Phy),
    PhyWord(PhyWord),
}

/// Registers in the chip's own block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direct {
    /// Energy saving of PHY and transmitter (`0xd0`). main.c:266
    Saving,
    /// State of the chip's own controller (`0xd3`). main.c:273
    Controller,
    /// Holds the receive gate (`0xf0`). main.c:326
    Gate,
}

/// Registers behind the "MAC OCP" window. Linux gives them no names.
/// `0xdd00` to `0xdd03` are not among them on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ocp {
    Rc094,
    Rc09e,
    Rd412,
    Rd420,
    Re052,
    Re056,
    Re0d6,
    Re63e,
    Re8de,
    /// Which of Realtek's variants this is. Read only. r8168_n.c:8624
    Variant,
}

/// "Extended" registers. `0xe0` to `0xe7` and `0xf0` to `0xf7` hold another
/// copy of the MAC address (main.c:2392) and are not among them on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extended {
    Rb8,
    Rc0,
    Rc8,
    Rcc,
    Rd0,
    Rdc,
    Re8,
    R1b0,
    R5f0,
}

/// Registers of the PHY on the PCIe side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PciePhy {
    R01,
    R04,
    R05,
    R06,
    R1d,
    R1e,
}

/// Registers of the PHY on the cable side: page times 16, plus twice the
/// register number above 16.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phy {
    /// Page 0xa42, register 0x16.
    Ra42c,
    /// Page 0xa43, register 0x10.
    Ra430,
    /// Page 0xa44, register 0x11.
    Ra442,
    /// Page 0xbcd, register 0x16. Read only.
    FilterLevel,
    /// Page 0xbcd, register 0x17.
    Filter,
    /// Page 0xc42, register 0x13. Read only.
    Timing,
}

/// Words behind the PHY's index register. `0x801e`, where a patch leaves its
/// version, is not among them on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhyWord {
    W0811,
    W808a,
}

impl Direct {
    pub const fn offset(self) -> u16 {
        match self {
            Direct::Saving => 0xd0,
            Direct::Controller => 0xd3,
            Direct::Gate => 0xf0,
        }
    }
}

impl Ocp {
    pub const fn address(self) -> u16 {
        match self {
            Ocp::Rc094 => 0xc094,
            Ocp::Rc09e => 0xc09e,
            Ocp::Rd412 => 0xd412,
            Ocp::Rd420 => 0xd420,
            Ocp::Re052 => 0xe052,
            Ocp::Re056 => 0xe056,
            Ocp::Re0d6 => 0xe0d6,
            Ocp::Re63e => 0xe63e,
            Ocp::Re8de => 0xe8de,
            Ocp::Variant => 0xd006,
        }
    }
}

impl Extended {
    pub const fn address(self) -> u16 {
        match self {
            Extended::Rb8 => 0xb8,
            Extended::Rc0 => 0xc0,
            Extended::Rc8 => 0xc8,
            Extended::Rcc => 0xcc,
            Extended::Rd0 => 0xd0,
            Extended::Rdc => 0xdc,
            Extended::Re8 => 0xe8,
            Extended::R1b0 => 0x1b0,
            Extended::R5f0 => 0x5f0,
        }
    }
}

impl PciePhy {
    pub const fn address(self) -> u16 {
        match self {
            PciePhy::R01 => 0x01,
            PciePhy::R04 => 0x04,
            PciePhy::R05 => 0x05,
            PciePhy::R06 => 0x06,
            PciePhy::R1d => 0x1d,
            PciePhy::R1e => 0x1e,
        }
    }
}

impl Phy {
    pub const fn address(self) -> u16 {
        match self {
            Phy::Ra42c => 0xa42c,
            Phy::Ra430 => 0xa430,
            Phy::Ra442 => 0xa442,
            Phy::FilterLevel => 0xbcdc,
            Phy::Filter => 0xbcde,
            Phy::Timing => 0xc426,
        }
    }
}

impl PhyWord {
    pub const fn index(self) -> u16 {
        match self {
            PhyWord::W0811 => 0x0811,
            PhyWord::W808a => 0x808a,
        }
    }
}

/// One start-up setting.
#[derive(Debug, PartialEq, Eq)]
pub struct Setting {
    place: Place,
    /// Bits to clear, then bits to set.
    clear: u32,
    set: u32,
    /// For a write that does not depend on what was there: which of the four
    /// bytes it changes.
    whole: Option<u8>,
    pub source: &'static str,
    pub purpose: &'static str,
}

/// A value on its way to its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Store {
    place: Place,
    value: u32,
    bytes: u8,
}

const ALL_BYTES: u8 = 0b1111;

impl Setting {
    /// Change some bits and keep the rest.
    const fn bits(
        place: Place,
        clear: u32,
        set: u32,
        source: &'static str,
        purpose: &'static str,
    ) -> Self {
        Self {
            place,
            clear,
            set,
            whole: None,
            source,
            purpose,
        }
    }

    /// Write these bytes of the register, whatever was there.
    const fn whole(
        place: Place,
        bytes: u8,
        value: u32,
        source: &'static str,
        purpose: &'static str,
    ) -> Self {
        Self {
            place,
            clear: u32::MAX,
            set: value,
            whole: Some(bytes),
            source,
            purpose,
        }
    }

    pub const fn place(&self) -> Place {
        self.place
    }

    /// Whether the register has to be read first.
    pub const fn needs_current(&self) -> bool {
        self.whole.is_none()
    }

    /// The value to write when the register holds `current`.
    pub const fn store(&self, current: u32) -> Store {
        Store {
            place: self.place,
            value: current & !self.clear | self.set,
            bytes: match self.whole {
                Some(bytes) => bytes,
                None => ALL_BYTES,
            },
        }
    }
}

impl Store {
    pub const fn place(&self) -> Place {
        self.place
    }

    pub const fn value(&self) -> u32 {
        self.value
    }

    pub const fn bytes(&self) -> u8 {
        self.bytes
    }

    /// The chip's one-millisecond count, worked out from a count the PHY
    /// gives. `None` if the PHY gives none; then it stays as it is.
    /// main.c:3434
    pub const fn timing(phy_count: u16, current: u16) -> Option<Self> {
        let count = (phy_count & 0x3fff) as u32;
        if count == 0 {
            return None;
        }
        Some(Self {
            place: Place::Ocp(Ocp::Rd412),
            value: current as u32 & 0xf000 | (16_000_000 / count) & 0x0fff,
            bytes: ALL_BYTES,
        })
    }

    /// Corner frequency of the transmit filter, worked out from a level the
    /// PHY gives: three less, four times side by side. phy_config.c:817
    pub const fn filter(phy_level: u16) -> Self {
        let level = ((phy_level & 0xf) as u32).saturating_sub(3);
        Self {
            place: Place::Phy(Phy::Filter),
            value: level * 0x1111,
            bytes: ALL_BYTES,
        }
    }
}

const NOT_STATED: &str = "Linux does not say";
const PCIE_PHY: &str = "tuning of the PCIe side; Linux does not say what each is for";

/// Before the reset. Close the receive gate, so that nothing comes in while
/// the chip is taken over.
pub static CLOSE_GATE: Setting = Setting::bits(
    Place::Direct(Direct::Gate),
    0,
    1 << 19,
    "main.c:2709",
    "nothing from the cable gets in",
);
/// Before the reset, with traffic off.
pub static LEAVE_OUT_OF_BAND: Setting = Setting::bits(
    Place::Direct(Direct::Controller),
    1 << 7,
    0,
    "main.c:5267",
    "the chip's own controller gives the queues to us",
);
/// After that, each followed by a wait for the chip's buffer list.
pub static BUFFER_LIST: [Setting; 2] = [
    Setting::bits(
        Place::Ocp(Ocp::Re8de),
        1 << 14,
        0,
        "main.c:5269",
        "the chip sets up its buffer list",
    ),
    Setting::bits(
        Place::Ocp(Ocp::Re8de),
        0,
        1 << 15,
        "main.c:5272",
        "the chip sets up its buffer list",
    ),
];

/// To the cable's PHY, before it is asked to negotiate. The filter's setting
/// ([`Store::filter`]) comes after the fourth.
pub static PHY: [Setting; 6] = [
    Setting::bits(
        Place::PhyWord(PhyWord::W808a),
        0x003f,
        0x000a,
        "phy_config.c:805",
        "channel estimation",
    ),
    Setting::bits(
        Place::PhyWord(PhyWord::W0811),
        0,
        0x0800,
        "phy_config.c:808",
        "self-tuning of resistors and amplifier",
    ),
    Setting::bits(
        Place::Phy(Phy::Ra42c),
        0,
        0x0002,
        "phy_config.c:809",
        "the same",
    ),
    Setting::bits(
        Place::Phy(Phy::Ra442),
        0,
        1 << 11,
        "phy_config.c:730",
        "10 Mb/s works",
    ),
    Setting::bits(
        Place::Phy(Phy::Ra442),
        1 << 7,
        0,
        "phy_config.c:827",
        "a PHY power saving mode off",
    ),
    // Two rows of Linux's in one: bit 0 (phy_config.c:830) and bit 2.
    Setting::bits(
        Place::Phy(Phy::Ra430),
        1 << 2 | 1 << 0,
        0,
        "phy_config.c:830, phy_config.c:725",
        "no dozing without a cable, no stopped clock at 10 Mb/s",
    ),
];
/// How many of [`PHY`] come before the filter.
pub const PHY_BEFORE_FILTER: usize = 4;

/// To the chip, after the reset, with the configuration lock open. The timing
/// value ([`Store::timing`]) comes after the first [`MAC_BEFORE_TIMING`].
pub static MAC: [Setting; 27] = [
    Setting::bits(
        Place::PciePhy(PciePhy::R1e),
        0x0800,
        0x0001,
        "main.c:3396",
        PCIE_PHY,
    ),
    Setting::bits(
        Place::PciePhy(PciePhy::R1d),
        0,
        0x0800,
        "main.c:3397",
        PCIE_PHY,
    ),
    Setting::whole(
        Place::PciePhy(PciePhy::R05),
        ALL_BYTES,
        0x2089,
        "main.c:3398",
        PCIE_PHY,
    ),
    Setting::whole(
        Place::PciePhy(PciePhy::R06),
        ALL_BYTES,
        0x5881,
        "main.c:3399",
        PCIE_PHY,
    ),
    Setting::whole(
        Place::PciePhy(PciePhy::R04),
        ALL_BYTES,
        0x854a,
        "main.c:3400",
        PCIE_PHY,
    ),
    Setting::whole(
        Place::PciePhy(PciePhy::R01),
        ALL_BYTES,
        0x068b,
        "main.c:3401",
        PCIE_PHY,
    ),
    Setting::whole(
        Place::Extended(Extended::Rc8),
        ALL_BYTES,
        0x0008_0002,
        "main.c:3026",
        "sizes of the receive queue",
    ),
    Setting::whole(
        Place::Extended(Extended::Re8),
        ALL_BYTES,
        0x0010_0006,
        "main.c:3027",
        "sizes of the transmit queue",
    ),
    Setting::whole(
        Place::Extended(Extended::Rcc),
        0b0001,
        0x38,
        "main.c:3034",
        "queue level at which a pause ends",
    ),
    Setting::whole(
        Place::Extended(Extended::Rd0),
        0b0001,
        0x48,
        "main.c:3035",
        "queue level at which a pause begins",
    ),
    Setting::bits(
        Place::Extended(Extended::Rdc),
        1 << 0,
        0,
        "main.c:1471",
        "restart of the packet filter, first half",
    ),
    Setting::bits(
        Place::Extended(Extended::Rdc),
        0,
        1 << 0,
        "main.c:1472",
        "restart of the packet filter, second half",
    ),
    Setting::bits(
        Place::Extended(Extended::Rdc),
        0,
        0x001c,
        "main.c:3414",
        NOT_STATED,
    ),
    Setting::whole(
        Place::Extended(Extended::R5f0),
        0b0011,
        0x4f87,
        "main.c:3416",
        NOT_STATED,
    ),
    Setting::bits(
        Place::Direct(Direct::Gate),
        1 << 19,
        0,
        "main.c:3418, main.c:2704",
        "the receive gate opens; the receiver is still off",
    ),
    Setting::whole(
        Place::Extended(Extended::Rc0),
        0b0011,
        0,
        "main.c:3420",
        NOT_STATED,
    ),
    Setting::whole(
        Place::Extended(Extended::Rb8),
        0b0011,
        0,
        "main.c:3421",
        NOT_STATED,
    ),
    // Two rows of Linux's in one: bit 6 (main.c:3425) and bit 7.
    Setting::bits(
        Place::Direct(Direct::Saving),
        1 << 7 | 1 << 6,
        0,
        "main.c:3425, main.c:3428",
        "PHY power-down and 10 Mb/s transmitter saving off",
    ),
    Setting::bits(
        Place::Extended(Extended::R1b0),
        1 << 12,
        0,
        "main.c:3430",
        NOT_STATED,
    ),
    Setting::bits(
        Place::Ocp(Ocp::Re056),
        0x00f0,
        0x0070,
        "main.c:3443",
        NOT_STATED,
    ),
    Setting::bits(
        Place::Ocp(Ocp::Re052),
        0x6000,
        0x8008,
        "main.c:3444",
        NOT_STATED,
    ),
    Setting::bits(
        Place::Ocp(Ocp::Re0d6),
        0x01ff,
        0x017f,
        "main.c:3445",
        NOT_STATED,
    ),
    Setting::bits(
        Place::Ocp(Ocp::Rd420),
        0x0fff,
        0x047f,
        "main.c:3446",
        NOT_STATED,
    ),
    Setting::whole(
        Place::Ocp(Ocp::Re63e),
        ALL_BYTES,
        1,
        "main.c:3448",
        "a pulse: on",
    ),
    Setting::whole(
        Place::Ocp(Ocp::Re63e),
        ALL_BYTES,
        0,
        "main.c:3449",
        "and off",
    ),
    Setting::whole(
        Place::Ocp(Ocp::Rc094),
        ALL_BYTES,
        0,
        "main.c:3450",
        NOT_STATED,
    ),
    Setting::whole(
        Place::Ocp(Ocp::Rc09e),
        ALL_BYTES,
        0,
        "main.c:3451",
        NOT_STATED,
    ),
];
/// How many of [`MAC`] come before the timing value.
pub const MAC_BEFORE_TIMING: usize = 19;

const _: () = {
    assert!(matches!(
        MAC[MAC_BEFORE_TIMING].place,
        Place::Ocp(Ocp::Re056)
    ));
    assert!(PHY_BEFORE_FILTER < PHY.len());
};

/// Every setting, in the order in which they are applied.
pub fn all() -> impl Iterator<Item = &'static Setting> {
    [&CLOSE_GATE, &LEAVE_OUT_OF_BAND]
        .into_iter()
        .chain(&BUFFER_LIST)
        .chain(&PHY)
        .chain(&MAC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_names_its_source_and_changes_something() {
        for row in all() {
            let named =
                row.source.starts_with("main.c:") || row.source.starts_with("phy_config.c:");
            assert!(named && !row.purpose.is_empty(), "{row:?}");
            assert!(row.clear | row.set != 0, "{row:?}");
        }
        assert_eq!(all().count(), 37);
    }

    #[test]
    fn a_row_keeps_the_bits_it_does_not_name() {
        for row in all().filter(|row| row.needs_current()) {
            let (zeros, ones) = (row.store(0).value(), row.store(u32::MAX).value());
            assert_eq!(zeros, row.set, "{row:?}");
            assert_eq!(ones, !row.clear | row.set, "{row:?}");
        }
        let whole = &MAC[2];
        assert_eq!(whole.store(0xffff).value(), 0x2089);
    }

    #[test]
    fn the_two_calibrations_are_worked_out_as_linux_does() {
        assert_eq!(Store::timing(0, 0x1234), None);
        assert_eq!(Store::timing(0xc000, 0x1234), None, "only 14 bits count");
        assert_eq!(Store::timing(8000, 0xf123).unwrap().value(), 0xf7d0);
        // Small counts give more than 12 bits; Linux cuts them off.
        assert_eq!(Store::timing(1, 0).unwrap().value(), 16_000_000 & 0xfff);
        for (level, value) in [(0, 0), (3, 0), (4, 0x1111), (0xfff9, 0x6666), (15, 0xcccc)] {
            assert_eq!(Store::filter(level).value(), value, "level {level}");
        }
    }
}
