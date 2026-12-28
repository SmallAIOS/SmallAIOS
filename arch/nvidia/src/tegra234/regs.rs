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

    /// The upper half of what a register reads that does not exist or may not
    /// be read, and of what the bus says when nobody answers.
    NO_REGISTER: u32 = 0xbadf;
    NO_ANSWER: u32 = 0xbad0;

    /// The memory for the GPU, see [`super::region`].
    REGION_MIB: u64 = 64;
    REGION_ALIGN_MIB: u64 = 2;
    GUARD_MIB: u64 = 1;
    /// Nothing of it lies at or above this address.
    REGION_BELOW: u64 = 0x2_8000_0000;

    /// The kinds of bus error to record, for [`BUS_ERRORS_ON`].
    BUS_ERROR_KINDS: u32 = 0x9c00_01fc;

    /// Fields of [`DEVICE_TABLE`].
    TABLE_VERSION_MASK: u32 = 0xf;
    TABLE_VERSION: u32 = 2;
    TABLE_ROWS_SHIFT: u32 = 20;
    TABLE_ROWS_MOST: u32 = 256;
    /// A device has several rows. In each: another one follows.
    ROW_MORE_BIT: u32 = 31;
    DEVICE_ROWS_MOST: u32 = 3;
    /// In a device's first row. Graphics engines are type 0.
    DEVICE_TYPE_SHIFT: u32 = 24;
    DEVICE_TYPE_MASK: u32 = 0x7f;
    DEVICE_GRAPHICS: u32 = 0;
    DEVICE_NUMBER_SHIFT: u32 = 16;
    DEVICE_NUMBER_MASK: u32 = 0xff;
    /// In its second.
    DEVICE_IS_ENGINE_BIT: u32 = 30;
    DEVICE_RESET_MASK: u32 = 0xff;
    /// The graphics engine's bit in [`ENGINES_ON`].
    GRAPHICS_RESET: u32 = 12;

    /// How many engines [`ENGINE_CLOCKS`] has a register for, which one is
    /// the graphics engine's, and what its state "stopped" is.
    ENGINE_CLOCK_SLOTS: u32 = 6;
    GRAPHICS_CLOCK_SLOT: u32 = 0;
    ENGINE_CLOCK_MASK: u32 = 3;
    ENGINE_CLOCK_STOPPED: u32 = 2;

    /// The number of cache slices, in three registers.
    SLICES_MASK: u32 = 0x1f;

    /// How the memory unit takes the address of a page.
    FLUSH_PAGE_SHIFT: u32 = 8;
    DEBUG_PAGE_SHIFT: u32 = 12;
    DEBUG_PAGE_FIELD: u32 = 4;
    /// In system memory, and not through the CPU's caches.
    DEBUG_PAGE_IN_MEMORY: u32 = 3;

    /// For [`GPCS_RESET`], and the bit of [`GPC0_RESET`].
    GPCS_HOLD: u32 = 0;
    GPCS_RELEASE: u32 = 1;
    GPC_RUNS: u32 = 1;
    GPCS_HOLD_US: u64 = 20;

    /// Channels and semaphores may reach the graphics engine.
    CHANNEL_ACCESS: u32 = 0x1_0001;
    /// In [`FECS_MEMORY`] and [`GPCCS_MEMORY`]: data and code still being
    /// cleared.
    MEMORY_CLEARING: u32 = 6;
    GRAPHICS_BUSY: u32 = 1;

    /// How often to look in a wait of step 3, and with what pause.
    ROUND_US: u64 = 100;
    ENGINE_ROUNDS: u32 = 100;
    GPC_ROUNDS: u32 = 10;
    CLEARING_ROUNDS: u32 = 500;
    IDLE_MS: u64 = 1000;

    /// In [`RING_ERROR`]: faults of the ring itself, and a refused write in
    /// the system part. In [`RING_ERROR_GPCS`]: a refused write in GPC 0.
    RING_FAULTS: u32 = 0x1f;
    REFUSED_SYS_BIT: u32 = 8;
    REFUSED_GPC0_BIT: u32 = 0;
    /// Written to [`RING_COMMAND`] to clear both.
    RING_COMMAND_MASK: u32 = 0x3f;
    RING_ACKNOWLEDGE: u32 = 2;
    ACKNOWLEDGE_ROUNDS: u32 = 100;
    ACKNOWLEDGE_ROUND_US: u64 = 20;

    /// The netlist file: length, version, number of regions, and which region
    /// numbers, by bit.
    NETLIST_BYTES: u64 = 136_048;
    NETLIST_VERSION: u32 = 0;
    NETLIST_REGIONS: u32 = 49;
    NETLIST_IDS: u64 = 0x6ff_3ffd_f7f7_f8bf;
    /// Those that consist of single words, and those of pairs. All others are
    /// of three words.
    NETLIST_WORD_IDS: u64 = 0x7_800f;
    NETLIST_PAIR_IDS: u64 = 0xf_0000_1000_0090;
    /// Bytes of its header, of a row of its table (number, size, offset), and
    /// of an entry of a register list (address, value).
    NETLIST_HEADER: u64 = 8;
    NETLIST_ROW: u64 = 12;
    NETLIST_ENTRY: u64 = 8;
    NETLIST_ALIGN: u64 = 8;

    /// The programs in the netlist file, regions 0 to 3: bytes of each.
    FECS_DATA_BYTES: usize = 5632;
    FECS_CODE_BYTES: usize = 35_072;
    GPCCS_DATA_BYTES: usize = 4096;
    GPCCS_CODE_BYTES: usize = 20_224;

    /// The other firmware files of step 4: bytes of each.
    ACR_TEXT_BYTES: usize = 28_672;
    ACR_DATA_BYTES: usize = 9472;
    ACR_MANIFEST_BYTES: usize = 2048;
    PMU_IMAGE_BYTES: usize = 155_648;
    PMU_DESCRIPTOR_BYTES: usize = 76;
    SIGNATURE_BYTES: usize = 2248;
    BOOT_FILE_BYTES: usize = 272;

    /// The programs that ACR checks, and what ends their list.
    ID_PMU: u32 = 13;
    ID_GPCCS: u32 = 3;
    ID_FECS: u32 = 2;
    ID_END: u32 = 0xffff_ffff;

    /// A signature file: kind and version, then its fields and where each is.
    SIGNATURE_KIND: u16 = 1;
    SIGNATURE_VERSION: u16 = 2;
    SIGNATURE_SIZE_AT: usize = 4;
    SIGNATURE_ID_AT: usize = 8;
    SIGNATURE_PRODUCTION_AT: usize = 12;
    SIGNATURE_LENGTH_AT: usize = 16;
    /// Four of them, with this many bytes for each, of which so many are used.
    SIGNATURES_AT: usize = 20;
    SIGNATURE_COUNT: usize = 4;
    SIGNATURE_LENGTH: usize = 512;
    SIGNATURE_USED: usize = 384;
    SIGNATURE_DEPENDENCIES_AT: usize = 2168;
    SIGNATURE_PROGRAM_VERSION_AT: usize = 2176;
    SIGNATURE_ENCRYPTED_AT: usize = 2184;

    /// A boot file: a header of four words, then the loader. Where each loader
    /// goes in its core's memory for code.
    BOOT_HEADER_BYTES: usize = 16;
    LOADER_BYTES: usize = 0x100;
    GPCCS_LOADER_PLACE: u32 = 0x3800;
    FECS_LOADER_PLACE: u32 = 0x9e00;

    /// The PMU's descriptor file: its version, how much of it ACR gets, and
    /// where its flag for the monitor is.
    PMU_DESCRIPTOR_VERSION: u32 = 4;
    PMU_DESCRIPTOR_USED: usize = 60;
    PMU_MONITOR_AT: usize = 56;

    /// The image for ACR. Every start is a multiple of the first, a program's
    /// one of the second.
    IMAGE_ALIGN: usize = 256;
    IMAGE_PROGRAM_ALIGN: usize = 4096;
    IMAGE_ENTRY_BYTES: usize = 24;
    IMAGE_HEADER_BYTES: usize = 2296;
    /// Behind each program, for its loader. Nothing to do with the loader's
    /// own size.
    IMAGE_SLOT_BYTES: usize = 256;
    /// Behind the PMU's program.
    IMAGE_PMU_RESERVE: usize = 0x8000;
    IMAGE_BYTES: usize = 0x4_1100;
    /// In an entry: the GSP starts it; its state is "to be copied".
    IMAGE_OWNER_GSP: u32 = 1;
    IMAGE_STATE_COPY: u32 = 1;
    /// In a header: through registers and not by the core itself.
    IMAGE_LOAD_BY_REGISTERS: u32 = 8;
    /// In a loader's descriptor.
    LOADER_ARGUMENTS: u32 = 1;
    /// In ACR's own.
    ACR_REGIONS: u32 = 1;
}

