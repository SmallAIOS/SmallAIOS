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

    /// Step 5. What the PMU's program is told when it starts: bytes, and where
    /// each thing is. The other bytes are zero.
    TOLD_BYTES: u32 = 184;
    TOLD_MAGIC: u32 = 0x4e56_524d;
    TOLD_SIZE_AT: usize = 4;
    TOLD_VERSION: u32 = 0x1_0000;
    TOLD_DUMP_AT: usize = 8;
    TOLD_DUMP_BYTES_AT: usize = 0x10;
    TOLD_CLOCK_AT: usize = 0x78;
    TOLD_CLOCK_HZ: u32 = 204_000_000;
    TOLD_TRACE_AT: usize = 0x7c;
    TOLD_SURFACE_AT: usize = 0xa4;
    TOLD_INSTANCE_AT: usize = 0xb4;
    /// With a size: through the page tables. With the number of the instance
    /// block's page: valid, in memory and not through the CPU's caches.
    TOLD_THROUGH_TABLES: u32 = 0x100_0000;
    TOLD_INSTANCE: u32 = 0x7000_0000;
    /// Added to the address of all this, in the PMU's mailboxes.
    TOLD_PREFIX: u64 = 0x8060_0000_0000_0000;
    /// The other memory it gets, and where its page tables show it.
    PMU_DUMP_BYTES: u32 = 8192;
    PMU_TRACE_BYTES: u32 = 0x4000;
    PMU_SURFACE_BYTES: u32 = 0x10_0000;
    PMU_SURFACE_PLACE: u64 = 0x20_0000;
    PMU_TRACE_PLACE: u64 = 0x31_0000;
    PMU_TABLE_PAGES: u64 = 5;
    /// In the surface: our commands, its messages, and its own address.
    COMMANDS_AT: usize = 0x8200;
    COMMAND_BYTES: usize = 2048;
    MESSAGES_AT: usize = 0x1_0200;
    MESSAGE_BYTES: usize = 64;
    QUEUE_LENGTH: u32 = 16;
    SURFACE_SELF_AT: usize = 0x1_0600;

    /// The instance block: where the root of the page tables is and how (in
    /// memory beside the CPU's caches, volatile, format 2, big pages of
    /// 64 KiB), its mark, and 64 address spaces of which only the first is
    /// used.
    INSTANCE_ROOT_AT: usize = 0x200;
    INSTANCE_ROOT_FORM: u32 = 0xc07;
    INSTANCE_MARK_AT: usize = 0x20c;
    INSTANCE_MARK: u32 = 0xcafe_ca11;
    INSTANCE_IN_USE_AT: usize = 0x298;
    INSTANCE_SPACES_AT: usize = 0x2a0;
    INSTANCE_SPACES: usize = 64;
    INSTANCE_SPACE_BYTES: usize = 16;
    INSTANCE_NO_SPACE: u32 = 1;

    /// Set in [`CACHE_MANAGEMENT`]; for [`MMU_CONTROL`], which atomic mode;
    /// and the same for [`HUB_ATOMIC`]. How many hubs [`HUBS`] says.
    CACHE_MANAGEMENT_ON: u32 = 0xa0_0000;
    ATOMIC_MASK: u32 = 0xb00_0000;
    ATOMIC_MODE: u32 = 0x200_0000;
    HUBS_SHIFT: u32 = 1;
    HUBS_MASK: u32 = 3;
    /// In [`MMU_CONTROL`]: room for a request, and all of them done.
    MMU_ROOM: u32 = 0xff_0000;
    MMU_DONE: u32 = 0x8000;
    /// For [`TABLES_ROOT`], as the pages of [`DEBUG_WRITE_PAGE`], and
    /// [`TABLES_FORGET`]: everything.
    TABLES_ROOT_IN_MEMORY: u32 = 2;
    TABLES_FORGET_ALL: u32 = 0x8000_0001;
    MMU_MS: u64 = 50;

    /// The bits of [`PES_TPCS`], one for each TPC, and of [`PES_LIVE`]. We
    /// know a GPC of two PES and four TPCs.
    PES_TPCS_MASK: u32 = 0xff;
    PES_LIVE_MASK: u32 = 0xf;
    PES_COUNT: u32 = 2;
    TPC_COUNT: u32 = 4;
    TPC_STRIDE: u32 = 0x800;

    /// Longest waits for the PMU's program and for FECS: its boot ROM, and
    /// everything else. The pauses after each of the two commands.
    PMU_BOOT_MS: u64 = 1000;
    ANSWER_MS: u64 = 3000;
    PMU_ROUND_US: u64 = 1000;
    REGION_PAUSE_US: u64 = 2000;
    LOAD_PAUSE_US: u64 = 5000;
    /// In [`PMU_INTERRUPTS`]: its watchdog, an access outside, memory errors,
    /// a memory that does not answer, a forbidden access.
    PMU_ERROR_INTERRUPTS: u32 = 0x84_0422;
    /// In [`BUS_ERRORS`]: an access of ours was refused.
    BUS_REFUSED: u32 = 4;

    /// The PMU's log, at the end of its data memory: the last 16 bytes say
    /// where it is. The largest one we take.
    LOG_ABOUT_BYTES: u32 = 16;
    LOG_MAGIC: u32 = 0xf007_ba11;
    LOG_BELOW: u32 = 0x1000;
    /// For [`PMU_DATA_PLACE`]: go on after each word read.
    DATA_READ_ON: u32 = 0x200_0000;

    /// A message of the PMU's: bytes before it, its unit, size, flags and
    /// number. An event says so in its flags. Nobody knows the last unit.
    MESSAGE_BEFORE: usize = 4;
    MESSAGE_UNIT_AT: usize = 4;
    MESSAGE_SIZE_AT: usize = 5;
    MESSAGE_FLAGS_AT: usize = 6;
    MESSAGE_NUMBER_AT: usize = 7;
    MESSAGE_FLAGS_MASK: u8 = 0xf;
    MESSAGE_EVENT: u8 = 4;
    MESSAGE_EVENT_TOO: u8 = 8;
    UNIT_REWIND: u8 = 0;
    UNIT_REFUSES: u8 = 0x1f;
    /// The first one, INIT: its two possible units, how much of it there must
    /// be, and what we look at.
    UNIT_INIT: u8 = 1;
    UNIT_INIT_TOO: u8 = 0xf;
    INIT_LEAST: u8 = 38;
    INIT_FUNCTION_AT: usize = 9;
    INIT_STATUS_AT: usize = 20;
    INIT_QUEUE_AT: usize = 22;
    INIT_QUEUE: u8 = 1;
    INIT_HEAP_AT: usize = 36;
    HEAP_ALIGN: u32 = 32;

    /// A command: bytes before its content, the header with unit, length and
    /// flags, the kind of command, and where the answer's result is.
    COMMAND_BEFORE: u32 = 20;
    COMMAND_HEADER: u32 = 0x3_0c0a;
    COMMAND_KIND: u32 = 0x80;
    COMMAND_CONTENT_AT: usize = 20;
    COMMAND_UNIT: u32 = 0x0a;
    COMMAND_RESULT_AT: usize = 23;
    COMMAND_WORDS_AT: usize = 32;
    /// "Set region": bytes, function, which region.
    REGION_BYTES: u32 = 20;
    REGION_FUNCTION: u32 = 0;
    REGION_NUMBER: u32 = 1;
    /// "Load": bytes, function, FECS and GPCCS by bit.
    LOAD_BYTES: u32 = 32;
    LOAD_FUNCTION: u32 = 3;
    LOAD_PROGRAMS: u32 = 0xc;

    /// For [`FECS_START`] and [`GPCCS_START`].
    FALCON_START: u32 = 2;
    /// What [`FECS_READY`] says at last, and what [`FECS_MAILBOX_1`] gets.
    FECS_IS_READY: u32 = 1;
    /// Two methods with their data: the watchdog's time, and the question for
    /// the bytes of a context image, with the bounds of a plausible answer.
    METHOD_WATCHDOG: u32 = 0x21;
    WATCHDOG_LONGEST: u32 = 0x3fff_ffff;
    WATCHDOG_PAUSE_US: u64 = 100;
    METHOD_IMAGE_SIZE: u32 = 0x10;
    IMAGE_SIZE_LEAST: u32 = 0x1_0000;
    IMAGE_SIZE_MOST: u32 = 0x20_0000;
    IMAGE_SIZE_UNIT: u32 = 256;
    /// How many of these registers there are.
    FECS_MAILBOXES: u32 = 18;
    FECS_TRACES: u32 = 6;
    PMU_MAILBOXES: u32 = 12;
    PMU_DEBUG_WORDS: u32 = 4;

    /// Step 6. Copy engines in the device table, and how many of them
    /// [`COPY_COUNT`] says. From this number on they have a runlist that is
    /// not the graphics engine's. How many we have registers for.
    DEVICE_COPY: u32 = 19;
    COPY_COUNT_MASK: u32 = 0x1f;
    COPY_FIRST: u32 = 2;
    COPY_ENGINES: u32 = 4;
    COPY_STRIDE: u32 = 0x80;
    /// In a device's third row: where its runlist's registers are, in place,
    /// and its number there.
    DEVICE_RUNLIST_MASK: u32 = 0x3ff_fc00;
    DEVICE_PLACE_MASK: u32 = 3;
    /// [`ENGINES_SWITCH`] has so many bits.
    ENGINES_BITS: u32 = 32;
    ENGINES_ROUNDS: u32 = 100;
    /// For a status that the chip works out itself.
    STATUS_ROUNDS: u32 = 10;
    REGISTER_BYTES: u32 = 4;
    COPY_MAPS: u32 = 6;
    /// The bits of [`COPY_PARTS`] that we have a method buffer for.
    COPY_PARTS_MOST: u32 = 9;
    /// In [`COPY_OPTIONS`], and in [`COPY_CONTROL`]: hold, and it does.
    COPY_BARRIERS: u32 = 8;
    COPY_HOLD: u32 = 0x100;
    COPY_HOLDS: u32 = 0x200;
    /// In [`COPY_ERROR`].
    COPY_ERROR_MASK: u32 = 0xf;

    /// The runlists that we have registers for, and the bytes from one to the
    /// next; the same for the tables of their channels, and for the PBDMAs.
    RUNLISTS: u32 = 4;
    RUNLIST_STRIDE: u32 = 0x400;
    CHANNEL_TABLE_BYTES: u32 = 0x2000;
    CHANNEL_TABLES: u32 = 64;
    CHANNEL_BYTES: u32 = 4;
    PBDMAS: u32 = 6;
    PBDMA_STRIDE: u32 = 0x800;
    /// In [`RUNLIST_CONFIG`]: subchannel 4 is for a copy engine.
    SUBCHANNEL_4_BIT: u32 = 10;
    /// In [`RUNLIST_CHANNELS`]: 2 to the power of 11 channels, and above it the
    /// address of their table, in place.
    CHANNELS_MASK: u32 = 0xf;
    CHANNELS_2048: u32 = 11;
    /// In [`RUNLIST_DOORBELL`]: the runlist's number, and the first that is
    /// none.
    DOORBELL_SHIFT: u32 = 16;
    DOORBELL_END: u32 = 0x80;
    /// In [`RUNLIST_PBDMA`]: valid, its number, its address in place.
    PBDMA_VALID_BIT: u32 = 31;
    PBDMA_NUMBER_MASK: u32 = 0xff;
    PBDMA_ADDRESS_MASK: u32 = 0x3ff_fc00;
    /// For [`RUNLIST_WRITE_BACK`], and bits to set in [`RUNLIST_PERMIT`].
    WRITE_BACK_100_US: u32 = 0x64;
    RUNLIST_PERMIT_ALL: u32 = 0x8000_07ff;
    /// For [`RUNLIST_LOW`]: in memory beside the CPU's caches. In
    /// [`RUNLIST_SUBMITTED`]: not done yet.
    RUNLIST_IN_MEMORY: u32 = 3;
    SUBMIT_PENDING_BIT: u32 = 15;
    /// For [`RUNLIST_OFF`], and [`RUNLIST_PREEMPT`]: our group, or all of the
    /// runlist.
    RUNLIST_IS_OFF: u32 = 1;
    PREEMPT_GROUP: u32 = 0x100_0001;
    PREEMPT_ALL: u32 = 0;
    /// In [`RUNLIST_EVENTS`]: a switch took too long, a bad group, events of
    /// the first PBDMA, which is ours; those of the second. In [`RUNLIST_STATE`]: a list could not be fetched.
    RUNLIST_ERRORS: u32 = 0x5_1007;
    RUNLIST_SECOND_PBDMA: u32 = 0xa_0000;
    RUNLIST_BAD_GROUP_BIT: u32 = 12;
    RUNLIST_REFUSED_BIT: u32 = 13;
    /// In [`ENGINE_STATUS`]: it had a fault. There and in [`PBDMA_SCHEDULE`]:
    /// the state, with the group that is there and the next one.
    ENGINE_FAULTED_BIT: u32 = 30;
    STATE_SHIFT: u32 = 13;
    STATE_MASK: u32 = 7;
    STATE_EMPTY: u32 = 0;
    STATE_LOADED: u32 = 1;
    STATE_SAVING: u32 = 5;
    STATE_LOADING: u32 = 6;
    STATE_SWITCHING: u32 = 7;
    GROUP_MASK: u32 = 0xfff;
    NEXT_GROUP_SHIFT: u32 = 16;

    /// In [`CHANNEL_1`], read: enabled, on a PBDMA, or on an engine, or busy.
    /// Two bits of faults, and what is written to change one thing.
    CHANNEL_ENABLED: u32 = 2;
    CHANNEL_IN_USE: u32 = 0xca;
    CHANNEL_PBDMA_FAULTED: u32 = 0x10;
    CHANNEL_ENGINE_FAULTED: u32 = 0x20;
    CHANNEL_ENABLE: u32 = 2;
    CHANNEL_DISABLE: u32 = 3;
    CHANNEL_FORGET_PBDMA_FAULT: u32 = 0x11;
    CHANNEL_FORGET_ENGINE_FAULT: u32 = 0x21;
    CHANNEL_CLEAR: u32 = 0xffff_ffff;

    /// In [`PBDMA_EVENTS_1`]: no context where there must be one. In
    /// [`PBDMA_TARGET`]: there are two.
    CONTEXT_NOT_VALID_BIT: u32 = 31;
    CONTEXTS_VALID: u32 = 0x3_0000;
    /// In [`PBDMA_METHOD_0`] and the next: which subchannel. All bits but
    /// "valid".
    METHOD_SUBCHANNEL_SHIFT: u32 = 16;
    METHOD_SUBCHANNEL_MASK: u32 = 7;
    METHOD_NOT_VALID: u32 = 0x7fff_ffff;

    /// For [`BAR2_BLOCK`], and in [`BAR_STATE`]: it still works on it.
    BAR2_FORM: u32 = 0xb000_0000;
    BAR2_BUSY: u32 = 0xc;
    BAR2_MS: u64 = 10;
    /// In [`FAULT_STATE`]: errors of the fault buffers, and what can be cleared,
    /// which has the faults that nobody could record. A fault's kind in
    /// [`FAULT_INFO`].
    FAULT_BUFFER_ERRORS: u32 = 0x1_fc00;
    FAULTS_CLEARABLE: u32 = 0x8000_00ff;
    FAULT_KIND_MASK: u32 = 0x1f;

    /// Longest waits of step 6: the submit, each of the two words, the stop's
    /// parts, the engine that holds.
    SUBMIT_MS: u64 = 500;
    MARK_MS: u64 = 1000;
    PREEMPT_MS: u64 = 200;
    HOLD_ROUNDS: u32 = 100;

    /// The instance block's part for the host: where each word is, and it.
    HOST_SIGNATURE_AT: usize = 0x10;
    HOST_SIGNATURE: u32 = 0xc76f;
    HOST_ACQUIRE_AT: usize = 0x30;
    HOST_ACQUIRE: u32 = 0x102;
    HOST_RING_AT: usize = 0x48;
    HOST_RING_SIZE_SHIFT: u32 = 16;
    HOST_HEADER_AT: usize = 0x84;
    HOST_HEADER: u32 = 0x2040_0000;
    HOST_DEVICE_AT: usize = 0x94;
    HOST_DEVICE: u32 = 0x3000_0001;
    HOST_TARGET_AT: usize = 0xac;
    HOST_CONFIG_AT: usize = 0xf4;
    HOST_CONFIG: u32 = 0x1000;
    HOST_EVENTS_AT: usize = 0xf8;
    HOST_EVENTS: u32 = 0x8000_0000;
    HOST_CHANNEL_AT: usize = 0xfc;
    HOST_CHANNEL_SHIFT: u32 = 16;
    /// Where it says at which address of BAR2 the method buffer is.
    METHOD_BUFFER_AT: usize = 0x220;
    METHOD_BUFFER_PAGES: u64 = 4;
    METHOD_BUFFER_PLACE: u64 = 0x20_0000;
    /// Our channel, and our group.
    CHANNEL_NUMBER: u32 = 1;
    /// The runlist: a group and its one channel, and the forms of the two
    /// addresses.
    RUNLIST_GROUP: u32 = 0x8003_0001;
    RUNLIST_ENTRIES: u32 = 2;
    RUNLIST_USERD_FORM: u32 = 0xf0;
    RUNLIST_CHANNEL_FORM: u32 = 1;
    /// The ring: 2 to the power of 9 entries, each with the place of commands
    /// and, from this bit of its second word on, how many words.
    RING_ENTRIES_LOG2: u32 = 9;
    RING_WORDS_SHIFT: u32 = 10;

    /// Where the GPU sees all this.
    RING_PLACE: u64 = 0x40_0000;
    COMMANDS_PLACE: u64 = 0x41_0000;
    MARKS_PLACE: u64 = 0x42_0000;
    SOURCE_PLACE: u64 = 0x44_0000;
    TARGET_PLACE: u64 = 0x48_0000;
    CHANNEL_TABLE_PAGES: u64 = 5;
    /// What is copied, the same before and behind it, and the second mark.
    COPY_BYTES: usize = 0x1_0000;
    MARK_B_AT: usize = 0x40;
    /// Where the second list of commands begins.
    COMMANDS_B_AT: usize = 0x100;

    /// A command's header: several words for methods in a row, how many, the
    /// subchannel. Methods are counted in words.
    COMMAND_IN_A_ROW: u32 = 0x2000_0000;
    COMMAND_COUNT_SHIFT: u32 = 16;
    COMMAND_SUBCHANNEL_SHIFT: u32 = 13;
    COPY_SUBCHANNEL: u32 = 4;
    /// The host's semaphore: address and number, low half first, and the
    /// release. The second waits until the engine is idle.
    METHOD_MARK: u32 = 0x5c;
    MARK_NOW: u32 = 1;
    MARK_WHEN_IDLE: u32 = 0x10_0001;
    /// The copy engine: its class, its own semaphore, the launch with both of
    /// its forms, and what to copy.
    METHOD_CLASS: u32 = 0;
    COPY_CLASS: u32 = 0xc7b5;
    METHOD_COPY_MARK: u32 = 0x240;
    METHOD_LAUNCH: u32 = 0x300;
    LAUNCH_HOST_MARK: u32 = 0x185;
    LAUNCH_OWN_MARK: u32 = 0x18e;
    METHOD_SOURCE: u32 = 0x400;
    METHOD_TARGET: u32 = 0x408;

    /// Memory above the region: guards on both sides of the source.
    HIGH_GUARD_KIB: u64 = 64;

    /// The file with our own compiled kernels, as `image.rs` reads it: an ELF
    /// file of NVIDIA's own kind. Its first 16 bytes, and other numbers in its
    /// first 64.
    KERNELS_MAGIC: u64 = 0x3301_0102_464c_457f;
    KERNELS_ABI: u64 = 7;
    KERNELS_KIND: u32 = 2;
    KERNELS_MACHINE: u32 = 190;
    KERNELS_VERSION: u32 = 0x7e;
    KERNELS_FLAGS: u32 = 0x57_0557;
    ELF_HEADER_BYTES: u64 = 64;
    ELF_SEGMENT_BYTES: u64 = 56;
    ELF_SECTION_BYTES: u64 = 64;
    ELF_SYMBOL_BYTES: u64 = 24;
    ELF_RELOCATION_BYTES: u64 = 16;
    /// The kinds of its sections.
    SECTION_PROGRAM: u32 = 1;
    SECTION_SYMBOLS: u32 = 2;
    SECTION_STRINGS: u32 = 3;
    SECTION_NO_BYTES: u32 = 8;
    SECTION_RELOCATIONS: u32 = 9;
    SECTION_ATTRIBUTES: u32 = 0x7000_0000;
    SECTION_CALLS: u32 = 0x7000_0001;
    SECTION_ACTIONS: u32 = 0x7000_000b;
    /// Their flags: with "info" naming a section, a constant bank, shared
    /// memory, code. A code section also has its barriers in there, and in its
    /// "info" the registers.
    FLAGS_OF_SECTION: u64 = 0x40;
    FLAGS_BANK: u64 = 0x42;
    FLAGS_SHARED: u64 = 0x43;
    FLAGS_CODE: u64 = 6;
    CODE_BARRIERS_SHIFT: u32 = 20;
    CODE_REGISTERS_SHIFT: u32 = 24;
    CODE_ALIGN: u64 = 128;
    /// Its symbols: a section, one of our kernels, a function inside of one.
    SYMBOL_SECTION: u32 = 3;
    SYMBOL_KERNEL: u32 = 0x1012;
    SYMBOL_INNER: u32 = 0x22;
    /// Its parts for the loader: kinds and rights.
    SEGMENT_LOAD: u32 = 1;
    SEGMENT_TABLE: u32 = 6;
    SEGMENT_READ: u32 = 5;
    SEGMENT_WRITE: u32 = 6;
    /// The only content of the relocation actions that we accept.
    ACTIONS_FIRST: u64 = 0x73;
    ACTIONS_SECOND: u64 = 0x3605_0025_1100_0000;
    /// The attributes: how a value is stored, and what it is.
    STORED_NOWHERE: u32 = 1;
    STORED_IN_HEADER: u32 = 3;
    STORED_BEHIND: u32 = 4;
    ATTRIBUTE_BANK: u32 = 0x0a;
    ATTRIBUTE_FRAME: u32 = 0x11;
    ATTRIBUTE_STACK: u32 = 0x12;
    ATTRIBUTE_PARAMETER: u32 = 0x17;
    ATTRIBUTE_PARAMETERS_BYTES: u32 = 0x19;
    ATTRIBUTE_MOST_REGISTERS: u32 = 0x1b;
    ATTRIBUTE_ENDS: u32 = 0x1c;
    ATTRIBUTE_CALL_STACK: u32 = 0x1e;
    ATTRIBUTE_REGISTERS: u32 = 0x2f;
    ATTRIBUTE_SPARSE_FIX: u32 = 0x35;
    ATTRIBUTE_FIXES: u32 = 0x36;
    ATTRIBUTE_VERSION: u32 = 0x37;
    MOST_REGISTERS: u32 = 0xff;
    KNOWN_FIXES: u32 = 2;
    INSTRUCTION_BYTES: u32 = 16;
    /// The last word about a parameter: an address of 8 bytes, a number of 4.
    PARAMETER_ADDRESS: u32 = 0x21_f500;
    PARAMETER_NUMBER: u32 = 0x11_f000;

    /// Bank 0, the constants of a launch. That threads in x are at 0 and where
    /// the parameters begin is known from our own kernels. **The other places,
    /// 0x28 and 0x118 among them, are inferred** from their code and from one
    /// other project.
    BANK_THREADS_AT: usize = 0;
    BANK_BLOCKS_AT: usize = 0xc;
    BANK_STACK_AT: usize = 0x28;
    BANK_BASE_AT: usize = 0x118;
    BANK_PARAMETERS_AT: u32 = 0x160;

    /// The commands of a launch.
    COMPUTE_SUBCHANNEL: u32 = 1;
    METHOD_WAIT: u32 = 0x110;
    METHOD_REPORT: u32 = 0x158;
    REPORT_FOUR_WORDS: u32 = 0;
    METHOD_SHADER_CACHES: u32 = 0x21c;
    WRITE_BACK_AND_DROP: u32 = 0x14;
    METHOD_DESCRIPTOR: u32 = 0x2b4;
    DESCRIPTOR_SHIFT: u32 = 8;
    METHOD_START: u32 = 0x2c0;
    START_FRESH: u32 = 3;

    /// The memory of the launches, ours. Where the GPU sees code, banks and
    /// descriptors. The first and the last page of these are bands, which no
    /// launch uses.
    CODE_PLACE: u64 = 0x1000_0000;
    CODE_PAGES: u64 = 16;
    PROGRAM_ALIGN: usize = 0x400;
    BANKS_PLACE: u64 = 0x1001_0000;
    BANK_PAGES: u64 = 32;
    BANK_BYTES: usize = 512;
    DESCRIPTORS_PLACE: u64 = 0x1003_0000;
    DESCRIPTOR_PAGES: u64 = 18;
    DESCRIPTORS_AT: usize = 0x1000;
    DESCRIPTOR_BYTES: usize = 256;
    /// Where the first launch has its commands, its mark and its entry in the
    /// ring, behind those of the channel's own two lists, and how far the next.
    LAUNCH_COMMANDS_AT: usize = 0x400;
    LAUNCH_COMMANDS_BYTES: usize = 128;
    LAUNCH_MARK_AT: usize = 0x80;
    LAUNCH_MARK_BYTES: usize = 64;
    LAUNCH_ENTRY: usize = 2;
    MOST_LAUNCHES: usize = 248;
    /// Threads of a block: the most that we ask for.
    MOST_THREADS: u32 = 1024;
    /// What the kernels of step 8 read, and where they write.
    INPUTS_PLACE: u64 = 0x1006_0000;
    INPUT_PAGES: u64 = 32;
    RESULTS_PLACE: u64 = 0x1009_0000;
    RESULT_PAGES: u64 = 64;
    /// Step 9: the weights of the matrices, the vectors, and where the products
    /// come. The channel's tables get so many pages more for them.
    WEIGHTS_PLACE: u64 = 0x1020_0000;
    WEIGHT_PAGES: u64 = 3136;
    FACTORS_PLACE: u64 = 0x100e_0000;
    FACTOR_PAGES: u64 = 16;
    PRODUCTS_PLACE: u64 = 0x1010_0000;
    PRODUCT_PAGES: u64 = 20;
    MATRIX_TABLE_PAGES: u64 = 7;
    /// Case 3 of step 9: the window with weights in high memory, as large as all
    /// of Granite's matrices, and the pages that the tables need for it.
    WINDOW_PLACE: u64 = 0x4000_0000;
    WINDOW_PAGES: u64 = 172_800;
    WINDOW_TABLE_PAGES: u64 = 340;
    /// The numbers of step 9, made of random bits. Of four BF16 in a word: which
    /// bits stay, and what is added, so that the exponents are 118 to 125. Of an
    /// input the same for exponents of 126 and 127.
    WEIGHT_BITS: u64 = 0x83ff_83ff_83ff_83ff;
    WEIGHT_BASE: u64 = 0x3b00_3b00_3b00_3b00;
    FACTOR_BITS: u32 = 0x80ff_ffff;
    FACTOR_BASE: u32 = 0x3f00_0000;
    /// Step 10: what is where a result comes, before the launch. Of the random
    /// bits these stay, and the base makes them no number, of a kind that no
    /// arithmetic gives.
    UNWRITTEN_BITS: u32 = 0x001f_ffff;
    UNWRITTEN_BASE: u32 = 0x7fa0_0000;
    /// The mark of launch 1 is this and 1. `write_last` multiplies by the other
    /// in each round.
    LAUNCH_MARKS: u32 = 0x5a08_0000;
    LAST_FACTOR: u32 = 0x9e37_79b1;

    /// Step 8: what the low half of an SM's warp error says.
    WARP_ERROR_MASK: u32 = 0xffff;
    WARP_STACK: u32 = 2;
    WARP_COUNTER_ODD: u32 = 5;
    WARP_COUNTER_FAR: u32 = 6;
    WARP_PAIR: u32 = 8;
    WARP_INSTRUCTION: u32 = 9;
    WARP_PARAMETER: u32 = 0xb;
    WARP_REGISTER: u32 = 0xd;
    WARP_ADDRESS: u32 = 0xe;
    WARP_ADDRESS_ODD: u32 = 0xf;
    WARP_SPACE: u32 = 0x10;
    WARP_BANK: u32 = 0x12;
    WARP_MEMORY_FAULT: u32 = 0x17;
    WARP_FORMAT: u32 = 0x18;
    WARP_LAYOUT: u32 = 0x19;
    WARP_REFUSED: u32 = 0x20;

    /// Step 7: the memory of the first context. Pages of both sets of tables, the
    /// second with one more if the launches are in it, and of what only the
    /// channel has.
    PRIVATE_TABLE_PAGES: u64 = 7;
    GRAPHICS_TABLE_PAGES: u64 = 8;
    GRAPHICS_COMMANDS_PAGES: u64 = 8;
    GRAPHICS_MARKS_PAGES: u64 = 4;
    /// What both sets show at the same places: header, patches, buffers, image,
    /// access map.
    HEADER_PLACE: u64 = 0x0800_0000;
    PATCHES_PLACE: u64 = 0x0801_0000;
    BUNDLES_PLACE: u64 = 0x0802_0000;
    BUNDLES_PAGES: u64 = 3;
    POOL_PLACE: u64 = 0x0804_0000;
    POOL_PAGES: u64 = 32;
    CONTEXT_IMAGE_PLACE: u64 = 0x0810_0000;
    CONTEXT_IMAGE_MOST: u32 = 0x10_0000;
    ATTRIBUTES_PLACE: u64 = 0x0820_0000;
    ATTRIBUTES_PAGES: u64 = 256;
    TARGETS_PLACE: u64 = 0x0840_0000;
    TARGETS_PAGES: u64 = 128;
    ACCESS_MAP_PLACE: u64 = 0x0850_0000;
    ACCESS_MAP_PAGES: u64 = 128;
    /// Where the compute class has its two windows, which no page may cover: to the
    /// end of the first 4 GiB.
    SHARED_WINDOW: u64 = 0xfe00_0000;
    LOCAL_WINDOW: u64 = 0xff00_0000;
    WINDOWS_END: u64 = 0x1_0000_0000;
    /// In an instance block: where the header is, by the GPU's own address.
    INSTANCE_CONTEXT_AT: usize = 0x210;
    INSTANCE_CONTEXT_FORM: u32 = 4;
    /// In the header: of one subcontext. The image, **high half first**. In header
    /// and image: patches and access map, low half first.
    HEADER_KIND_AT: usize = 0xc;
    HEADER_KIND: u32 = 0x21;
    IMAGE_HIGH_AT: usize = 0x78;
    IMAGE_LOW_AT: usize = 0x7c;
    PATCH_COUNT_AT: usize = 0x10;
    PATCH_PLACE_AT: usize = 0x14;
    MAP_USE_AT: usize = 0xa0;
    MAP_USE: u32 = 2;
    MAP_PLACE_AT: usize = 0xa4;
    /// In the image: no depth buffer, and nothing at its address. No counters, and
    /// nothing at theirs.
    DEPTH_AT: usize = 0x1c;
    DEPTH_NOT_KEPT: u32 = 1;
    DEPTH_LOW_AT: usize = 0x20;
    DEPTH_HIGH_AT: usize = 0x60;
    COUNTERS_AT: usize = 0x28;
    COUNTERS_MASK: u32 = 7;
    COUNTERS_LOW_AT: usize = 0x2c;
    COUNTERS_HIGH_AT: usize = 0x94;
    OPTIONS_AT: usize = 0x3c;
    OPTION_VERIFY: u32 = 8;
    /// How often it was saved for each reason, and loaded.
    SAVES_IDLE_AT: usize = 0xd0;
    SAVES_BLOCK_AT: usize = 0xd4;
    SAVES_GRAPHICS_AT: usize = 0xd8;
    SAVES_INSTRUCTION_AT: usize = 0xdc;
    SAVES_AT: usize = 0xf4;
    LOADS_AT: usize = 0xf8;
    /// Five marks that only FECS writes, and the bytes in which they are.
    SAVED_1_AT: usize = 0xfc;
    SAVED_1: u32 = 0x600d_c0de;
    SAVED_2_AT: usize = 0x100;
    SAVED_2: u32 = 0xdead_ce11;
    SAVED_3_AT: usize = 0x1fc;
    SAVED_3: u32 = 0xface_b00c;
    SAVED_4_AT: usize = 0x200;
    SAVED_4: u32 = 0x0baf_f1ed;
    SAVED_5_AT: usize = 0x2fc;
    SAVED_5: u32 = 0xca5c_aded;
    IMAGE_HEAD_BYTES: usize = 0x300;
    /// Step 7: the registers that say where the engine's buffers are. Here only as
    /// numbers for the patches: nobody may write them yet. First the page pool,
    /// for the front end and for the GPCs, then the bundles.
    POOL_ADDRESS: u32 = 0x40_800c;
    POOL_SIZE: u32 = 0x40_8010;
    POOL_ADDRESS_GPCS: u32 = 0x41_9004;
    POOL_SIZE_GPCS: u32 = 0x41_9008;
    BUNDLES_ADDRESS: u32 = 0x40_8004;
    BUNDLES_SIZE: u32 = 0x40_8008;
    BUNDLES_ADDRESS_GPCS: u32 = 0x41_8e24;
    BUNDLES_SIZE_GPCS: u32 = 0x41_8e28;
    BUNDLES_LIMITS: u32 = 0x40_64c8;
    /// The attributes, for four units, and once with a size.
    ATTRIBUTES_SETUP: u32 = 0x41_8810;
    ATTRIBUTES_PE: u32 = 0x41_9848;
    ATTRIBUTES_MPC: u32 = 0x41_9c2c;
    ATTRIBUTES_TEX: u32 = 0x41_9e00;
    ATTRIBUTES_TEX_SIZE: u32 = 0x41_9e04;
    /// How the attributes are shared out: in all, and for each PES the bytes and
    /// the beginning of its two parts.
    BETA_SHARE: u32 = 0x40_5830;
    ALPHA_SHARE: u32 = 0x40_585c;
    OUTPUT_LIMITS: u32 = 0x40_64c4;
    PES_BETA_SIZE: u32 = 0x50_30c0;
    PES_BETA_AT: u32 = 0x50_30f4;
    PES_BETA_STEADY: u32 = 0x50_30f0;
    PES_ALPHA_SIZE: u32 = 0x50_30e4;
    PES_ALPHA_AT: u32 = 0x50_30f8;
    PES_STRIDE: u32 = 0x200;
    PES_BETA_SIZE_GPCS: u32 = 0x41_8ea0;
    /// The buffer for render targets, and what preemption adds to it.
    TARGETS_ADDRESS: u32 = 0x40_8070;
    TARGETS_SIZE: u32 = 0x40_8074;
    TARGETS_ADDRESS_GPCS: u32 = 0x41_9034;
    TARGETS_EXTRA: u32 = 0x40_8078;
    /// Bits and units of their values.
    BUFFER_VALID: u32 = 0x8000_0000;
    ATTRIBUTES_VALID: u32 = 0x1000_0000;
    BLOCK_SHIFT: u32 = 8;
    ATTRIBUTES_SHIFT: u32 = 12;
    POOL_FULL: u32 = 0x200;
    STATE_BYTES: u32 = 0x20;
    STATES_MOST: u32 = 0x480;
    TOKENS: u32 = 0x480;
    STATES_SHIFT: u32 = 16;
    SHARE: u32 = 0x800;
    SHARE_BYTES: u32 = 0x20;
    TPCS_OF_THE_TYPE: u32 = 8;
    OUTPUT_BYTES: u32 = 0x80;
    OUTPUT_SHIFT: u32 = 16;
    BATCHES_ALL: u32 = 0xffff;
    TEX_BYTES: u32 = 0x80;
    SPILL_SIZE: u32 = 0x41_81dc;
    /// Step 7: what the engine must know about the units that it has. Fields of
    /// [`SM_TEXIO`], [`SM_DISPATCH`], [`GR_DEBUG_0`] and [`MPC_DEBUG`].
    RANGE_CHECK_MASK: u32 = 0x700;
    RANGE_CHECK: u32 = 0x100;
    SUPPRESS_MASK: u32 = 0x1800;
    SUPPRESS_OFF: u32 = 0x1000;
    SLOW_DRAIN: u32 = 0x800;
    SKEW: u32 = 0x2000;
    /// TPCs of each GPC, 4 bits each, for two units; how many words.
    PD_COUNTS: u32 = 0x40_6028;
    DS_COUNTS: u32 = 0x40_5870;
    COUNTS_WORDS: u32 = 4;
    /// Three copies of the map of tiles, each with its form. For one GPC all tiles
    /// are 0.
    SETUP_MAP: u32 = 0x41_8b08;
    SETUP_MAP_FORM: u32 = 0x41_8bb8;
    PES_MAP: u32 = 0x41_bf00;
    PES_MAP_FORM: u32 = 0x41_bfd0;
    RASTER_MAP: u32 = 0x40_780c;
    RASTER_MAP_FORM: u32 = 0x40_78bc;
    MAP_WORDS: u32 = 2;
    MAP_ROW_OFFSET: u32 = 3;
    MAP_ENTRIES_SHIFT: u32 = 8;
    PES_MAP_POWERS: u32 = 0x41_bfb0;
    POWERS_WORDS: u32 = 5;
    SKIP_TABLE: u32 = 0x40_64d0;
    SKIP_WORDS: u32 = 8;
    /// For the unit that hands out blocks of threads: how many GPCs and TPCs; for
    /// each number the TPC; for each TPC the number. **TPCs here are bits of the
    /// masks, not places.**
    CWD_COUNTS: u32 = 0x40_5b00;
    CWD_TPCS_SHIFT: u32 = 8;
    CWD_TPCS: u32 = 0x40_5b60;
    CWD_NUMBERS: u32 = 0x40_5ba0;
    CWD_NUMBERS_WORDS: u32 = 16;
    /// The parts that our board has, as step 5 read them. For others we have no
    /// second source, so step 7 does not begin.
    KNOWN_PES: u32 = 3;
    KNOWN_TPCS_0: u32 = 5;
    KNOWN_TPCS_1: u32 = 0xa;
    /// Step 7: the compute class, both windows, "drop code, data and constants",
    /// and a report of one word.
    COMPUTE_CLASS: u32 = 0xc7c0;
    METHOD_SHARED_WINDOW: u32 = 0x2a0;
    METHOD_LOCAL_WINDOW: u32 = 0x7b0;
    DROP_ALL: u32 = 0x1011;
    REPORT_ONE_WORD: u32 = 8;
    /// The netlist's lists for step 7: numbers of the regions and of their entries.
    BUNDLES_REGION: u32 = 4;
    BUNDLES_COUNT: u32 = 935;
    REGISTERS_REGION: u32 = 5;
    REGISTERS_COUNT: u32 = 561;
    METHODS_REGION: u32 = 7;
    METHODS_COUNT: u32 = 1701;
    EACH_BUNDLES_REGION: u32 = 28;
    EACH_BUNDLES_COUNT: u32 = 22;
    LONG_BUNDLES_REGION: u32 = 34;
    LONG_BUNDLES_COUNT: u32 = 67;
    /// The registers that region 5 may write, and how many of those that no other
    /// list may write are in there, each with a 0.
    CONTEXT_FIRST: u32 = 0x40_4000;
    CONTEXT_LAST: u32 = 0x41_bfff;
    CONTEXT_ZEROS: usize = 12;
    /// A bundle's address: which one, "go idle", and the number of the subcontext.
    BUNDLE_MASK: u32 = 0xffff;
    BUNDLE_GO_IDLE: u32 = 0xe100;
    SUBCONTEXT_BITS: u32 = 0x3f0_0000;
    /// A method's address: the class, and the bit that the CPU adds itself. The
    /// classes in our file beside [`COMPUTE_CLASS`].
    METHOD_CLASS_MASK: u32 = 0xffff;
    METHOD_TRIGGER: u32 = 0x8000_0000;
    CLASS_GRAPHICS: u32 = 0xc797;
    CLASS_2D: u32 = 0x902d;
    /// Step 7: how many units there are, and what the graphics engine tells.
    /// Refused method, FECS's error, class error, exception.
    THERE_MASK: u32 = 0x1f;
    GRAPHICS_ERRORS: u32 = 0x38_0030;
    /// No error: that the unit reports them.
    ERROR_WORD_ENABLED: u32 = 0x8000_0000;
    CLASS_ERROR_MASK: u32 = 0xffff;
    TRAPPED_METHOD_MASK: u32 = 0x3ffc;
    TRAPPED_SUBCHANNEL_SHIFT: u32 = 16;
    TRAPPED_SUBCHANNEL_MASK: u32 = 7;
    /// FECS has corrected a memory error by itself. All other events are errors.
    FECS_CORRECTED: u32 = 0x20_0000;
    /// Both cores: they run, and wait for work.
    CORES_WAIT: u32 = 0x60;
    /// Of [`GR_STATUS`]: the engine works; it still takes a bundle.
    GR_BUSY: u32 = 1;
    GR_BUNDLE_BUSY: u32 = 4;
    /// Our limits, for idle and in the lists, for FECS, for the step.
    LIST_MS: u64 = 500;
    FECS_METHOD_MS: u64 = 2000;
    /// All four kinds of work; what the GPCs' memory unit gets of the hub's.
    ENGINE_ALL: u32 = 0xf;
    GPCS_MMU_MASK: u32 = 0x0b00_087d;
    /// FECS shows its events.
    FECS_EVENTS: u32 = 0x7f_0003;
    /// The front end's power: on for good, or by itself; the bit to ask with,
    /// which goes when it is done.
    FE_POWER_ON: u32 = 0x12;
    FE_POWER_AUTO: u32 = 0x10;
    FE_POWER_ASKED: u32 = 0x10;
    FE_POWER_MS: u64 = 10;
    /// The engine's context state, into reset and out of it.
    FECS_CONTEXT_HELD: u32 = 0x10;
    FECS_CONTEXT_FREE: u32 = 0x110;
    GPCCS_CONTEXT_HELD: u32 = 0x20;
    GPCCS_CONTEXT_FREE: u32 = 0xa20;
    CONTEXT_RESET_US: u64 = 10;
    /// What FECS gets for a context: its instance block in units of 4 KiB, and
    /// these bits.
    CONTEXT_FORM: u32 = 0xb000_0000;
    /// FECS's methods "bind" and "save", and the bits of its answer: what to
    /// clear before, done, refused.
    METHOD_BIND: u32 = 3;
    BIND_BITS: u32 = 0x30;
    BIND_DONE: u32 = 0x10;
    BIND_REFUSED: u32 = 0x20;
    METHOD_SAVE: u32 = 9;
    SAVE_BITS: u32 = 3;
    SAVE_DONE: u32 = 1;
    SAVE_REFUSED: u32 = 2;
    /// Which errors of the SMs are reported.
    WARP_ERRORS_MORE: u32 = 0x0f85_eb64;
    SM_ERRORS_MORE: u32 = 0x1174;
    /// Of [`GR_DEBUG_2`]: a limit in microseconds; both "go idle by itself".
    LIMIT_UNIT: u32 = 0x800_0000;
    AUTO_IDLE: u32 = 0x6_0000;
    /// The limits for "go idle", for graphics and for compute.
    IDLE_LIMIT: u32 = 0x1800;
    IDLE_LIMIT_COMPUTE: u32 = 0x40;
    /// Of [`PE_VAF`], [`PES_VSC`] and [`PD_DISTRIBUTION`].
    PE_VAF_MORE: u32 = 0x10;
    PES_VSC_MORE: u32 = 4;
    PD_MORE: u32 = 0x8000_0000;
    /// Bundles go where they say; and in the address the subcontext.
    BUNDLES_DIRECT: u32 = 0x8000_0000;
    SUBCONTEXT_SHIFT: u32 = 20;
    SUBCONTEXTS: u32 = 64;
}

