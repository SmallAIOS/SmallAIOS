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
    /// How much of what nobody was given is looked at after signed firmware ran.
    WATCHED_MIB: u64 = 4;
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

    /// Written to [`MEMORY_FLUSH`] and [`CACHE_FLUSH`]. Done when both bits
    /// read 0.
    FLUSH_GO: u32 = 1;
    FLUSH_BUSY: u32 = 3;
    FLUSH_ROUNDS: u32 = 2000;
    FLUSH_ROUND_US: u64 = 5;

    /// For [`GSP_RESET`]. The PMU's has the same bit.
    GSP_HOLD: u32 = 1;
    GSP_RELEASE: u32 = 0;
    GSP_HOLD_US: u64 = 10;
    PMU_HELD_BIT: u32 = 0;
    /// In [`GSP_STATE`] and [`PMU_STATE`]: a chip for debugging, memories
    /// still being cleared, registers locked.
    CORE_DEBUG_BIT: u32 = 3;
    CORE_CLEARING_BIT: u32 = 12;
    CORE_LOCKED_BIT: u32 = 13;
    /// In [`GSP_SIZES`]: memory for code, then for data, in units of 256
    /// bytes.
    CORE_SIZE_MASK: u32 = 0x1ff;
    CORE_DATA_SIZE_SHIFT: u32 = 9;
    CORE_SIZE_UNIT: u32 = 256;

    /// For [`GSP_BOOT_CONFIG`]: a program for the RISC-V core that is in its
    /// memories already.
    BOOT_LOADED: u32 = 0x11;
    /// For [`GSP_CODE_PLACE`] and [`GSP_DATA_PLACE`]: go on after each word;
    /// the code is signed. And where the place itself is.
    PLACE_GOES_ON: u32 = 0x100_0000;
    PLACE_SIGNED: u32 = 0x1000_0000;
    PLACE_MASK: u32 = 0xff_fffc;

    /// In [`GSP_CPU`], and the PMU's.
    CORE_START: u32 = 1;
    CORE_HALTED_BIT: u32 = 4;
    /// In [`GSP_BOOT_RESULT`], and the PMU's. Any other value: not yet.
    BOOT_RESULT_MASK: u32 = 3;
    BOOT_FAILED: u32 = 2;
    BOOT_PASSED: u32 = 3;
    /// Longest waits for the GSP: cleared memories, boot ROM, halt.
    GSP_CLEARING_MS: u64 = 100;
    GSP_BOOT_MS: u64 = 1000;
    GSP_HALT_MS: u64 = 3000;

    /// What ACR leaves in [`GSP_MAILBOX_0`] if it fails: a signature it does
    /// not accept, a register it could not reach, its watchdog, an exception.
    ACR_SIGNATURE: u32 = 0x0b;
    ACR_REGISTER: u32 = 0x1b;
    ACR_WATCHDOG: u32 = 0x66;
    ACR_EXCEPTION: u32 = 0x84;

    /// In [`GSP_ECC`]: errors that could not be corrected.
    GSP_ECC_ERRORS: u32 = 0x3b00;
    /// How many of [`GSP_DMA`] we look at.
    GSP_DMA_SLOTS: u32 = 5;
    /// In each: which memory (0 the GPU's own, 1 through the CPU's
    /// caches, 2 beside them), and that addresses are physical.
    DMA_TARGET_MASK: u32 = 3;
    DMA_PHYSICAL_BIT: u32 = 2;
    /// In [`GSP_BUS_ERROR_STATE`] and [`FAULT_INFO`]: there was one.
    ERROR_VALID_BIT: u32 = 31;
    /// In [`FAULT_SOURCE_LOW`].
    FAULT_ENGINE_MASK: u32 = 0x1ff;

    /// The GPU's page tables. Which bits of its address each level looks at:
    /// from this one up to that of the level before.
    ROOT_SHIFT: u32 = 47;
    SECOND_SHIFT: u32 = 38;
    THIRD_SHIFT: u32 = 29;
    LAST_DIRECTORY_SHIFT: u32 = 21;
    PAGE_SHIFT: u32 = 12;
    /// How many bits the GPU's addresses have, and those of memory. The next
    /// bit of the latter is a switch and no address.
    PLACE_BITS: u32 = 49;
    MEMORY_BITS: u32 = 37;
    /// Nothing is mapped below.
    LOWEST_PLACE_KIB: u64 = 64;
    ENTRY_BYTES: u64 = 8;
    /// In the last directory, and where the half for small pages begins.
    LAST_DIRECTORY_ENTRY_BYTES: u64 = 16;
    SMALL_PAGES_HALF: u64 = 8;
    /// In an entry: the number of the page, system memory not through the
    /// CPU's caches, and not kept in the GPU's cache.
    ENTRY_ADDRESS_SHIFT: u32 = 8;
    ENTRY_IN_MEMORY: u64 = 6;
    ENTRY_UNCACHED: u64 = 8;
    /// In an entry for a page.
    PAGE_VALID: u64 = 1;
    PAGE_PRIVILEGED: u64 = 0x20;
    PAGE_READ_ONLY: u64 = 0x40;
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
    Gsp,
    Pmu,
    Cache,
    Clocks,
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
            Self::Gsp => "GSP",
            Self::Pmu => "PMU",
            Self::Cache => "GPU cache",
            Self::Clocks => "time stamps",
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
    /// Read, and written only with one half of the address of what ACR gets,
    /// after that was checked.
    LoaderLow,
    LoaderHigh,
    /// Read, and written only together with [`Use::LoadPort`]: where in a
    /// core's memory the next word goes.
    LoadPlace,
    /// Takes a checked file, word by word.
    LoadPort,
    /// Read, and written once in a boot, to start the signed loader.
    Start,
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
        !matches!(self.allowed, Use::Write | Use::LoadPort)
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

    // From step 4 on.
    GSP_RISCV_ON: Fuses, Read, "fuse GSP has a RISC-V core" = 0x820afc;
    GSP_FALCON_OFF: Fuses, Read, "fuse GSP has no falcon core" = 0x820b1c;
    PMU_RESET: Pmu, Read, "PMU reset" = 0x10a3c0;
    PMU_STATE: Pmu, Read, "PMU state" = 0x10a0f4;
    PMU_CPU: Pmu, Read, "PMU core" = 0x10b388;
    PMU_BOOT_RESULT: Pmu, Read, "PMU boot ROM result" = 0x10b65c;
    PMU_BUS_ERROR: Pmu, Read, "PMU bus error" = 0x10a7b0;
    PMU_BUS_ERROR_FECS: Pmu, Read, "PMU bus error, by the ring" = 0x10a988;
    PMU_BUS_ERROR_HOST: Pmu, Read, "PMU bus error, by the host" = 0x10a990;
    /// Wait for the GPU's own writes to reach its cache; write that cache to
    /// memory.
    MEMORY_FLUSH: Cache, Both, "memory flush" = 0x070000;
    CACHE_FLUSH: Cache, Both, "flush of the GPU's cache" = 0x070010;
    GSP_RESET: Gsp, Write, "GSP reset" = 0x1103c0;
    GSP_STATE: Gsp, Read, "GSP state" = 0x1100f4;
    GSP_SIZES: Gsp, Read, "sizes of the GSP's memories" = 0x110108;
    /// The address of ACR's descriptor, then what ACR has to say.
    GSP_MAILBOX_0: Gsp, LoaderLow, "GSP mailbox 0" = 0x110040;
    GSP_MAILBOX_1: Gsp, LoaderHigh, "GSP mailbox 1" = 0x110044;
    GSP_BOOT_CONFIG: Gsp, Both, "GSP boot configuration" = 0x111668;
    GSP_CODE_PLACE: Gsp, LoadPlace, "place in the GSP's code memory" = 0x110180;
    GSP_CODE: Gsp, LoadPort, "the GSP's code memory" = 0x110184;
    GSP_DATA_PLACE: Gsp, LoadPlace, "place in the GSP's data memory" = 0x1101c0;
    GSP_DATA: Gsp, LoadPort, "the GSP's data memory" = 0x1101c4;
    GSP_CPU: Gsp, Start, "GSP core" = 0x111388;
    GSP_BOOT_RESULT: Gsp, Read, "GSP boot ROM result" = 0x11165c;
    GSP_ECC: Gsp, Read, "memory errors of the GSP" = 0x110878;
    // The rest only tells more about a failure.
    GSP_INTERRUPTS: Gsp, Read, "GSP interrupts" = 0x110008;
    GSP_INTERRUPT_MASK: Gsp, Read, "GSP interrupt mask" = 0x111528;
    GSP_INTERRUPT_TARGET: Gsp, Read, "GSP interrupt target" = 0x11152c;
    GSP_BUS_ERROR_ADDRESS: Gsp, Read, "GSP bus error, address" = 0x110168;
    GSP_BUS_ERROR_STATE: Gsp, Read, "GSP bus error, state" = 0x11016c;
    GSP_DMA: Gsp, Read, "GSP memory access" = 0x110600, GSP_DMA_SLOTS;
    FAULT_ADDRESS_LOW: MemoryUnit, Read, "memory fault, address low" = 0x100e4c;
    FAULT_ADDRESS_HIGH: MemoryUnit, Read, "memory fault, address high" = 0x100e50;
    FAULT_SOURCE_LOW: MemoryUnit, Read, "memory fault, source low" = 0x100e54;
    FAULT_SOURCE_HIGH: MemoryUnit, Read, "memory fault, source high" = 0x100e58;
    FAULT_INFO: MemoryUnit, Read, "memory fault, information" = 0x100e5c;
    FAULT_STATE: MemoryUnit, Read, "memory fault, state" = 0x100e60;
    CACHE_SETTINGS: Cache, Read, "cache settings" = 0x17e39c;
    TIME_STAMPS: Clocks, Read, "time stamp control" = 0x00cc8c;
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