/// First and last address of some registers.
pub type Block = (u32, u32);

/// A region of the netlist file that is a list of registers to write.
#[derive(Debug, PartialEq, Eq)]
pub struct List {
    pub id: u32,
    pub bytes: u32,
    /// Its addresses lie in here.
    pub blocks: &'static [Block],
}

/// The lists, in the order in which they are written.
pub const LISTS: [List; 4] = [
    List {
        id: 48,
        bytes: 1064,
        blocks: &[
            (0x400080, 0x40009f),
            (0x400120, 0x40014f),
            (0x404000, 0x4041ff),
            (0x404490, 0x4046ff),
            (0x405b00, 0x405bff),
            (0x407000, 0x4070ff),
            (0x40a200, 0x40a2ff),
            (0x40a700, 0x40a8ff),
            (0x418c00, 0x418cff),
            (0x419000, 0x4190ff),
            (0x419a00, 0x419cff),
            (0x419e00, 0x419eff),
        ],
    },
    List {
        id: 49,
        bytes: 2960,
        blocks: &[
            (0x405800, 0x405aff),
            (0x406000, 0x4060ff),
            (0x406400, 0x4064ff),
            (0x407800, 0x4078ff),
            (0x408000, 0x4080ff),
            (0x418000, 0x4181ff),
            (0x418380, 0x4184ff),
            (0x418600, 0x41887f),
            (0x4188c0, 0x4189ff),
            (0x418b00, 0x418fff),
            (0x419800, 0x4198ff),
            (0x41bc00, 0x41bcff),
            (0x41be00, 0x41bfff),
        ],
    },
    List {
        id: 50,
        bytes: 600,
        blocks: &[
            (0x400100, 0x400103),
            (0x400144, 0x400147),
            (0x404500, 0x4045ff),
            (0x40a200, 0x40a2ff),
            (0x40a800, 0x40a8ff),
            (0x419900, 0x4199ff),
            (0x419b00, 0x419bff),
            (0x481b00, 0x481bff),
        ],
    },
    List {
        id: 51,
        bytes: 32,
        blocks: &[
            (0x418100, 0x4181ff),
            (0x418900, 0x4189ff),
            (0x419800, 0x4198ff),
        ],
    },
];

