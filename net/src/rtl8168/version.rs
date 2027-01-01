// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Which chip this is. Source names are explained in [`super::regs`].

/// One chip version the driver knows.
#[derive(Debug, PartialEq, Eq)]
pub struct ChipVersion {
    pub name: &'static str,
    /// The version number ("XID") under which Linux lists it.
    xid: u16,
    /// Whether the start-up and PHY settings of this version are in the
    /// driver. Without them [`super::Rtl8168::new`] gives a driver that
    /// refuses the chip before writing to it.
    pub settings_known: bool,
}

/// Bits of the version number that Linux compares. main.c:2259
const XID_COMPARED: u16 = 0x7cf;

/// Known versions.
///
/// The first is the board's: the read-only probe found `0x541` there on
/// 2027-01-01 (`orin-ethernet-rtl8168-v1`, design D1). Which of Realtek's
/// variants it is, is not known yet (task 1.2).
static VERSIONS: [ChipVersion; 1] = [ChipVersion {
    name: "RTL8168H", // main.c:133
    xid: 0x541,       // main.c:2259
    // Task 3.7 adds the settings once the board's variant is known.
    settings_known: false,
}];

/// The version number in the transmit configuration register: bits 20 to 31
/// without bits 24 and 25, which are settings. main.c:5422
pub const fn xid(tx_config: u32) -> u16 {
    (tx_config >> 20) as u16 & 0xfcf
}

/// The table entry for a version number.
pub fn lookup(xid: u16) -> Option<&'static ChipVersion> {
    VERSIONS.iter().find(|v| v.xid == xid & XID_COMPARED)
}

/// Realtek's number for the variant, from the register that tells later
/// versions of the same XID apart. Only for the log. r8168_n.c:8624
pub const fn realtek_method(variant: u8) -> u8 {
    match variant {
        0x01 => 35,
        0x03 => 36,
        _ => 30,
    }
}