/// A field of the launch descriptor: its first and its last bit.
pub type Field = (u32, u32);

/// Constants for fields, and a list of all to compare with `sources.md`.
macro_rules! fields {
    ($($(#[$doc:meta])* $name:ident = $first:literal, $last:literal;)*) => {
        $($(#[$doc])* pub const $name: Field = ($first, $last);)*
        pub const LAUNCH_FIELDS: &[(&str, Field)] = &[$((stringify!($name), $name)),*];
    };
}

fields! {
    /// Every bit of the descriptor that a launch sets, and no other. What our
    /// launches leave at 0 is not named here.
    FIELD_SM_CACHING = 134, 134;
    FIELD_DROP_TEXTURE_HEADERS = 186, 186;
    FIELD_DROP_SAMPLERS = 187, 187;
    FIELD_DROP_TEXTURES = 188, 188;
    FIELD_DROP_DATA = 189, 189;
    FIELD_DROP_CODE = 190, 190;
    FIELD_DROP_CONSTANTS = 191, 191;
    /// 1: a barrier for system memory before the launch.
    FIELD_BARRIER_BEFORE = 368, 369;
    /// 1: no check of the depth of calls.
    FIELD_CALL_LIMIT = 378, 378;
    FIELD_BLOCKS_X = 384, 415;
    FIELD_BLOCKS_Y = 416, 431;
    FIELD_BLOCKS_Z = 448, 463;
    /// 3 for version 3.0. The minor number, bits 576 to 579, is 0.
    FIELD_VERSION = 580, 583;
    FIELD_THREADS_X = 592, 607;
    FIELD_THREADS_Y = 608, 623;
    FIELD_THREADS_Z = 624, 639;
    FIELD_BANK_VALID = 640, 640;
    FIELD_REGISTERS = 648, 656;
    FIELD_BARRIERS = 763, 767;
    FIELD_BANK_LOW = 1024, 1055;
    FIELD_BANK_HIGH = 1056, 1072;
    FIELD_BANK_DROP = 1074, 1074;
    /// In units of 16 bytes.
    FIELD_BANK_SIZE = 1075, 1087;
    FIELD_CODE_LOW = 1536, 1567;
    FIELD_CODE_HIGH = 1568, 1584;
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
    Runlist,
    Pbdma,
    Channels,
    CopyEngine,
    Doorbell,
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
            Self::Runlist => "runlist",
            Self::Pbdma => "PBDMA",
            Self::Channels => "channel table",
            Self::CopyEngine => "copy engine",
            Self::Doorbell => "doorbell",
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
    /// Read, and written only with the address of the root of page tables that
    /// were checked.
    TablesRoot,
    /// Read, and written only with one half of the address of what a signed
    /// program gets, after that was checked.
    LoaderLow,
    LoaderHigh,
    /// Read, and written only together with [`Use::LoadPort`]: where in a
    /// core's memory the next word goes.
    LoadPlace,
    /// Takes a checked file, word by word.
    LoadPort,
    /// Read, and written once in a boot, to start a signed program.
    Start,
    /// Read, and written only with bits of this value.
    Within(u32),
    /// The same, and only by what stops a channel after a failure.
    ToStop(u32),
    /// Read, and written only by the window's method for it: which engines are
    /// out of reset, never without the graphics engine.
    EnginesOn,
    /// The same with addresses of what a channel's reader has checked.
    RunlistLow,
    RunlistHigh,
    Bar2,
    /// Written only to submit a checked runlist, or an empty one.
    Submit,
    /// Written only for a channel that was submitted.
    Doorbell,
    /// Read, and only these bits of it are ever changed.
    Change(u32),
    /// Written only with what another register reads.
    Mirror,
    /// Written only for a context that was checked.
    Context,
    /// Written only with the entries of checked lists.
    ListPort,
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
    /// Bytes from one row to the next.
    stride: u32,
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
        !matches!(
            self.allowed,
            Use::Write
                | Use::LoadPort
                | Use::Submit
                | Use::Doorbell
                | Use::Mirror
                | Use::Context
                | Use::ListPort
        )
    }
    pub const fn may_write(&self, value: u32) -> bool {
        match self.allowed {
            Use::Write | Use::Both => true,
            Use::Within(bits) => value & !bits == 0,
            _ => false,
        }
    }
    pub const fn allowed(&self) -> Use {
        self.allowed
    }
    /// One register of a row.
    pub fn row(&self, index: u32) -> Option<Self> {
        (index < self.rows).then(|| Self {
            offset: self.offset + self.stride * index,
            rows: 1,
            ..*self
        })
    }
    /// Whether `other` is this register or one of this row.
    pub fn covers(&self, other: &Self) -> bool {
        let index = other.offset.wrapping_sub(self.offset) / self.stride;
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
            stride: 4,
        }
    }
}

macro_rules! or {
    ($usual:literal) => {
        $usual
    };
    ($usual:literal, $given:expr) => {
        $given
    };
}

macro_rules! registers {
    ($($(#[$doc:meta])* $name:ident: $unit:ident, $allowed:ident $(($bits:expr))?, $text:literal
        = $offset:literal $(, $rows:expr $(, $stride:expr)?)?;)*) => {
        $($(#[$doc])* pub const $name: Register = Register {
            name: $text,
            offset: $offset,
            unit: Unit::$unit,
            allowed: Use::$allowed $(($bits))?,
            rows: or!(1 $(, $rows)?),
            stride: or!(4 $($(, $stride)?)?),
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
    /// One bit for each TPC of GPC 0, and for each FBP, that is switched off,
    /// as in force now. Read only in the reading stage of
    /// `orin-llm-speed-v1`, and never written.
    FUSE_TPCS_OFF: Fuses, Read, "fuse TPCs of GPC 0 off" = 0x820c38;
    FUSE_FBPS_OFF: Fuses, Read, "fuse FBPs off" = 0x820d38;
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

    // From step 5 on.
    CACHE_MANAGEMENT: Cache, Both, "cache management" = 0x17e2b4;
    MMU_CONTROL: MemoryUnit, Both, "memory unit control" = 0x100c80;
    /// The register of [`HUB_SLICES`], and its copy in the only hub.
    HUB_ATOMIC: MemoryUnit, Both, "hub's atomic mode" = 0x100800;
    HUB_ATOMIC_COPY: MemoryUnit, Both, "copy of the hub's atomic mode" = 0x004c20;
    HUBS: MemoryUnit, Read, "number of hubs" = 0x004c7c;
    TABLES_ROOT: MemoryUnit, TablesRoot, "root of the page tables to forget" = 0x100cb8;
    TABLES_FORGET: MemoryUnit, Write, "forget page tables" = 0x100cbc;
    PES_TPCS: Gpc0, Read, "TPCs of a PES" = 0x500c30, PES_COUNT;
    PES_LIVE: Gpc0, Read, "PES that are there" = 0x500c50;
    PES_MASK: Gpc0, Both, "PES in use" = 0x5001d0;
    /// The number of the TPC that sits there.
    TPC_NUMBER: Gpc0, Both, "number of a TPC" = 0x504608, TPC_COUNT, TPC_STRIDE;
    TPC_NUMBER_IN_GPC: Gpc0, Both, "number of a TPC, in its GPC" = 0x500c10, TPC_COUNT;
    PMU_MAILBOX_0: Pmu, LoaderLow, "PMU mailbox 0" = 0x10a040;
    PMU_MAILBOX_1: Pmu, LoaderHigh, "PMU mailbox 1" = 0x10a044;
    /// The register of [`PMU_CPU`].
    PMU_START: Pmu, Start, "PMU core, start" = 0x10b388;
    PMU_INTERRUPTS: Pmu, Read, "PMU interrupts" = 0x10a008;
    PMU_INTERRUPT_MASK: Pmu, Read, "PMU interrupt mask" = 0x10b528;
    PMU_INTERRUPT_TARGET: Pmu, Read, "PMU interrupt target" = 0x10b52c;
    PMU_INTERRUPTS_CLEAR: Pmu, Write, "PMU interrupts, clear" = 0x10a004;
    PMU_SIZES: Pmu, Read, "sizes of the PMU's memories" = 0x10a108;
    PMU_DATA_PLACE: Pmu, Both, "place in the PMU's data memory" = 0x10a1c0;
    PMU_DATA: Pmu, Read, "the PMU's data memory" = 0x10a1c4;
    /// Positions: in the log, where the PMU writes and up to where we have
    /// read; the next command, and the next one the PMU takes; its next
    /// message, and the next one we take.
    PMU_LOG_WRITTEN: Pmu, Read, "PMU log, written" = 0x10a81c;
    PMU_LOG_READ: Pmu, Both, "PMU log, read" = 0x10a83c;
    PMU_COMMAND_HEAD: Pmu, Both, "PMU commands, sent" = 0x10a804;
    PMU_COMMAND_TAIL: Pmu, Read, "PMU commands, taken" = 0x10a824;
    PMU_MESSAGE_HEAD: Pmu, Read, "PMU messages, sent" = 0x10a4c8;
    PMU_MESSAGE_TAIL: Pmu, Both, "PMU messages, taken" = 0x10a4cc;
    /// The mark that a signed program was loaded, and three more words.
    FECS_SIGNED: Fecs, Read, "FECS signed mark" = 0x409280, 4;
    FECS_CPU: Fecs, Read, "FECS core" = 0x409100;
    FECS_START: Fecs, Write, "FECS start" = 0x409130;
    GPCCS_CPU: Gpccs, Read, "GPCCS core" = 0x41a100;
    GPCCS_START: Gpccs, Write, "GPCCS start" = 0x41a130;
    FECS_READY: Fecs, Both, "FECS ready word" = 0x409800;
    FECS_MAILBOX_1: Fecs, Write, "FECS mailbox 1" = 0x409804;
    FECS_ERROR: Fecs, Both, "FECS error word" = 0x409818;
    FECS_CONTEXT: Fecs, Both, "FECS current context" = 0x409b00;
    FECS_DATA: Fecs, Write, "FECS method data" = 0x409500;
    FECS_METHOD: Fecs, Write, "FECS method" = 0x409504;
    // The rest only tells more.
    PMU_ECC: Pmu, Read, "memory errors of the PMU" = 0x10a6b0;
    PMU_INSTANCE: Pmu, Read, "PMU instance block" = 0x10a480;
    PMU_BUS_ADDRESS: Pmu, Read, "PMU bus access, address" = 0x10a7a0;
    PMU_BUS_DATA: Pmu, Read, "PMU bus access, data" = 0x10a7a4;
    PMU_BUS_LIMIT: Pmu, Read, "PMU bus access, time limit" = 0x10a7a8;
    PMU_BUS_CONTROL: Pmu, Read, "PMU bus access, control" = 0x10a7ac;
    PMU_WORDS: Pmu, Read, "PMU mailboxes for errors" = 0x10a450, PMU_MAILBOXES;
    PMU_DEBUG: Pmu, Read, "PMU debug words" = 0x10a5c0, PMU_DEBUG_WORDS;
    FECS_WORDS: Fecs, Read, "FECS mailboxes" = 0x409800, FECS_MAILBOXES;
    FECS_TRACE: Fecs, Read, "FECS trace words" = 0x4098c0, FECS_TRACES;
    FECS_INTERRUPTS: Fecs, Read, "FECS interrupts for the host" = 0x409c18;
    FECS_STATUS: Fecs, Read, "FECS status" = 0x409400;
    FECS_IDLE: Fecs, Read, "FECS idle state" = 0x409420;
    FECS_PLACE: Fecs, Read, "FECS place in its code" = 0x40914c;
    GPCCS_PLACE: Gpccs, Read, "GPCCS place in its code" = 0x41a14c;
    GPCCS_WORDS: Gpc0, Read, "GPCCS mailboxes" = 0x502800, FECS_MAILBOXES;
    GPCCS_TRACE: Gpc0, Read, "GPCCS trace words" = 0x5028c0, FECS_TRACES;
    GR_INTERRUPTS: Graphics, Read, "graphics engine interrupts" = 0x400100;

    // From step 6 on.
    COPY_COUNT: DeviceTable, Read, "number of copy engines" = 0x022444;
    /// The register of [`ENGINES_ON`].
    ENGINES_SWITCH: Engines, EnginesOn, "engine enables" = 0x000600;
    /// The register of [`FAULT_STATE`]. To clear a bit, write it back.
    FAULT_CLEAR: MemoryUnit, Within(FAULTS_CLEARABLE), "memory fault, state" = 0x100e60;
    /// The register of [`MMU_CONTROL`].
    MMU_STATE: MemoryUnit, Read, "memory unit state" = 0x100c80;
    BAR2_BLOCK: Bus, Bar2, "BAR2's instance block" = 0x001714;
    BAR_STATE: Bus, Read, "state of BAR1 and BAR2" = 0x001710;
    DOORBELL: Doorbell, Doorbell, "doorbell" = 0xbb0090;
    RUNLIST_CHANNELS: Runlist, Read, "runlist's channel table" = 0xc00004, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_DOORBELL: Runlist, Read, "runlist's number for the doorbell" = 0xc00008, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_PBDMA: Runlist, Read, "runlist's PBDMA" = 0xc00010, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_WRITE_BACK: Runlist, Both, "runlist's write-back" = 0xc00028, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_LOW: Runlist, RunlistLow, "runlist's address, low" = 0xc00080, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_HIGH: Runlist, RunlistHigh, "runlist's address, high" = 0xc00084, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_SUBMIT: Runlist, Submit, "runlist submit" = 0xc00088, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_SUBMITTED: Runlist, Read, "runlist submit, state" = 0xc0008c, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_OFF: Runlist, Within(RUNLIST_IS_OFF), "runlist off" = 0xc00094, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_PREEMPT: Runlist, Within(PREEMPT_GROUP), "runlist preempt" = 0xc00098, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_EVENTS: Runlist, Both, "runlist events" = 0xc00100, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_PERMIT: Runlist, Both, "runlist permits" = 0xc00300, RUNLISTS, RUNLIST_STRIDE;
    ENGINE_STATUS: Runlist, Read, "state of the runlist's engine" = 0xc00200, RUNLISTS, RUNLIST_STRIDE;
    CHANNEL_1: Channels, Both, "channel 1" = 0xc20004, CHANNEL_TABLES, CHANNEL_TABLE_BYTES;
    PBDMA_EVENTS_0: Pbdma, Both, "PBDMA events 0" = 0x040108, PBDMAS, PBDMA_STRIDE;
    PBDMA_EVENTS_1: Pbdma, Both, "PBDMA events 1" = 0x040148, PBDMAS, PBDMA_STRIDE;
    PBDMA_SCHEDULE: Pbdma, Read, "PBDMA schedule state" = 0x04015c, PBDMAS, PBDMA_STRIDE;
    PBDMA_TARGET: Pbdma, ToStop(CONTEXTS_VALID), "PBDMA target" = 0x0400ac, PBDMAS, PBDMA_STRIDE;
    PBDMA_METHOD_0: Pbdma, ToStop(METHOD_NOT_VALID), "PBDMA method 0" = 0x0400c0, PBDMAS, PBDMA_STRIDE;
    PBDMA_METHOD_1: Pbdma, ToStop(METHOD_NOT_VALID), "PBDMA method 1" = 0x0400c8, PBDMAS, PBDMA_STRIDE;
    PBDMA_METHOD_2: Pbdma, ToStop(METHOD_NOT_VALID), "PBDMA method 2" = 0x0400d0, PBDMAS, PBDMA_STRIDE;
    PBDMA_METHOD_3: Pbdma, ToStop(METHOD_NOT_VALID), "PBDMA method 3" = 0x0400d8, PBDMAS, PBDMA_STRIDE;
    COPY_OPTIONS: CopyEngine, Both, "copy engine options" = 0x104414, COPY_ENGINES, COPY_STRIDE;
    COPY_CONTROL: CopyEngine, Both, "copy engine control" = 0x10441c, COPY_ENGINES, COPY_STRIDE;
    // The rest only tells more: none of it ends the step if it does not answer.
    COPY_PARTS: Engines, Read, "parts of the copy engines" = 0x104028;
    COPY_BOUND: CopyEngine, Read, "copy engine bound" = 0x104404, COPY_ENGINES, COPY_STRIDE;
    COPY_EVENTS: CopyEngine, Read, "copy engine events" = 0x104410, COPY_ENGINES, COPY_STRIDE;
    COPY_ERROR: CopyEngine, Read, "copy engine launch error" = 0x104418, COPY_ENGINES, COPY_STRIDE;
    COPY_MAP: Engines, Read, "copy engine of this part" = 0x104100, COPY_MAPS, REGISTER_BYTES;
    COPY_STATUS: CopyEngine, Read, "copy engine status" = 0x104400, COPY_ENGINES, COPY_STRIDE;
    RUNLIST_CONFIG: Runlist, Read, "runlist configuration" = 0xc00000, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_PBDMA_2: Runlist, Read, "runlist's second PBDMA" = 0xc00014, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_GATING: Runlist, Read, "runlist clock gating" = 0xc00050, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_GATING_2: Runlist, Read, "runlist clock gating, second" = 0xc00054, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_STATE: Runlist, Read, "runlist state" = 0xc00108, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_BAD_GROUP: Runlist, Read, "runlist's bad group" = 0xc00174, RUNLISTS, RUNLIST_STRIDE;
    ENGINE_STATUS_1: Runlist, Read, "state of the runlist's engine, second" = 0xc00204, RUNLISTS, RUNLIST_STRIDE;
    ENGINE_INSTANCE_LOW: Runlist, Read, "engine's instance block, low" = 0xc00210, RUNLISTS, RUNLIST_STRIDE;
    ENGINE_INSTANCE_HIGH: Runlist, Read, "engine's instance block, high" = 0xc00214, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_LIMIT: Runlist, Read, "limit for a context switch" = 0xc00220, RUNLISTS, RUNLIST_STRIDE;
    RUNLIST_LIMIT_INFO: Runlist, Read, "late context switch" = 0xc00224, RUNLISTS, RUNLIST_STRIDE;
    PBDMA_PUT: Pbdma, Read, "PBDMA ring, put" = 0x040000, PBDMAS, PBDMA_STRIDE;
    PBDMA_SIGNATURE: Pbdma, Read, "PBDMA signature" = 0x040010, PBDMAS, PBDMA_STRIDE;
    PBDMA_GET: Pbdma, Read, "PBDMA ring, get" = 0x040014, PBDMAS, PBDMA_STRIDE;
    PBDMA_COMMANDS_GET: Pbdma, Read, "PBDMA commands, get low" = 0x040018, PBDMAS, PBDMA_STRIDE;
    PBDMA_COMMANDS_GET_HIGH: Pbdma, Read, "PBDMA commands, get high" = 0x04001c, PBDMAS, PBDMA_STRIDE;
    PBDMA_RING_LOW: Pbdma, Read, "PBDMA ring, low" = 0x040048, PBDMAS, PBDMA_STRIDE;
    PBDMA_RING_HIGH: Pbdma, Read, "PBDMA ring, high" = 0x04004c, PBDMAS, PBDMA_STRIDE;
    PBDMA_FETCHED: Pbdma, Read, "PBDMA ring, fetched" = 0x040050, PBDMAS, PBDMA_STRIDE;
    PBDMA_COMMANDS_PUT: Pbdma, Read, "PBDMA commands, put low" = 0x04005c, PBDMAS, PBDMA_STRIDE;
    PBDMA_COMMANDS_PUT_HIGH: Pbdma, Read, "PBDMA commands, put high" = 0x040060, PBDMAS, PBDMA_STRIDE;
    PBDMA_HEADER: Pbdma, Read, "PBDMA command header" = 0x040084, PBDMAS, PBDMA_STRIDE;
    PBDMA_DATA_0: Pbdma, Read, "PBDMA method data 0" = 0x0400c4, PBDMAS, PBDMA_STRIDE;
    PBDMA_CONFIG: Pbdma, Read, "PBDMA configuration" = 0x0400f4, PBDMAS, PBDMA_STRIDE;
    PBDMA_CHANNEL: Pbdma, Read, "PBDMA channel" = 0x0400fc, PBDMAS, PBDMA_STRIDE;

    // Only for the probe after step 6: step 7 will need them, and nobody knows
    // which of them answer on this board.
    GPCS_THERE: DeviceTable, Read, "number of GPCs" = 0x022430;
    TPCS_THERE: DeviceTable, Read, "TPCs in a GPC" = 0x022434;
    MMU_DEBUG: MemoryUnit, Read, "memory unit debug control" = 0x100cc4;
    FE_POWER_MODE: Graphics, Read, "front end power mode" = 0x404170;
    GR_DEBUG_2: Graphics, Read, "graphics debug 2" = 0x400088;
    GR_DEBUG_0: Graphics, Read, "graphics debug 0" = 0x400080;
    PD_DISTRIBUTION: Graphics, Read, "PD distribution" = 0x4064c0;
    PE_VAF: Gpcs, Read, "PE, attributes" = 0x41980c;
    PES_VSC: Gpcs, Read, "PES, VSC" = 0x41be08;
    SM_TEXIO: Gpcs, Read, "SM texture and memory control" = 0x419bd8;
    SM_DISPATCH: Gpcs, Read, "SM dispatch control" = 0x419ba4;
    MPC_DEBUG: Gpcs, Read, "MPC debug" = 0x419c04;
    WARP_ERRORS_ON: Gpc0, Read, "SM warp errors, reported ones" = 0x504728;
    SM_ERRORS_ON: Gpc0, Read, "SM global errors, reported ones" = 0x50472c;
    GR_EXCEPTIONS: Graphics, Read, "graphics exceptions" = 0x400108;
    FE_ERROR: Graphics, Read, "front end error" = 0x404000;
    SKED_ERROR: Graphics, Read, "SKED error" = 0x407020;
    GPC_EXCEPTIONS: Gpc0, Read, "GPC exceptions" = 0x502c90;
    TPC_EXCEPTIONS: Gpc0, Read, "TPC exceptions" = 0x504508, TPC_COUNT, TPC_STRIDE;
    WARP_ERROR_0: Gpc0, Read, "SM warp error, SM 0" = 0x504730, TPC_COUNT, TPC_STRIDE;
    WARP_ERROR_1: Gpc0, Read, "SM warp error, SM 1" = 0x5047b0, TPC_COUNT, TPC_STRIDE;
    SM_ERROR_0: Gpc0, Read, "SM global error, SM 0" = 0x504734, TPC_COUNT, TPC_STRIDE;
    SM_ERROR_1: Gpc0, Read, "SM global error, SM 1" = 0x5047b4, TPC_COUNT, TPC_STRIDE;
    GR_STATUS_1: Graphics, Read, "graphics status 1" = 0x400604;
    GR_ENGINE_STATUS: Graphics, Read, "graphics engine status word" = 0x40060c;
    GR_ACTIVITY_0: Graphics, Read, "graphics activity 0" = 0x400380;
    GR_ACTIVITY_1: Graphics, Read, "graphics activity 1" = 0x400384;
    GR_ACTIVITY_4: Graphics, Read, "graphics activity 4" = 0x400390;
    GR_CLASS_ERROR: Graphics, Read, "class error" = 0x400110;
    GR_EXCEPTIONS_1: Graphics, Read, "graphics exceptions 1" = 0x400118;
    GR_FECS_INTERRUPTS: Graphics, Read, "FECS interrupts" = 0x400144;
    GR_INTERRUPTS_ON: Graphics, Read, "graphics interrupts, enabled" = 0x40013c;
    GR_EXCEPTIONS_1_ON: Graphics, Read, "graphics exceptions 1, enabled" = 0x400130;
    GR_EXCEPTIONS_ON: Graphics, Read, "graphics exceptions, enabled" = 0x400138;
    TRAPPED_ADDRESS: Graphics, Read, "trapped method" = 0x400704;
    TRAPPED_LOW: Graphics, Read, "trapped data, low" = 0x400708;
    TRAPPED_HIGH: Graphics, Read, "trapped data, high" = 0x40070c;
    TRAPPED_MACRO: Graphics, Read, "trapped data, macro" = 0x400710;
    FE_ERROR_INFO: Graphics, Read, "front end error, more" = 0x4041b0;
    FE_IDLE_INFO: Graphics, Read, "front end, waiting for idle" = 0x404194;
    MACRO_ERROR: Graphics, Read, "macro engine error" = 0x404490;
    MACRO_ERROR_INFO: Graphics, Read, "macro engine error, more" = 0x404494;
    MEMFMT_ERROR: Graphics, Read, "MEMFMT error" = 0x404600;
    DS_ERROR: Graphics, Read, "DS error" = 0x405840;
    SSYNC_ERROR: Graphics, Read, "SSYNC error" = 0x405a14;
    PD_ERROR: Graphics, Read, "PD error" = 0x406018;
    SKED_ACTIVITY: Graphics, Read, "SKED activity" = 0x407054;
    SCC_ERROR: Graphics, Read, "SCC error" = 0x408030;
    GPC_MMU_ERROR: Gpc0, Read, "GPC memory unit error" = 0x501424;
    GPC_ACTIVITY_0: Gpc0, Read, "GPC activity 0" = 0x502c80;
    GPC_ACTIVITY_1: Gpc0, Read, "GPC activity 1" = 0x502c84;
    GPC_ACTIVITY_2: Gpc0, Read, "GPC activity 2" = 0x502c88;
    GPC_ACTIVITY_3: Gpc0, Read, "GPC activity 3" = 0x502c8c;
    GPCCS_ERROR: Gpc0, Read, "GPCCS error" = 0x502c98;
    GPC_ACTIVITY_4: Gpc0, Read, "GPC activity 4" = 0x502c9c;
    TPC_ACTIVITY: Gpc0, Read, "TPC activity" = 0x504500, TPC_COUNT, TPC_STRIDE;
    SM_STATUS_0: Gpc0, Read, "SM debugger status, SM 0" = 0x504700, TPC_COUNT, TPC_STRIDE;
    SM_STATUS_1: Gpc0, Read, "SM debugger status, SM 1" = 0x504780, TPC_COUNT, TPC_STRIDE;
    WARPS_VALID_0_0: Gpc0, Read, "SM valid warps, low, SM 0" = 0x504708, TPC_COUNT, TPC_STRIDE;
    WARPS_VALID_0_1: Gpc0, Read, "SM valid warps, low, SM 1" = 0x504788, TPC_COUNT, TPC_STRIDE;
    WARPS_VALID_1_0: Gpc0, Read, "SM valid warps, high, SM 0" = 0x50470c, TPC_COUNT, TPC_STRIDE;
    WARPS_VALID_1_1: Gpc0, Read, "SM valid warps, high, SM 1" = 0x50478c, TPC_COUNT, TPC_STRIDE;
    WARP_ERROR_LOW_0: Gpc0, Read, "SM warp error, address low, SM 0" = 0x504738, TPC_COUNT, TPC_STRIDE;
    WARP_ERROR_LOW_1: Gpc0, Read, "SM warp error, address low, SM 1" = 0x5047b8, TPC_COUNT, TPC_STRIDE;
    WARP_ERROR_HIGH_0: Gpc0, Read, "SM warp error, address high, SM 0" = 0x50473c, TPC_COUNT, TPC_STRIDE;
    WARP_ERROR_HIGH_1: Gpc0, Read, "SM warp error, address high, SM 1" = 0x5047bc, TPC_COUNT, TPC_STRIDE;
    SM_L1_TAGS: Gpc0, Read, "SM level 1 tags, control" = 0x5043f0;
    FECS_CONTEXT_RESET: Fecs, Read, "FECS context switch reset" = 0x409614;
    GPCCS_CONTEXT_RESET: Gpccs, Read, "GPCCS context switch reset" = 0x41a614;

    // From step 7 on. Many are those of the probe, which may be written now.
    /// The registers of [`ENGINES_ON`], [`BAR2_BLOCK`], [`DEBUG_WRITE_PAGE`],
    /// [`DEBUG_READ_PAGE`] and [`FECS_ERROR`], which step 7 only looks at.
    ENGINES_SEEN: Engines, Read, "engine enables" = 0x000600;
    BAR2_SEEN: Bus, Read, "BAR2's instance block" = 0x001714;
    DEBUG_WRITE_SEEN: MemoryUnit, Read, "debug page for writes" = 0x100cc8;
    DEBUG_READ_SEEN: MemoryUnit, Read, "debug page for reads" = 0x100ccc;
    FECS_ERROR_SEEN: Fecs, Read, "FECS error word" = 0x409818;
    ENGINE_KINDS: Graphics, Within(ENGINE_ALL), "kinds of work of the engine" = 0x400614;
    /// The GPCs' copies of the hub's settings.
    GPCS_MMU: Gpcs, Mirror, "GPCs' memory unit control" = 0x418880;
    GPCS_MMU_DEBUG: Gpcs, Mirror, "GPCs' memory unit debug control" = 0x4188b0;
    GPCS_DEBUG_WRITE: Gpcs, Mirror, "GPCs' debug page for writes" = 0x4188b4;
    GPCS_DEBUG_READ: Gpcs, Mirror, "GPCs' debug page for reads" = 0x4188b8;
    GPCS_SLICES: Gpcs, Mirror, "GPCs' count of cache slices" = 0x4188ac;
    GPCS_COUNT_UNITS: Gpcs, Within(NOTHING), "GPCs' memory unit, counted units" = 0x418890;
    GPCS_COUNT_REQUESTS: Gpcs, Within(NOTHING), "GPCs' memory unit, counted requests" = 0x418894;
    FECS_EVENTS_ON: Fecs, Within(FECS_EVENTS), "FECS interrupts for the host, enabled" = 0x409c24;
    FE_POWER: Graphics, Within(FE_POWER_ON), "front end power mode" = 0x404170;
    FECS_CONTEXT_HOLD: Fecs, Within(FECS_CONTEXT_FREE), "FECS context switch reset" = 0x409614;
    GPCCS_CONTEXT_HOLD: Gpccs, Within(GPCCS_CONTEXT_FREE), "GPCCS context switch reset" = 0x41a614;
    /// The register of [`FECS_READY`], and of its two for methods and of the
    /// context: nothing is written there but for a checked context.
    FECS_ANSWER: Fecs, Change(FECS_ANSWER_BITS), "FECS ready word" = 0x409800;
    FECS_ARGUMENT: Fecs, Context, "FECS method data" = 0x409500;
    FECS_CALL: Fecs, Context, "FECS method" = 0x409504;
    FECS_NO_CONTEXT: Fecs, Within(NOTHING), "FECS current context" = 0x409b00;
    SM_ERRORS_CLEAR: Gpcs, Write, "SM global errors, clear" = 0x419eb4;
    WARP_ERRORS_SET: Gpcs, Write, "SM warp errors to report" = 0x419ea8;
    SM_ERRORS_SET: Gpcs, Write, "SM global errors to report" = 0x419eac;
    GR_DEBUG_2_SET: Graphics, Change(GR_DEBUG_2_BITS), "graphics debug 2" = 0x400088;
    PD_SET: Graphics, Change(PD_MORE), "PD distribution" = 0x4064c0;
    PE_VAF_SET: Gpcs, Change(PE_VAF_MORE), "PE, attributes" = 0x41980c;
    PES_VSC_SET: Gpcs, Change(PES_VSC_MORE), "PES, VSC" = 0x41be08;
    SM_TEXIO_SET: Gpcs, Change(RANGE_CHECK_MASK), "SM texture and memory control" = 0x419bd8;
    SM_DISPATCH_SET: Gpcs, Change(SUPPRESS_MASK), "SM dispatch control" = 0x419ba4;
    GR_DEBUG_0_SET: Graphics, Change(SLOW_DRAIN), "graphics debug 0" = 0x400080;
    MPC_DEBUG_SET: Gpcs, Change(SKEW), "MPC debug" = 0x419c04;
    GO_IDLE_LIMIT: Graphics, Within(IDLE_LIMIT), "limit for going idle" = 0x404154;
    GO_IDLE_LIMIT_COMPUTE: Graphics, Within(IDLE_LIMIT_COMPUTE), "limit for going idle, compute" = 0x404160;
    BUNDLE_CONFIG: Graphics, Within(BUNDLES_DIRECT), "how bundles go" = 0x400208;
    BUNDLE_ADDRESS: Graphics, ListPort, "bundle" = 0x400200;
    BUNDLE_VALUE: Graphics, ListPort, "bundle's value" = 0x400204;
    BUNDLE_VALUE_HIGH: Graphics, ListPort, "bundle's value, high" = 0x40020c;
    METHOD_ADDRESS: Graphics, ListPort, "start value of a method" = 0x404488;
    METHOD_VALUE: Graphics, ListPort, "start value of a method, value" = 0x40448c;
}

/// Only 0 may be written.
const NOTHING: u32 = 0;
/// The answers of both of FECS's methods, and all that changes in the register.
const FECS_ANSWER_BITS: u32 = BIND_BITS | SAVE_BITS;
const GR_DEBUG_2_BITS: u32 = LIMIT_UNIT | AUTO_IDLE;

/// Step 2 in the reading stage of `orin-llm-speed-v1`: the same, and the two
/// masks of units.
#[cfg(feature = "orin-rates")]
pub const STEP_2_AND_UNITS: &[Register] = &{
    let mut all = [IDENTITY; STEP_2.len() + 2];
    let mut i = 0;
    while i < STEP_2.len() {
        all[i] = STEP_2[i];
        i += 1;
    }
    all[i] = FUSE_TPCS_OFF;
    all[i + 1] = FUSE_FBPS_OFF;
    all
};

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

/// All that step 5 may touch. On purpose not here: the GSP, the PMU's reset,
/// boot configuration, clock gating, interrupt enables and its other queue.
pub const STEP_5: &[Register] = &[
    CACHE_MANAGEMENT,
    MMU_CONTROL,
    HUB_ATOMIC,
    HUB_ATOMIC_COPY,
    HUBS,
    TABLES_ROOT,
    TABLES_FORGET,
    GPC0_UNITS,
    PES_TPCS,
    PES_LIVE,
    PES_MASK,
    TPC_NUMBER,
    TPC_NUMBER_IN_GPC,
    MEMORY_FLUSH,
    CACHE_FLUSH,
    PMU_RESET,
    PMU_STATE,
    PMU_CPU,
    PMU_BOOT_RESULT,
    PMU_MAILBOX_0,
    PMU_MAILBOX_1,
    PMU_START,
    PMU_INTERRUPTS,
    PMU_INTERRUPT_MASK,
    PMU_INTERRUPT_TARGET,
    PMU_INTERRUPTS_CLEAR,
    PMU_SIZES,
    PMU_DATA_PLACE,
    PMU_DATA,
    PMU_LOG_WRITTEN,
    PMU_LOG_READ,
    PMU_COMMAND_HEAD,
    PMU_COMMAND_TAIL,
    PMU_MESSAGE_HEAD,
    PMU_MESSAGE_TAIL,
    PMU_ECC,
    PMU_INSTANCE,
    PMU_BUS_ERROR,
    PMU_BUS_ERROR_FECS,
    PMU_BUS_ERROR_HOST,
    PMU_BUS_ADDRESS,
    PMU_BUS_DATA,
    PMU_BUS_LIMIT,
    PMU_BUS_CONTROL,
    PMU_WORDS,
    PMU_DEBUG,
    FECS_SIGNED,
    FECS_CPU,
    FECS_START,
    FECS_READY,
    FECS_MAILBOX_1,
    FECS_ERROR,
    FECS_CONTEXT,
    FECS_DATA,
    FECS_METHOD,
    FECS_WORDS,
    FECS_TRACE,
    FECS_INTERRUPTS,
    FECS_STATUS,
    FECS_IDLE,
    FECS_PLACE,
    GPCCS_CPU,
    GPCCS_START,
    GPCCS_PLACE,
    GPCCS_WORDS,
    GPCCS_TRACE,
    GR_INTERRUPTS,
    GR_STATUS,
    FAULT_ADDRESS_LOW,
    FAULT_ADDRESS_HIGH,
    FAULT_SOURCE_LOW,
    FAULT_SOURCE_HIGH,
    FAULT_INFO,
    FAULT_STATE,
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

/// All that step 6 may touch, and of the units with several of a kind only
/// ours: see [`super::access::Window::may_use`]. On purpose not here: every
/// interrupt enable, clock gating, BAR1, the GSP, FECS and GPCCS.
pub const STEP_6: &[Register] = &[
    COPY_COUNT,
    ENGINES_SWITCH,
    FAULT_CLEAR,
    BAR2_BLOCK,
    BAR_STATE,
    DOORBELL,
    RUNLIST_CHANNELS,
    RUNLIST_DOORBELL,
    RUNLIST_PBDMA,
    RUNLIST_WRITE_BACK,
    RUNLIST_LOW,
    RUNLIST_HIGH,
    RUNLIST_SUBMIT,
    RUNLIST_SUBMITTED,
    RUNLIST_OFF,
    RUNLIST_PREEMPT,
    RUNLIST_EVENTS,
    RUNLIST_PERMIT,
    ENGINE_STATUS,
    CHANNEL_1,
    PBDMA_EVENTS_0,
    PBDMA_EVENTS_1,
    PBDMA_SCHEDULE,
    PBDMA_TARGET,
    PBDMA_METHOD_0,
    PBDMA_METHOD_1,
    PBDMA_METHOD_2,
    PBDMA_METHOD_3,
    COPY_OPTIONS,
    COPY_CONTROL,
    COPY_PARTS,
    COPY_BOUND,
    COPY_EVENTS,
    COPY_ERROR,
    COPY_MAP,
    COPY_STATUS,
    RUNLIST_CONFIG,
    RUNLIST_PBDMA_2,
    RUNLIST_GATING,
    RUNLIST_GATING_2,
    RUNLIST_STATE,
    RUNLIST_BAD_GROUP,
    ENGINE_STATUS_1,
    ENGINE_INSTANCE_LOW,
    ENGINE_INSTANCE_HIGH,
    RUNLIST_LIMIT,
    RUNLIST_LIMIT_INFO,
    PBDMA_PUT,
    PBDMA_SIGNATURE,
    PBDMA_GET,
    PBDMA_COMMANDS_GET,
    PBDMA_COMMANDS_GET_HIGH,
    PBDMA_RING_LOW,
    PBDMA_RING_HIGH,
    PBDMA_FETCHED,
    PBDMA_COMMANDS_PUT,
    PBDMA_COMMANDS_PUT_HIGH,
    PBDMA_HEADER,
    PBDMA_DATA_0,
    PBDMA_CONFIG,
    PBDMA_CHANNEL,
    DEVICE_TABLE,
    DEVICE_ROWS,
    MMU_STATE,
    TABLES_ROOT,
    TABLES_FORGET,
    MEMORY_FLUSH,
    CACHE_FLUSH,
    FAULT_ADDRESS_LOW,
    FAULT_ADDRESS_HIGH,
    FAULT_SOURCE_LOW,
    FAULT_SOURCE_HIGH,
    FAULT_INFO,
    FAULT_STATE,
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
    PMU_RESET,
    PMU_STATE,
    PMU_CPU,
    PMU_BOOT_RESULT,
    PMU_INTERRUPTS,
    PMU_INTERRUPT_MASK,
    PMU_INTERRUPT_TARGET,
    PMU_INTERRUPTS_CLEAR,
    PMU_SIZES,
    PMU_DATA_PLACE,
    PMU_DATA,
    PMU_LOG_WRITTEN,
    PMU_LOG_READ,
    PMU_COMMAND_HEAD,
    PMU_COMMAND_TAIL,
    PMU_MESSAGE_HEAD,
    PMU_MESSAGE_TAIL,
    PMU_ECC,
    PMU_INSTANCE,
    PMU_BUS_ERROR,
    PMU_BUS_ERROR_FECS,
    PMU_BUS_ERROR_HOST,
    PMU_BUS_ADDRESS,
    PMU_BUS_DATA,
    PMU_BUS_LIMIT,
    PMU_BUS_CONTROL,
    PMU_WORDS,
    PMU_DEBUG,
];

/// All that step 7 may touch beside the four checked lists and the engine's own
/// settings of `floorsweep.rs` and `buffers.rs`, which the window takes only
/// from their types. Of the units with several of a kind only ours. On purpose
/// not here: the engine's reset, channel access, every interrupt enable towards
/// the CPU, clock gating, BAR1, the copy engines.
pub const STEP_7: &[Register] = &[
    ENGINES_SEEN,
    BAR2_SEEN,
    DEBUG_WRITE_SEEN,
    DEBUG_READ_SEEN,
    ENGINE_KINDS,
    GPCS_MMU,
    GPCS_MMU_DEBUG,
    GPCS_DEBUG_WRITE,
    GPCS_DEBUG_READ,
    GPCS_SLICES,
    GPCS_COUNT_UNITS,
    GPCS_COUNT_REQUESTS,
    FECS_EVENTS_ON,
    FE_POWER,
    FECS_CONTEXT_HOLD,
    GPCCS_CONTEXT_HOLD,
    FECS_ANSWER,
    FECS_ARGUMENT,
    FECS_CALL,
    FECS_NO_CONTEXT,
    SM_ERRORS_CLEAR,
    WARP_ERRORS_SET,
    SM_ERRORS_SET,
    GR_DEBUG_2_SET,
    PD_SET,
    PE_VAF_SET,
    PES_VSC_SET,
    SM_TEXIO_SET,
    SM_DISPATCH_SET,
    GR_DEBUG_0_SET,
    MPC_DEBUG_SET,
    GO_IDLE_LIMIT,
    GO_IDLE_LIMIT_COMPUTE,
    BUNDLE_CONFIG,
    BUNDLE_ADDRESS,
    BUNDLE_VALUE,
    BUNDLE_VALUE_HIGH,
    METHOD_ADDRESS,
    METHOD_VALUE,
    GPCS_THERE,
    TPCS_THERE,
    MMU_DEBUG,
    MMU_SLICES,
    PES_TPCS,
    WARP_ERRORS_ON,
    SM_ERRORS_ON,
    GR_EXCEPTIONS,
    FE_ERROR,
    SKED_ERROR,
    GPC_EXCEPTIONS,
    TPC_EXCEPTIONS,
    WARP_ERROR_0,
    WARP_ERROR_1,
    SM_ERROR_0,
    SM_ERROR_1,
    GR_STATUS_1,
    GR_ENGINE_STATUS,
    GR_ACTIVITY_0,
    GR_ACTIVITY_1,
    GR_ACTIVITY_4,
    GR_CLASS_ERROR,
    GR_EXCEPTIONS_1,
    GR_FECS_INTERRUPTS,
    GR_INTERRUPTS_ON,
    GR_EXCEPTIONS_1_ON,
    GR_EXCEPTIONS_ON,
    TRAPPED_ADDRESS,
    TRAPPED_LOW,
    TRAPPED_HIGH,
    TRAPPED_MACRO,
    FE_ERROR_INFO,
    FE_IDLE_INFO,
    MACRO_ERROR,
    MACRO_ERROR_INFO,
    MEMFMT_ERROR,
    DS_ERROR,
    SSYNC_ERROR,
    PD_ERROR,
    SKED_ACTIVITY,
    SCC_ERROR,
    GPC_MMU_ERROR,
    GPC_ACTIVITY_0,
    GPC_ACTIVITY_1,
    GPC_ACTIVITY_2,
    GPC_ACTIVITY_3,
    GPCCS_ERROR,
    GPC_ACTIVITY_4,
    TPC_ACTIVITY,
    SM_STATUS_0,
    SM_STATUS_1,
    WARPS_VALID_0_0,
    WARPS_VALID_0_1,
    WARPS_VALID_1_0,
    WARPS_VALID_1_1,
    WARP_ERROR_LOW_0,
    WARP_ERROR_LOW_1,
    WARP_ERROR_HIGH_0,
    WARP_ERROR_HIGH_1,
    SM_L1_TAGS,
    GR_STATUS,
    GR_INTERRUPTS,
    FECS_WORDS,
    FECS_ERROR_SEEN,
    FECS_INTERRUPTS,
    FECS_CPU,
    FECS_MEMORY,
    FECS_PLACE,
    FECS_STATUS,
    FECS_IDLE,
    GPCCS_CPU,
    FAULT_CLEAR,
    DOORBELL,
    RUNLIST_CHANNELS,
    RUNLIST_DOORBELL,
    RUNLIST_PBDMA,
    RUNLIST_WRITE_BACK,
    RUNLIST_LOW,
    RUNLIST_HIGH,
    RUNLIST_SUBMIT,
    RUNLIST_SUBMITTED,
    RUNLIST_OFF,
    RUNLIST_PREEMPT,
    RUNLIST_EVENTS,
    RUNLIST_PERMIT,
    ENGINE_STATUS,
    CHANNEL_1,
    PBDMA_EVENTS_0,
    PBDMA_EVENTS_1,
    PBDMA_SCHEDULE,
    PBDMA_TARGET,
    PBDMA_METHOD_0,
    PBDMA_METHOD_1,
    PBDMA_METHOD_2,
    PBDMA_METHOD_3,
    RUNLIST_CONFIG,
    RUNLIST_PBDMA_2,
    RUNLIST_GATING,
    RUNLIST_GATING_2,
    RUNLIST_STATE,
    RUNLIST_BAD_GROUP,
    ENGINE_STATUS_1,
    ENGINE_INSTANCE_LOW,
    ENGINE_INSTANCE_HIGH,
    RUNLIST_LIMIT,
    RUNLIST_LIMIT_INFO,
    PBDMA_PUT,
    PBDMA_SIGNATURE,
    PBDMA_GET,
    PBDMA_COMMANDS_GET,
    PBDMA_COMMANDS_GET_HIGH,
    PBDMA_RING_LOW,
    PBDMA_RING_HIGH,
    PBDMA_FETCHED,
    PBDMA_COMMANDS_PUT,
    PBDMA_COMMANDS_PUT_HIGH,
    PBDMA_HEADER,
    PBDMA_DATA_0,
    PBDMA_CONFIG,
    PBDMA_CHANNEL,
    DEVICE_TABLE,
    DEVICE_ROWS,
    MMU_STATE,
    TABLES_ROOT,
    TABLES_FORGET,
    MEMORY_FLUSH,
    CACHE_FLUSH,
    FAULT_ADDRESS_LOW,
    FAULT_ADDRESS_HIGH,
    FAULT_SOURCE_LOW,
    FAULT_SOURCE_HIGH,
    FAULT_INFO,
    FAULT_STATE,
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
    PMU_RESET,
    PMU_STATE,
    PMU_CPU,
    PMU_BOOT_RESULT,
    PMU_INTERRUPTS,
    PMU_INTERRUPT_MASK,
    PMU_INTERRUPT_TARGET,
    PMU_INTERRUPTS_CLEAR,
    PMU_SIZES,
    PMU_DATA_PLACE,
    PMU_DATA,
    PMU_LOG_WRITTEN,
    PMU_LOG_READ,
    PMU_COMMAND_HEAD,
    PMU_COMMAND_TAIL,
    PMU_MESSAGE_HEAD,
    PMU_MESSAGE_TAIL,
    PMU_ECC,
    PMU_INSTANCE,
    PMU_BUS_ERROR,
    PMU_BUS_ERROR_FECS,
    PMU_BUS_ERROR_HOST,
    PMU_BUS_ADDRESS,
    PMU_BUS_DATA,
    PMU_BUS_LIMIT,
    PMU_BUS_CONTROL,
    PMU_WORDS,
    PMU_DEBUG,
];

/// The probe: chip.
pub const PROBE_CHIP: &[Register] = &[GPCS_THERE, TPCS_THERE, MMU_DEBUG];

/// The probe: needed before the first write of step 7.
pub const PROBE_BEFORE_WRITES: &[Register] = &[
    FE_POWER_MODE,
    GR_DEBUG_2,
    GR_DEBUG_0,
    PD_DISTRIBUTION,
    PE_VAF,
    PES_VSC,
    SM_TEXIO,
    SM_DISPATCH,
    MPC_DEBUG,
    WARP_ERRORS_ON,
    SM_ERRORS_ON,
];

/// The probe: error words.
pub const PROBE_ERROR_WORDS: &[Register] = &[
    GR_EXCEPTIONS,
    FE_ERROR,
    SKED_ERROR,
    GPC_EXCEPTIONS,
    TPC_EXCEPTIONS,
    WARP_ERROR_0,
    WARP_ERROR_1,
    SM_ERROR_0,
    SM_ERROR_1,
];

/// The probe: report, graphics engine.
pub const PROBE_ENGINE_REPORT: &[Register] = &[
    GR_STATUS_1,
    GR_ENGINE_STATUS,
    GR_ACTIVITY_0,
    GR_ACTIVITY_1,
    GR_ACTIVITY_4,
    GR_CLASS_ERROR,
    GR_EXCEPTIONS_1,
    GR_FECS_INTERRUPTS,
    GR_INTERRUPTS_ON,
    GR_EXCEPTIONS_1_ON,
    GR_EXCEPTIONS_ON,
    TRAPPED_ADDRESS,
    TRAPPED_LOW,
    TRAPPED_HIGH,
    TRAPPED_MACRO,
    FE_ERROR_INFO,
    FE_IDLE_INFO,
    MACRO_ERROR,
    MACRO_ERROR_INFO,
    MEMFMT_ERROR,
    DS_ERROR,
    SSYNC_ERROR,
    PD_ERROR,
    SKED_ACTIVITY,
    SCC_ERROR,
];

/// The probe: report, GPC.
pub const PROBE_GPC_REPORT: &[Register] = &[
    GPC_MMU_ERROR,
    GPC_ACTIVITY_0,
    GPC_ACTIVITY_1,
    GPC_ACTIVITY_2,
    GPC_ACTIVITY_3,
    GPCCS_ERROR,
    GPC_ACTIVITY_4,
    TPC_ACTIVITY,
];

/// The probe: report, SM.
pub const PROBE_SM_REPORT: &[Register] = &[
    SM_STATUS_0,
    SM_STATUS_1,
    WARPS_VALID_0_0,
    WARPS_VALID_0_1,
    WARPS_VALID_1_0,
    WARPS_VALID_1_1,
    WARP_ERROR_LOW_0,
    WARP_ERROR_LOW_1,
    WARP_ERROR_HIGH_0,
    WARP_ERROR_HIGH_1,
];

/// The probe: doubtful, so read last.
pub const PROBE_DOUBTFUL: &[Register] = &[SM_L1_TAGS, FECS_CONTEXT_RESET, GPCCS_CONTEXT_RESET];

/// The probe reads these of the graphics engine's runlist, and then of the first
/// PBDMA there, without a write to either.
pub const PROBE_RUNLIST: &[Register] = &[
    RUNLIST_CONFIG,
    RUNLIST_CHANNELS,
    RUNLIST_DOORBELL,
    RUNLIST_PBDMA,
    RUNLIST_PBDMA_2,
    RUNLIST_WRITE_BACK,
    RUNLIST_GATING,
    RUNLIST_GATING_2,
    RUNLIST_SUBMITTED,
    RUNLIST_OFF,
    RUNLIST_EVENTS,
    RUNLIST_STATE,
    ENGINE_STATUS,
    RUNLIST_LIMIT,
    RUNLIST_PERMIT,
];
pub const PROBE_PBDMA: &[Register] = &[
    PBDMA_EVENTS_0,
    PBDMA_EVENTS_1,
    PBDMA_SCHEDULE,
    PBDMA_METHOD_0,
    PBDMA_METHOD_1,
    PBDMA_METHOD_2,
    PBDMA_METHOD_3,
];

/// Everything the probe may touch: the groups above, and beside them the
/// graphics engine's runlist and what belongs to it, which the window lets it
/// only read, the error flags, and what serves the PMU.
pub const PROBE: &[Register] = &[
    GPCS_THERE,
    TPCS_THERE,
    MMU_DEBUG,
    FE_POWER_MODE,
    GR_DEBUG_2,
    GR_DEBUG_0,
    PD_DISTRIBUTION,
    PE_VAF,
    PES_VSC,
    SM_TEXIO,
    SM_DISPATCH,
    MPC_DEBUG,
    WARP_ERRORS_ON,
    SM_ERRORS_ON,
    GR_EXCEPTIONS,
    FE_ERROR,
    SKED_ERROR,
    GPC_EXCEPTIONS,
    TPC_EXCEPTIONS,
    WARP_ERROR_0,
    WARP_ERROR_1,
    SM_ERROR_0,
    SM_ERROR_1,
    GR_STATUS_1,
    GR_ENGINE_STATUS,
    GR_ACTIVITY_0,
    GR_ACTIVITY_1,
    GR_ACTIVITY_4,
    GR_CLASS_ERROR,
    GR_EXCEPTIONS_1,
    GR_FECS_INTERRUPTS,
    GR_INTERRUPTS_ON,
    GR_EXCEPTIONS_1_ON,
    GR_EXCEPTIONS_ON,
    TRAPPED_ADDRESS,
    TRAPPED_LOW,
    TRAPPED_HIGH,
    TRAPPED_MACRO,
    FE_ERROR_INFO,
    FE_IDLE_INFO,
    MACRO_ERROR,
    MACRO_ERROR_INFO,
    MEMFMT_ERROR,
    DS_ERROR,
    SSYNC_ERROR,
    PD_ERROR,
    SKED_ACTIVITY,
    SCC_ERROR,
    GPC_MMU_ERROR,
    GPC_ACTIVITY_0,
    GPC_ACTIVITY_1,
    GPC_ACTIVITY_2,
    GPC_ACTIVITY_3,
    GPCCS_ERROR,
    GPC_ACTIVITY_4,
    TPC_ACTIVITY,
    SM_STATUS_0,
    SM_STATUS_1,
    WARPS_VALID_0_0,
    WARPS_VALID_0_1,
    WARPS_VALID_1_0,
    WARPS_VALID_1_1,
    WARP_ERROR_LOW_0,
    WARP_ERROR_LOW_1,
    WARP_ERROR_HIGH_0,
    WARP_ERROR_HIGH_1,
    SM_L1_TAGS,
    FECS_CONTEXT_RESET,
    GPCCS_CONTEXT_RESET,
    DEVICE_TABLE,
    DEVICE_ROWS,
    RUNLIST_CONFIG,
    RUNLIST_CHANNELS,
    RUNLIST_DOORBELL,
    RUNLIST_PBDMA,
    RUNLIST_PBDMA_2,
    RUNLIST_WRITE_BACK,
    RUNLIST_GATING,
    RUNLIST_GATING_2,
    RUNLIST_SUBMITTED,
    RUNLIST_OFF,
    RUNLIST_EVENTS,
    RUNLIST_STATE,
    ENGINE_STATUS,
    RUNLIST_LIMIT,
    RUNLIST_PERMIT,
    PBDMA_EVENTS_0,
    PBDMA_EVENTS_1,
    PBDMA_SCHEDULE,
    PBDMA_METHOD_0,
    PBDMA_METHOD_1,
    PBDMA_METHOD_2,
    PBDMA_METHOD_3,
    CHANNEL_1,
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
    PMU_STATE,
    PMU_CPU,
    PMU_INTERRUPTS,
    PMU_INTERRUPT_MASK,
    PMU_INTERRUPT_TARGET,
    PMU_INTERRUPTS_CLEAR,
    PMU_SIZES,
    PMU_DATA_PLACE,
    PMU_DATA,
    PMU_LOG_WRITTEN,
    PMU_LOG_READ,
    PMU_MESSAGE_HEAD,
    PMU_MESSAGE_TAIL,
    PMU_BUS_ERROR,
];