/// No list may write here, whatever its blocks say. The single registers are
/// the address registers that NVIDIA's header names, and the sizes that belong
/// to two of them (0x4181dc, 0x419e04). The header names more sizes.
pub const DENIED: &[Block] = &[
    (0x000000, 0x3fffff),
    (0x500000, 0xffffff),
    (0x400200, 0x40020f),
    (0x400500, 0x400507),
    (0x404488, 0x40448f),
    (0x409000, 0x409fff),
    (0x4182c0, 0x41833f),
    (0x418880, 0x4188bf),
    (0x41a000, 0x41afff),
    (0x408004, 0x408007),
    (0x40800c, 0x40800f),
    (0x408070, 0x408073),
    (0x4181d8, 0x4181db),
    (0x4181dc, 0x4181df),
    (0x418810, 0x418813),
    (0x418e24, 0x418e27),
    (0x419004, 0x419007),
    (0x419034, 0x419037),
    (0x419848, 0x41984b),
    (0x419c2c, 0x419c2f),
    (0x419e00, 0x419e03),
    (0x419e04, 0x419e07),
];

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
    Bus,
    Engines,
    DeviceTable,
    EngineClocks,
    Gpcs,
    Graphics,
    Fecs,
    Gpccs,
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
            Self::Bus => "bus",
            Self::Engines => "engine switches",
            Self::DeviceTable => "device table",
            Self::EngineClocks => "engine clocks",
            Self::Gpcs => "all GPCs",
            Self::Graphics => "graphics engine",
            Self::Fecs => "FECS",
            Self::Gpccs => "GPCCS",
        }
    }
}

/// What a register may be used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Read,
    Write,
    Both,
    /// Read, and written only with the address of a page of the GPU's memory,
    /// in one of two forms.
    FlushPage,
    DebugPage,
}

/// A register, or a row of them that differ only in their number. The fields
/// are private, so this file defines all there are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Register {
    name: &'static str,
    offset: u32,
    unit: Unit,
    allowed: Use,
    rows: u32,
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
        matches!(self.allowed, Use::Write | Use::Both)
    }
    pub const fn allowed(&self) -> Use {
        self.allowed
    }
    /// One register of a row.
    pub fn row(&self, index: u32) -> Option<Self> {
        (index < self.rows).then(|| Self {
            offset: self.offset + 4 * index,
            rows: 1,
            ..*self
        })
    }
    /// Whether `other` is this register or one of this row.
    pub fn covers(&self, other: &Self) -> bool {
        let index = other.offset.wrapping_sub(self.offset) / 4;
        self == other || self.row(index).as_ref() == Some(other)
    }

    #[cfg(test)]
    pub(super) const fn invented(name: &'static str, offset: u32, allowed: Use) -> Self {
        Self {
            name,
            offset,
            unit: Unit::Fuses,
            allowed,
            rows: 1,
        }
    }
}

