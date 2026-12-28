// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Every number of the Orin's GPU that the driver uses. Each has a row in
//! `sources.md` of OpenSpec `orin-ga10b-compute-v1`, compared by a test.
//! Other files of this driver hold no such number; the test checks that, too.

smallaios_kernel::sourced! {
    /// The register window, from the device tree.
    WINDOW_BASE: u64 = 0x1700_0000;
    WINDOW_MIB: u64 = 16;

    /// Where the chip's number is in [`IDENTITY`].
    CHIP_SHIFT: u32 = 20;
    CHIP_MASK: u32 = 0x1ff;
    CHIP_GA10B: u32 = 0x17b;

    /// The bits of the two fuses that are judged by one bit.
    PROTECTED_MEMORY_BIT: u32 = 0;
    AUTO_FETCH_OFF_BIT: u32 = 0;

    /// Written to [`RING_COMMAND`] to start the register ring.
    RING_START: u32 = 4;
    RING_CONNECTED_BIT: u32 = 0;
    RING_ROUNDS: u32 = 60;
    RING_ROUND_US: u64 = 500;

    /// Where the number of TPCs is in [`GPC0_UNITS`].
    TPCS_MASK: u32 = 0x1f;

    /// Turns the two bounds of the protected memory into addresses.
    WPR_SHIFT: u32 = 4;
    WPR_MASK: u32 = 0xfff_ffff;
    WPR_UNIT_SHIFT: u32 = 12;

    /// The upper half of what a register reads that does not exist.
    NO_REGISTER: u32 = 0xbadf;

    /// The memory for the GPU, see [`super::region`].
    REGION_MIB: u64 = 64;
    REGION_ALIGN_MIB: u64 = 2;
    GUARD_MIB: u64 = 1;
    /// Nothing of it lies at or above this address.
    REGION_BELOW: u64 = 0x2_8000_0000;
}

pub const WINDOW_SIZE: u64 = WINDOW_MIB << 20;

/// A part of the GPU. The first access to each is announced on serial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Identity,
    Fuses,
    Interrupts,
    Ring,
    Gpc0,
    MemoryUnit,
}

impl Unit {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Fuses => "fuses",
            Self::Interrupts => "interrupt master",
            Self::Ring => "register ring",
            Self::Gpc0 => "GPC 0",
            Self::MemoryUnit => "memory unit",
        }
    }
}

/// What a register may be used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Read,
    Write,
    Both,
}

/// A register. The fields are private, so this file defines all there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register {
    name: &'static str,
    offset: u32,
    unit: Unit,
    allowed: Use,
}

impl Register {
    pub const fn name(&self) -> &'static str {
        self.name
    }
    pub const fn offset(&self) -> u32 {
        self.offset
    }
    pub const fn unit(&self) -> Unit {
        self.unit
    }
    pub const fn may_read(&self) -> bool {
        !matches!(self.allowed, Use::Write)
    }
    pub const fn may_write(&self) -> bool {
        !matches!(self.allowed, Use::Read)
    }

    #[cfg(test)]
    pub(super) const fn invented(name: &'static str, offset: u32, allowed: Use) -> Self {
        Self {
            name,
            offset,
            unit: Unit::Fuses,
            allowed,
        }
    }
}

macro_rules! registers {
    ($($(#[$doc:meta])* $name:ident: $unit:ident, $allowed:ident, $text:literal = $offset:literal;)*) => {
        $($(#[$doc])* pub const $name: Register = Register {
            name: $text,
            offset: $offset,
            unit: Unit::$unit,
            allowed: Use::$allowed,
        };)*
        /// Name and offset of every register above.
        pub const REGISTERS: &[(&str, u64)] = &[$((stringify!($name), $offset)),*];
    };
}

registers! {
    IDENTITY: Identity, Read, "chip identity" = 0x000000;
    FUSE_SECURE_MODE: Fuses, Read, "fuse secure mode" = 0x820434;
    FUSE_SOURCE_ISOLATION: Fuses, Read, "fuse source isolation" = 0x820410;
    FUSE_PROTECTED_MEMORY: Fuses, Read, "fuse protected memory" = 0x8205ec;
    FUSE_AUTO_FETCH_OFF: Fuses, Read, "fuse auto-fetch off" = 0x820684;
    FUSE_DEBUG_MODE: Fuses, Read, "fuse debug mode" = 0x821040;
    /// One bit for each GPC that is switched off.
    FUSE_GPCS_OFF: Fuses, Read, "fuse GPCs off" = 0x820c1c;
    /// All ones mask every interrupt.
    INTERRUPTS_OFF: Interrupts, Write, "interrupt master, clear" = 0xb81610;
    RING_COMMAND: Ring, Both, "ring command" = 0x12004c;
    RING_RESULT: Ring, Read, "ring result" = 0x120050;
    RING_ERROR: Ring, Read, "ring error status" = 0x120058;
    /// Behind the ring.
    GPC0_UNITS: Gpc0, Read, "units of GPC 0" = 0x502608;
    WPR1_START: MemoryUnit, Read, "protected memory start" = 0x1fa81c;
    WPR1_END: MemoryUnit, Read, "protected memory end" = 0x1fa820;
}

/// All that step 2 may touch.
pub const STEP_2: &[Register] = &[
    IDENTITY,
    FUSE_SECURE_MODE,
    FUSE_SOURCE_ISOLATION,
    FUSE_PROTECTED_MEMORY,
    FUSE_AUTO_FETCH_OFF,
    FUSE_DEBUG_MODE,
    FUSE_GPCS_OFF,
    INTERRUPTS_OFF,
    RING_COMMAND,
    RING_RESULT,
    RING_ERROR,
    GPC0_UNITS,
    WPR1_START,
    WPR1_END,
];