/// All that step 4 may touch.
pub const STEP_4: &[Register] = &[
    WPR1_START,
    WPR1_END,
    GSP_RISCV_ON,
    GSP_FALCON_OFF,
    PMU_RESET,
    PMU_STATE,
    PMU_CPU,
    PMU_BOOT_RESULT,
    PMU_BUS_ERROR,
    PMU_BUS_ERROR_FECS,
    PMU_BUS_ERROR_HOST,
    MEMORY_FLUSH,
    CACHE_FLUSH,
    GSP_RESET,
    GSP_STATE,
    GSP_SIZES,
    GSP_MAILBOX_0,
    GSP_MAILBOX_1,
    GSP_BOOT_CONFIG,
    GSP_CODE_PLACE,
    GSP_CODE,
    GSP_DATA_PLACE,
    GSP_DATA,
    GSP_CPU,
    GSP_BOOT_RESULT,
    GSP_ECC,
    GSP_INTERRUPTS,
    GSP_INTERRUPT_MASK,
    GSP_INTERRUPT_TARGET,
    GSP_BUS_ERROR_ADDRESS,
    GSP_BUS_ERROR_STATE,
    GSP_DMA,
    FAULT_ADDRESS_LOW,
    FAULT_ADDRESS_HIGH,
    FAULT_SOURCE_LOW,
    FAULT_SOURCE_HIGH,
    FAULT_INFO,
    FAULT_STATE,
    CACHE_SETTINGS,
    TIME_STAMPS,
    UNITS_ON,
    RING_COMMAND,
    RING_ERROR,
    RING_ERROR_GPCS,
    BUS_ERRORS,
    FENCE_SYS,
    FENCE_GPCS,
    REFUSED_SYS_ADDRESS,
    REFUSED_SYS_CODE,
    REFUSED_GPC0_ADDRESS,
    REFUSED_GPC0_CODE,
];