macro_rules! rows {
    () => {
        1
    };
    ($rows:expr) => {
        $rows
    };
}

macro_rules! registers {
    ($($(#[$doc:meta])* $name:ident: $unit:ident, $allowed:ident, $text:literal
        = $offset:literal $(, $rows:expr)?;)*) => {
        $($(#[$doc])* pub const $name: Register = Register {
            name: $text,
            offset: $offset,
            unit: Unit::$unit,
            allowed: Use::$allowed,
            rows: rows!($($rows)?),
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

    // From step 3 on.
    DEVICE_TABLE: DeviceTable, Read, "device table size" = 0x0224fc;
    DEVICE_ROWS: DeviceTable, Read, "device table row" = 0x022800, TABLE_ROWS_MOST;
    /// One bit for each GPC that refused a write.
    RING_ERROR_GPCS: Ring, Read, "ring error status of the GPCs" = 0x12005c;
    RING_SLICES: Ring, Read, "ring's count of cache slices" = 0x12006c;
    /// To clear a bit, write it back.
    BUS_ERRORS: Bus, Both, "bus errors" = 0x001100;
    BUS_ERRORS_ON: Bus, Both, "bus error enables" = 0x001140;
    /// Only looked at.
    UNITS_ON: Engines, Read, "unit enables" = 0x000200;
    /// One bit for each engine that is out of reset. Not all are ours.
    ENGINES_ON: Engines, Both, "engine enables" = 0x000600;
    ENGINE_CLOCKS: EngineClocks, Read, "engine clock control" = 0x020200, ENGINE_CLOCK_SLOTS;
    /// The GPU writes to this page whenever it flushes its cache.
    FLUSH_PAGE: MemoryUnit, FlushPage, "flush page" = 0x100c10;
    DEBUG_WRITE_PAGE: MemoryUnit, DebugPage, "debug page for writes" = 0x100cc8;
    DEBUG_READ_PAGE: MemoryUnit, DebugPage, "debug page for reads" = 0x100ccc;
    HUB_SLICES: MemoryUnit, Read, "hub's count of cache slices" = 0x100800;
    MMU_SLICES: MemoryUnit, Read, "memory unit's count of cache slices" = 0x100ec0;
    GPCS_RESET: Gpcs, Both, "reset of all GPCs" = 0x41a610;
    GPC0_RESET: Gpc0, Read, "reset of GPC 0" = 0x502610;
    FECS_MEMORY: Fecs, Read, "FECS memory state" = 0x40910c;
    GPCCS_MEMORY: Gpccs, Read, "GPCCS memory state" = 0x41a10c;
    GR_CHANNEL_ACCESS: Graphics, Both, "channel access" = 0x400500;
    GR_STATUS: Graphics, Read, "graphics engine status" = 0x400700;
    /// Reading a fence waits for all writes before it. What it reads means
    /// nothing.
    FENCE_SYS: Ring, Read, "fence of the system part" = 0x1221fc;
    FENCE_GPCS: Ring, Read, "fence of the GPCs" = 0x1241fc;
    /// Only after a refused write.
    REFUSED_SYS_ADDRESS: Ring, Read, "refused address, system part" = 0x122120;
    REFUSED_SYS_CODE: Ring, Read, "refusal code, system part" = 0x12212c;
    REFUSED_GPC0_ADDRESS: Ring, Read, "refused address, GPC 0" = 0x124120;
    REFUSED_GPC0_CODE: Ring, Read, "refusal code, GPC 0" = 0x12412c;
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

/// All that step 3 may touch, the register lists apart.
pub const STEP_3: &[Register] = &[
    DEVICE_TABLE,
    DEVICE_ROWS,
    RING_COMMAND,
    RING_ERROR,
    RING_ERROR_GPCS,
    RING_SLICES,
    BUS_ERRORS,
    BUS_ERRORS_ON,
    UNITS_ON,
    ENGINES_ON,
    ENGINE_CLOCKS,
    FLUSH_PAGE,
    DEBUG_WRITE_PAGE,
    DEBUG_READ_PAGE,
    HUB_SLICES,
    MMU_SLICES,
    GPCS_RESET,
    GPC0_RESET,
    FECS_MEMORY,
    GPCCS_MEMORY,
    GR_CHANNEL_ACCESS,
    GR_STATUS,
    FENCE_SYS,
    FENCE_GPCS,
    REFUSED_SYS_ADDRESS,
    REFUSED_SYS_CODE,
    REFUSED_GPC0_ADDRESS,
    REFUSED_GPC0_CODE,
];
